use super::*;

impl VibexWorkbench {
    /// Puts an archived session back on the sidebar.
    ///
    /// The restore is not optimistic: the authoritative snapshot decides where
    /// the row lands in recency order, so the list is reloaded once the runtime
    /// answers instead of being patched by the client.
    pub(in crate::app) fn unarchive_session(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self
            .ui_state
            .sidebar
            .organization
            .detach_archived_session(session_id.as_str())
        {
            self.queue_ui_state();
        }
        self.unarchive_sessions(vec![session_id], None, cx);
    }

    /// Restores an archived session and immediately selects it in the workbench.
    pub(in crate::app) fn unarchive_session_and_open(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self
            .ui_state
            .sidebar
            .organization
            .detach_archived_session(session_id.as_str())
        {
            self.queue_ui_state();
        }
        self.unarchive_sessions(vec![session_id.clone()], Some(session_id), cx);
    }

    /// Restores a batch of archived sessions, optionally opening one of them
    /// once the restore settles.
    pub(in crate::app) fn unarchive_sessions(
        &mut self,
        session_ids: Vec<VibexSessionId>,
        open_session: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        let mut seen = BTreeSet::new();
        let session_ids = session_ids
            .into_iter()
            .filter(|session_id| {
                seen.insert(session_id.as_str().to_string())
                    && !self
                        .pending_session_restore_ids
                        .contains(session_id.as_str())
            })
            .collect::<Vec<_>>();
        if session_ids.is_empty() {
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            cx.notify();
            return;
        };
        let restore_set = session_ids
            .iter()
            .map(|id| id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        self.optimistically_archived_session_ids
            .retain(|id| !restore_set.contains(id));
        self.pending_session_restore_ids
            .extend(restore_set.iter().cloned());
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut restored = Vec::with_capacity(session_ids.len());
            let mut first_error = None;
            for session_id in session_ids {
                match backend
                    .agent()
                    .unarchive_session(MutationRequest::new(session_id))
                    .await
                {
                    Ok(session) => restored.push(session),
                    Err(error) if first_error.is_none() => {
                        first_error = Some(remote_error_into_vibex(error));
                    }
                    Err(_) => {}
                }
            }
            if restored.is_empty()
                && let Some(error) = first_error
            {
                return Err(error);
            }
            Ok::<(Vec<AgentSession>, Option<vibex_core::VibexError>), vibex_core::VibexError>((
                restored,
                first_error,
            ))
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.pending_session_restore_ids
                        .retain(|id| !restore_set.contains(id));
                    match outcome {
                        Ok(Ok((restored_sessions, partial_error))) => {
                            if let Some(error) = partial_error {
                                this.agent_error =
                                    Some(format!("{}: {}", error.code, error.message));
                            }
                            if !restored_sessions.is_empty() {
                                for session in restored_sessions {
                                    if !this
                                        .sessions
                                        .iter()
                                        .any(|existing| existing.id == session.id)
                                    {
                                        this.sessions.push(session);
                                    }
                                }
                                this.reconcile_sidebar_state();
                                this.publish_sidebar_invalidation();
                            }
                            this.archived_sessions = None;
                            this.load_archived_sessions(cx);
                            this.load_agent_overview(cx);
                            if let Some(target_session_id) = open_session {
                                this.new_session_open = false;
                                this.select_session(target_session_id, cx);
                            }
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error = Some(format!("session mutation failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Restores an archived folder together with its nested folders, session
    /// groups, and sessions back to the sidebar.
    pub(in crate::app) fn restore_archived_folder(
        &mut self,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(restored) = self
            .ui_state
            .sidebar
            .organization
            .restore_archived_folder(folder_id)
        else {
            return;
        };
        for group_id in &restored.restored_group_ids {
            self.sync_user_session_group(group_id);
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        let session_ids = restored
            .session_ids
            .into_iter()
            .filter_map(|id| VibexSessionId::parse(&id).ok())
            .collect::<Vec<_>>();
        if session_ids.is_empty() {
            cx.notify();
        } else {
            self.unarchive_sessions(session_ids, None, cx);
        }
    }

    /// Restores an archived session group and all of its member sessions,
    /// optionally opening the group in the workbench.
    pub(in crate::app) fn restore_archived_group(
        &mut self,
        group_id: &str,
        open_after: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(restored) = self
            .ui_state
            .sidebar
            .organization
            .restore_archived_group(group_id)
        else {
            return;
        };
        self.sync_user_session_group(group_id);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        let session_ids = restored
            .session_ids
            .into_iter()
            .filter_map(|id| VibexSessionId::parse(&id).ok())
            .collect::<Vec<_>>();
        let open_session = if open_after {
            session_ids.first().cloned()
        } else {
            None
        };
        if session_ids.is_empty() {
            cx.notify();
        } else {
            self.unarchive_sessions(session_ids, open_session, cx);
        }
    }

    /// Permanently deletes an archived folder and every session contained inside it.
    pub(in crate::app) fn delete_archived_folder(
        &mut self,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(session_ids) = self
            .ui_state
            .sidebar
            .organization
            .delete_archived_folder(folder_id)
        else {
            return;
        };
        self.queue_ui_state();
        if session_ids.is_empty() {
            cx.notify();
        } else {
            self.delete_sessions(session_ids, cx);
        }
    }

    /// Permanently deletes an archived session group and all of its member sessions.
    pub(in crate::app) fn delete_archived_group(&mut self, group_id: &str, cx: &mut Context<Self>) {
        let Some(session_ids) = self
            .ui_state
            .sidebar
            .organization
            .delete_archived_group(group_id)
        else {
            return;
        };
        self.queue_ui_state();
        if session_ids.is_empty() {
            cx.notify();
        } else {
            self.delete_sessions(session_ids, cx);
        }
    }

    /// Restores a mixed multi-selection of archived folders, groups, and sessions.
    pub(in crate::app) fn restore_archived_selection(
        &mut self,
        items: Vec<ArchivedSelectionKey>,
        cx: &mut Context<Self>,
    ) {
        let mut session_ids = Vec::new();
        let mut restored_groups = Vec::new();
        let mut org_changed = false;
        for item in &items {
            if let ArchivedSelectionKey::Folder(folder_id) = item
                && let Some(restored) = self
                    .ui_state
                    .sidebar
                    .organization
                    .restore_archived_folder(folder_id)
            {
                org_changed = true;
                restored_groups.extend(restored.restored_group_ids);
                session_ids.extend(restored.session_ids);
            }
        }
        for item in &items {
            if let ArchivedSelectionKey::Group(group_id) = item
                && let Some(restored) = self
                    .ui_state
                    .sidebar
                    .organization
                    .restore_archived_group(group_id)
            {
                org_changed = true;
                restored_groups.extend(restored.restored_group_ids);
                session_ids.extend(restored.session_ids);
            }
        }
        for item in &items {
            if let ArchivedSelectionKey::Session(session_id) = item {
                if self
                    .ui_state
                    .sidebar
                    .organization
                    .detach_archived_session(session_id)
                {
                    org_changed = true;
                }
                session_ids.push(session_id.clone());
            }
        }
        for group_id in &restored_groups {
            self.sync_user_session_group(group_id);
        }
        if org_changed {
            self.queue_ui_state();
            self.publish_sidebar_invalidation();
        }
        let parsed = session_ids
            .into_iter()
            .filter_map(|id| VibexSessionId::parse(&id).ok())
            .collect::<Vec<_>>();
        if parsed.is_empty() {
            cx.notify();
        } else {
            self.unarchive_sessions(parsed, None, cx);
        }
    }

    /// Permanently deletes a mixed multi-selection of archived folders, groups,
    /// and sessions.
    pub(in crate::app) fn delete_archived_selection(
        &mut self,
        items: Vec<ArchivedSelectionKey>,
        cx: &mut Context<Self>,
    ) {
        let mut session_ids = Vec::new();
        let mut org_changed = false;
        for item in &items {
            if let ArchivedSelectionKey::Folder(folder_id) = item
                && let Some(ids) = self
                    .ui_state
                    .sidebar
                    .organization
                    .delete_archived_folder(folder_id)
            {
                org_changed = true;
                session_ids.extend(ids);
            }
        }
        for item in &items {
            if let ArchivedSelectionKey::Group(group_id) = item
                && let Some(ids) = self
                    .ui_state
                    .sidebar
                    .organization
                    .delete_archived_group(group_id)
            {
                org_changed = true;
                session_ids.extend(ids);
            }
        }
        for item in &items {
            if let ArchivedSelectionKey::Session(session_id) = item {
                if self
                    .ui_state
                    .sidebar
                    .organization
                    .detach_archived_session(session_id)
                {
                    org_changed = true;
                }
                session_ids.push(session_id.clone());
            }
        }
        if org_changed {
            self.queue_ui_state();
        }
        let mut seen = BTreeSet::new();
        session_ids.retain(|id| seen.insert(id.clone()));
        if session_ids.is_empty() {
            cx.notify();
        } else {
            self.delete_sessions(session_ids, cx);
        }
    }

    /// Loads the first page of archived sessions from the runtime.
    pub(in crate::app) fn load_archived_sessions(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.archived_sessions_generation = self.archived_sessions_generation.wrapping_add(1);
        let generation = self.archived_sessions_generation;
        self.archived_sessions_loading = true;
        self.archived_sessions_loading_more = false;
        self.archived_sessions_error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .list_archived_sessions_page(ARCHIVED_SESSION_PAGE_LIMIT, 0)
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.archived_sessions_generation != generation {
                        return;
                    }
                    this.archived_sessions_loading = false;
                    match outcome {
                        Ok(Ok(page)) => {
                            // This page is as stale-able as the sidebar list: a
                            // read issued before a deletion still carries the
                            // row, and a deleted session must not come back
                            // through the archived surface either.
                            let hidden_sessions = this.filter_hidden_sessions(page.sessions);
                            let pre_bot_count = hidden_sessions.len();
                            let filtered = hidden_sessions
                                .into_iter()
                                .filter(|session| !this.is_bot_session_record(session))
                                .collect::<Vec<_>>();
                            let dropped_bot_count = pre_bot_count.saturating_sub(filtered.len());
                            this.archived_sessions_total_count = page
                                .total_count
                                .saturating_sub(dropped_bot_count)
                                .max(filtered.len());
                            this.archived_sessions_has_more = page.has_more;
                            this.archived_sessions = Some(filtered);
                            this.archived_sessions_error = None;
                        }
                        Ok(Err(error)) => {
                            this.archived_sessions_error =
                                Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.archived_sessions_error =
                                Some(format!("archived sessions failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Appends the next page of archived sessions after the currently loaded rows.
    pub(in crate::app) fn load_more_archived_sessions(&mut self, cx: &mut Context<Self>) {
        if self.archived_sessions_loading
            || self.archived_sessions_loading_more
            || !self.archived_sessions_has_more
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let offset = self.archived_sessions.as_ref().map_or(0, Vec::len);
        let generation = self.archived_sessions_generation;
        self.archived_sessions_loading_more = true;
        self.archived_sessions_error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .list_archived_sessions_page(ARCHIVED_SESSION_PAGE_LIMIT, offset)
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.archived_sessions_generation != generation {
                        return;
                    }
                    this.archived_sessions_loading_more = false;
                    match outcome {
                        Ok(Ok(page)) => {
                            let filtered = this
                                .filter_hidden_sessions(page.sessions)
                                .into_iter()
                                .filter(|session| !this.is_bot_session_record(session))
                                .collect::<Vec<_>>();
                            let list = this.archived_sessions.get_or_insert_with(Vec::new);
                            let mut existing = list
                                .iter()
                                .map(|session| session.id.as_str().to_string())
                                .collect::<BTreeSet<_>>();
                            for session in filtered {
                                if existing.insert(session.id.as_str().to_string()) {
                                    list.push(session);
                                }
                            }
                            this.archived_sessions_total_count = page.total_count.max(list.len());
                            this.archived_sessions_has_more = page.has_more;
                            this.archived_sessions_error = None;
                        }
                        Ok(Err(error)) => {
                            this.archived_sessions_error =
                                Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.archived_sessions_error =
                                Some(format!("archived sessions failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Sessions the inactivity window applies to, in sidebar order.
    ///
    /// A pinned session is a deliberate keep, a session with a live turn is
    /// still working, and a delegated child belongs to its parent's timeline —
    /// none of them are candidates.
    pub(in crate::app) fn auto_archive_eligible_sessions(
        &self,
    ) -> impl Iterator<Item = &AgentSession> {
        self.sessions
            .iter()
            .filter(|session| !self.is_bot_session_record(session))
            .filter(|session| session.archived_at_ms.is_none() && session.deleted_at_ms.is_none())
            .filter(|session| {
                matches!(
                    session.state,
                    AgentSessionState::Idle | AgentSessionState::Error | AgentSessionState::Closed
                )
            })
            .filter(|session| !self.sidebar_state.pinned_ids.contains(session.id.as_str()))
            .filter(|session| {
                !self
                    .pending_agent_turn_session_ids
                    .contains(session.id.as_str())
            })
    }

    /// The eligible sessions that have already passed the window.
    pub(in crate::app) fn auto_archive_candidates(&self, now_ms: i64) -> Vec<VibexSessionId> {
        let Some(days) = self.ui_state.session.auto_archive_after_days else {
            return Vec::new();
        };
        let cutoff_ms = now_ms.saturating_sub(i64::from(days) * AUTO_ARCHIVE_MILLIS_PER_DAY);
        self.auto_archive_eligible_sessions()
            .filter(|session| session.last_message_at_ms.max(session.created_at_ms) <= cutoff_ms)
            .map(|session| session.id.clone())
            .collect()
    }

    /// Applies the configured inactivity window once. Returns whether any
    /// session was asked to archive.
    pub(in crate::app) fn apply_auto_archive_sessions(
        &mut self,
        now_ms: i64,
        cx: &mut Context<Self>,
    ) -> bool {
        let candidates = self.auto_archive_candidates(now_ms);
        if candidates.is_empty() {
            return false;
        }
        let archived = candidates.len();
        self.begin_session_archive(candidates, cx);
        // Remembered for the page a reader is most likely to be looking at: a
        // window that was just narrowed retires its whole backlog at once, and
        // a bare list of fresh rows does not say the window is what moved them.
        if let Some(window_days) = self.ui_state.session.auto_archive_after_days {
            self.auto_archive_last_pass = Some(AutoArchivePassReport {
                window_days,
                archived,
                at_ms: now_ms,
            });
        }
        true
    }

    /// What the inactivity window is doing right now: the days it covers, how
    /// old the oldest session it can act on is, and what the last pass retired.
    ///
    /// The pass is silent by design, so an empty Archived page is otherwise
    /// indistinguishable from a window that never runs. The page reads this
    /// instead of leaving the reader to guess.
    pub(in crate::app) fn auto_archive_status(&self, now_ms: i64) -> Option<AutoArchiveStatus> {
        let window_days = self.ui_state.session.auto_archive_after_days?;
        let mut eligible_sessions = 0usize;
        let mut oldest_idle_days: Option<i64> = None;
        for session in self.auto_archive_eligible_sessions() {
            eligible_sessions += 1;
            let activity_ms = session.last_message_at_ms.max(session.created_at_ms);
            let idle_days = now_ms.saturating_sub(activity_ms) / AUTO_ARCHIVE_MILLIS_PER_DAY;
            oldest_idle_days =
                Some(oldest_idle_days.map_or(idle_days, |oldest| oldest.max(idle_days)));
        }
        Some(AutoArchiveStatus {
            window_days,
            eligible_sessions,
            oldest_idle_days,
            // A report describes the window that produced it, and nothing
            // else: a reader who has since widened the window is back to
            // "nothing archived yet" rather than reading an older batch.
            last_pass: self
                .auto_archive_last_pass
                .filter(|pass| pass.window_days == window_days),
        })
    }

    /// Deletes every session the archived page is holding.
    ///
    /// The page is bounded, so "all" means all of the page the reader is
    /// looking at; the confirmation names the same count. The rows leave in one
    /// batch rather than as one deletion per row: the batch owns a single
    /// pending set, one optimistic removal and one reconciliation, so the rows
    /// go together and the page is refreshed once. Firing them individually
    /// used to leave the page depending on every request winning its own race.
    pub(in crate::app) fn delete_all_archived_sessions(&mut self, cx: &mut Context<Self>) {
        let mut session_id_set = self
            .archived_sessions
            .as_ref()
            .into_iter()
            .flatten()
            .map(|session| session.id.to_string())
            .collect::<BTreeSet<_>>();
        session_id_set.extend(
            self.ui_state
                .sidebar
                .organization
                .archived_container_session_ids(),
        );
        let cleared_containers = !self
            .ui_state
            .sidebar
            .organization
            .archived_folders
            .is_empty()
            || !self
                .ui_state
                .sidebar
                .organization
                .archived_groups
                .is_empty();
        if cleared_containers {
            self.ui_state.sidebar.organization.archived_folders.clear();
            self.ui_state.sidebar.organization.archived_groups.clear();
            self.queue_ui_state();
        }
        let session_ids = session_id_set.into_iter().collect::<Vec<_>>();
        self.delete_sessions(session_ids, cx);
    }

    pub(in crate::app) fn set_auto_archive_after_days(
        &mut self,
        days: Option<u8>,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.session.auto_archive_after_days == days {
            return;
        }
        self.ui_state.session.auto_archive_after_days = days.filter(|days| *days > 0);
        self.queue_ui_state();
        // Turning the window on applies it immediately: the reader who picked
        // "after 30 days" is asking about the sessions that are already older
        // than that, not only about the ones that will be. The pending pass is
        // cleared so the reload that follows a failure does not repeat it.
        self.auto_archive_pass_pending = false;
        self.apply_auto_archive_sessions(unix_timestamp_ms(), cx);
        cx.notify();
    }

    pub(in crate::app) fn conversation_find_matches(&self, cx: &App) -> Vec<SessionSearchTarget> {
        let query =
            normalized_session_search_query(self.conversation_find.read(cx).value().as_ref());
        if query.is_empty() {
            return Vec::new();
        }
        let Some(session_id) = self.selected_session_id.clone() else {
            return Vec::new();
        };
        session_search_documents(&self.timeline.items)
            .into_iter()
            .flat_map(|document| {
                let match_count = session_search_match_ranges(&document.text, &query).len();
                std::iter::repeat_n(
                    SessionSearchTarget {
                        session_id: session_id.clone(),
                        turn_id: document.turn_id,
                        item_id: document.item_id,
                        first_sequence: document.first_sequence,
                    },
                    match_count,
                )
            })
            .collect()
    }

    /// Whether the workbench is showing a session's conversation rather than
    /// the new-session flow or another tab.
    ///
    /// Commands that act on "the conversation" — find, terminal mode — and the
    /// palette rows that offer them share this one predicate, so a disabled row
    /// and a refused command can never disagree.
    pub(in crate::app) fn conversation_context_active(&self) -> bool {
        self.ui_state.workbench.active_tab == "agent"
            && !self.new_session_open
            && self.selected_session_id.is_some()
    }

    /// Opens find on whichever surface holds the keyboard.
    ///
    /// The file editor, the rendered Markdown preview and the embedded browser
    /// all bind the same chord for their own find, but a workbench binding is
    /// registered after the component's and so outranks it: with a file editor
    /// focused, the conversation's find opened over the file the user was
    /// reading. Find follows focus — those surfaces answer for themselves here,
    /// and only a conversation that actually has the keyboard falls through to
    /// the session search.
    pub(in crate::app) fn open_conversation_find(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let code_workbench = self.code_workbench.clone();
        if code_workbench.update(cx, |workbench, cx| {
            workbench.open_focused_markdown_find(window, cx)
                || workbench.open_focused_editor_find(window, cx)
                || workbench.open_focused_browser_find(window, cx)
        }) {
            return;
        }
        if !self.conversation_context_active() {
            return;
        }
        self.conversation_find_open = true;
        self.conversation_find
            .update(cx, |input, cx| input.focus(window, cx));
        self.reveal_active_conversation_find_match(cx);
        cx.notify();
    }

    pub(in crate::app) fn close_conversation_find(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.conversation_find_open = false;
        self.conversation_find_active_item_id = None;
        self.pending_session_search_reveal_item_id = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn select_next_conversation_find_match(
        &mut self,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let count = self.conversation_find_matches(cx).len();
        if count == 0 {
            self.conversation_find_active_index = 0;
            self.conversation_find_active_item_id = None;
            self.conversation_find_active_match_ordinal = 0;
            self.pending_session_search_reveal_item_id = None;
            cx.notify();
            return;
        }
        self.conversation_find_active_index = if delta < 0 {
            self.conversation_find_active_index
                .checked_sub(delta.unsigned_abs())
                .unwrap_or(count - 1)
        } else {
            (self.conversation_find_active_index + delta as usize) % count
        };
        self.reveal_active_conversation_find_match(cx);
    }

    pub(in crate::app) fn reveal_active_conversation_find_match(&mut self, cx: &mut Context<Self>) {
        let matches = self.conversation_find_matches(cx);
        if matches.is_empty() {
            self.conversation_find_active_index = 0;
            self.conversation_find_active_item_id = None;
            self.conversation_find_active_match_ordinal = 0;
            self.pending_session_search_reveal_item_id = None;
            cx.notify();
            return;
        }
        self.conversation_find_active_index = self
            .conversation_find_active_index
            .min(matches.len().saturating_sub(1));
        for target in &matches {
            self.timeline_process_expansion
                .insert(target.turn_id.clone(), true);
            self.invalidate_timeline_turn_measurement(&target.turn_id);
        }
        self.rebuild_timeline_sizes();
        let target = &matches[self.conversation_find_active_index];
        self.conversation_find_active_item_id = target.item_id.clone();
        // A row can hold several hits, and the entries for one row are adjacent,
        // so counting back to the row's first entry says which hit is current.
        self.conversation_find_active_match_ordinal = matches
            [..self.conversation_find_active_index]
            .iter()
            .rev()
            .take_while(|candidate| {
                candidate.item_id == target.item_id && candidate.turn_id == target.turn_id
            })
            .count();
        // The turn-level scroll below only guarantees the turn is on screen;
        // the row itself is revealed once it has been laid out.
        self.pending_session_search_reveal_item_id = target.item_id.clone();
        if let Some(turn_index) = self
            .conversation_turns()
            .iter()
            .position(|turn| turn.id == target.turn_id)
        {
            self.timeline_scroll_wheel_idle_task = None;
            self.timeline_follow.set_following_bottom(false);
            self.timeline_scroll_to_latest_pending = false;
            self.timeline_scroll_anchor_pending = false;
            self.timeline_scroll.scroll_to_reveal_item(turn_index);
        }
        cx.notify();
    }

    /// Opens the palette on a fresh query, or closes it when it is already up.
    pub(in crate::app) fn toggle_command_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.command_palette_open {
            self.close_command_palette(window, cx);
            return;
        }
        // A dialog or sheet is the topmost decision layer; the palette is a
        // workbench surface and does not stack on top of one.
        if window.has_active_dialog(cx) || window.has_active_sheet(cx) {
            return;
        }
        self.open_command_palette(window, cx);
    }

    pub(in crate::app) fn open_command_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.command_palette_open {
            return;
        }
        self.command_palette_open = true;
        self.command_palette_query.clear();
        self.command_palette_host_filter = None;
        self.session_search_highlight_item_id = None;
        self.session_search_highlight_query = None;
        // Opening shows the recent list, which only needs the sessions. The
        // index is built when the first query is typed, not here: opening the
        // palette to run a command must not read any session's history.
        self.ensure_session_search_results();
        if let Some(old) = self.global_search_nsh.take() {
            old.view.read(cx).stop();
        }
        self.ensure_global_search_nsh(window, cx);
        if let Some(host) = self.global_search_nsh.as_ref() {
            host.view.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn close_command_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.command_palette_open {
            return;
        }
        self.command_palette_open = false;
        self.session_search_generation = self.session_search_generation.saturating_add(1);
        self.session_search_index_task = None;
        self.session_search_index_loading = false;
        // The index itself stays warm: rebuilding it reads every session's
        // full timeline, which is far more expensive than keeping the
        // documents around until the next open refreshes what changed.
        self.session_search_scan_generation = self.session_search_scan_generation.wrapping_add(1);
        self.session_search_scan_task = None;
        self.remote_session_search_task = None;
        self.session_search_results = Rc::new(Vec::new());
        self.session_search_results_query = None;
        // A confirmed action may have opened a dialog of its own; focus belongs
        // there, not back on the workbench behind it.
        if !window.has_active_dialog(cx) && !window.has_active_sheet(cx) {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn clear_session_search_highlight(&mut self, cx: &mut Context<Self>) {
        let had_item = self.session_search_highlight_item_id.take().is_some();
        let had_query = self.session_search_highlight_query.take().is_some();
        let had_reveal = self.pending_session_search_reveal_item_id.take().is_some();
        if had_item || had_query || had_reveal {
            cx.notify();
        }
    }

    pub(in crate::app) fn refresh_session_search_index(&mut self, cx: &mut Context<Self>) {
        // Session search indexes authoritative timelines, so it reads them
        // through the backend facade and works against a paired runtime too.
        // When connected to a remote runtime that supports server-side
        // `search_sessions`, skip downloading 1 MiB pages of every remote
        // session onto this client — `trigger_remote_session_search` queries
        // the server directly in one compact RPC instead.
        if self.remote_client.is_some() {
            self.session_search_index_loading = false;
            self.session_search_index_task = None;
            return;
        }
        let Some(runtime) = self.backend.clone() else {
            return;
        };
        let live_session_ids = self
            .sessions
            .iter()
            .filter(|session| !self.is_bot_session_record(session))
            .map(|session| session.id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        self.session_search_index
            .retain(|session_id, _| live_session_ids.contains(session_id));
        let mut stale_sessions = self
            .sessions
            .iter()
            .filter(|session| !self.is_bot_session_record(session))
            .filter(|session| {
                self.session_search_index
                    .get(session.id.as_str())
                    .is_none_or(|entry| entry.session_updated_at_ms != session.updated_at_ms)
            })
            .cloned()
            .collect::<Vec<_>>();
        stale_sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at_ms));
        let stale_sessions = stale_sessions
            .into_iter()
            .map(|session| {
                let previous =
                    self.session_search_index
                        .get(session.id.as_str())
                        .and_then(|entry| {
                            entry
                                .resume_from_sequence
                                .map(|resume_from| (entry.documents.clone(), resume_from))
                        });
                (session, previous)
            })
            .collect::<Vec<_>>();
        self.session_search_generation = self.session_search_generation.saturating_add(1);
        let generation = self.session_search_generation;
        if stale_sessions.is_empty() {
            self.session_search_index_loading = false;
            self.session_search_index_task = None;
            return;
        }
        self.session_search_index_loading = true;
        let (signal_tx, mut signal_rx) = mpsc::unbounded_channel();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            // One session at a time, one byte-bounded page at a time: the index
            // is background work and must never crowd out what the reader is
            // waiting on.
            for (session, previous) in stale_sessions {
                // The helper projects documents on the blocking pool, so the
                // index never holds one of the two shared Tokio workers that
                // every other async caller in the workbench depends on.
                let Some((documents, resume_from_sequence)) =
                    index_session_search_documents(runtime.clone(), session.id.clone(), previous)
                        .await
                else {
                    continue;
                };
                let signal = SessionSearchIndexSignal::Indexed(SessionSearchIndexEntry {
                    session_id: session.id,
                    session_updated_at_ms: session.updated_at_ms,
                    documents: Arc::new(documents),
                    resume_from_sequence,
                });
                if signal_tx.send(signal).is_err() {
                    return;
                }
            }
            let _ = signal_tx.send(SessionSearchIndexSignal::Finished);
        });
        self.session_search_index_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(signal) = signal_rx.recv().await {
                    let finished = matches!(signal, SessionSearchIndexSignal::Finished);
                    let _ = entity.update(cx, |this, cx| {
                        if this.session_search_generation != generation {
                            return;
                        }
                        match signal {
                            SessionSearchIndexSignal::Indexed(entry) => {
                                this.session_search_index
                                    .insert(entry.session_id.as_str().to_string(), entry);
                                // An open dialog is searching a growing index;
                                // rescan so it sees the sessions that just
                                // landed without waiting for the whole pass.
                                if this.command_palette_open
                                    && !normalized_session_search_query(
                                        this.command_palette_query.as_str(),
                                    )
                                    .is_empty()
                                {
                                    this.schedule_session_search_scan(
                                        SESSION_SEARCH_INDEX_SCAN_DEBOUNCE,
                                        cx,
                                    );
                                }
                            }
                            SessionSearchIndexSignal::Finished => {
                                this.session_search_index_loading = false;
                                this.session_search_index_task = None;
                            }
                        }
                        cx.notify();
                    });
                    if finished {
                        break;
                    }
                }
                let _ = runner.await;
            },
        ));
    }

    /// Resolves everything the result scan reads against the workbench.
    ///
    /// This is the only part that has to stay on the UI thread; the scan
    /// itself is [`session_search_scan`] over the returned snapshot.
    pub(in crate::app) fn session_search_scan_sessions(&self) -> Vec<SessionSearchScanSession> {
        let mut sessions = self
            .sessions
            .iter()
            .filter(|session| !self.is_bot_session_record(session))
            .collect::<Vec<_>>();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.last_message_at_ms));
        sessions
            .into_iter()
            .map(|session| {
                let selected = self.selected_session_id.as_ref() == Some(&session.id);
                let selected_runtime = selected.then(|| self.selected_runtime_selection());
                let selected_desired_agent_id = selected_runtime
                    .as_ref()
                    .and_then(|selection| selection.as_ref().map(|selection| &selection.agent_id));
                let cached_desired_agent_id = self.session_desired_agent_id(session.id.as_str());
                let agent_id = sidebar_session_agent_id(
                    &session.agent_id,
                    selected_desired_agent_id,
                    cached_desired_agent_id,
                );
                let project_name = self
                    .workspaces
                    .iter()
                    .find(|(_, workspace)| workspace.id == session.workspace_id)
                    .map(|(project, _)| self.sidebar_project_display_name(project))
                    .unwrap_or_else(|| {
                        project_name_from_root(self.resolved_locale(), &session.workspace_root)
                    });
                SessionSearchScanSession {
                    session_id: session.id.clone(),
                    agent_id,
                    session_title: session.title.clone(),
                    project_name,
                    last_message_at_ms: session.last_message_at_ms,
                    documents: self
                        .session_search_index
                        .get(session.id.as_str())
                        .map(|entry| entry.documents.clone())
                        .unwrap_or_default(),
                }
            })
            .collect()
    }

    /// The scan for the palette's current query, recomputed on the UI thread
    /// when a scheduled scan has not landed yet.
    pub(in crate::app) fn ensure_session_search_results(&mut self) -> Rc<Vec<SessionSearchResult>> {
        let (_, stripped) = parse_global_search_host_filter(self.command_palette_query.as_str());
        let query = normalized_session_search_query(&stripped);
        if self.session_search_results_query.as_deref() != Some(query.as_str()) {
            let sessions = self.session_search_scan_sessions();
            self.session_search_results = Rc::new(session_search_scan(&query, &sessions));
            self.session_search_results_query = Some(query);
            // A pending scan would only recompute what this call just did.
            self.session_search_scan_generation =
                self.session_search_scan_generation.wrapping_add(1);
            self.session_search_scan_task = None;
        }
        self.session_search_results.clone()
    }

    /// Recomputes the palette's session results away from the UI thread.
    pub(in crate::app) fn schedule_session_search_scan(
        &mut self,
        delay: Duration,
        cx: &mut Context<Self>,
    ) {
        self.session_search_scan_generation = self.session_search_scan_generation.wrapping_add(1);
        let generation = self.session_search_scan_generation;
        self.session_search_scan_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                if !delay.is_zero() {
                    cx.background_executor().timer(delay).await;
                }
                let request = entity
                    .update(cx, |this, _| {
                        if this.session_search_scan_generation != generation {
                            return None;
                        }
                        let (_, stripped) =
                            parse_global_search_host_filter(this.command_palette_query.as_str());
                        Some((
                            normalized_session_search_query(&stripped),
                            this.session_search_scan_sessions(),
                        ))
                    })
                    .ok()
                    .flatten();
                let Some((query, sessions)) = request else {
                    return;
                };
                let scanned_query = query.clone();
                let results = cx
                    .background_executor()
                    .spawn(async move { session_search_scan(&scanned_query, &sessions) })
                    .await;
                let _ = entity.update(cx, |this, cx| {
                    if this.session_search_scan_generation != generation {
                        return;
                    }
                    this.session_search_results = Rc::new(results);
                    this.session_search_results_query = Some(query);
                    this.session_search_scan_task = None;
                    cx.notify();
                });
            },
        ));
    }

    /// Adopts a query typed into the palette: the recent list needs no document
    /// scan, so an empty query is answered in this frame, while anything else
    /// waits out the debounce.
    pub(in crate::app) fn on_command_palette_query_changed(
        &mut self,
        query: String,
        cx: &mut Context<Self>,
    ) {
        self.command_palette_query = query;
        let (_, stripped) = parse_global_search_host_filter(self.command_palette_query.as_str());
        let normalized = normalized_session_search_query(&stripped);
        if normalized.is_empty() {
            self.remote_session_search_task = None;
            self.remote_session_search_hits.clear();
            self.remote_session_search_query = None;
            self.ensure_session_search_results();
        } else {
            // The first query of a visit brings the index up to date: it
            // survives closing the palette, so this reads only the sessions
            // that changed since, and only from their last indexed turn.
            if self.session_search_index_task.is_none() {
                self.refresh_session_search_index(cx);
            }
            self.schedule_session_search_scan(SESSION_SEARCH_DEBOUNCE, cx);
            self.trigger_remote_session_search(normalized, cx);
        }
        cx.notify();
    }

    /// Confirms the palette's highlighted row addressed by `(section, row)`,
    /// matching the exact order [`Self::command_palette_sections`] builds.
    pub(in crate::app) fn on_command_palette_confirm(
        &mut self,
        section: usize,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let strings = self.strings();
        let query = self.command_palette_query.clone();
        let sections = self.command_palette_sections(&query, strings);
        let entry = sections
            .get(section)
            .and_then(|group| group.entries.get(row))
            .cloned();
        match entry {
            Some(CommandPaletteEntry::Session(result)) => {
                self.activate_command_palette_session(result, window, cx)
            }
            Some(CommandPaletteEntry::Agent(candidate)) => {
                self.activate_command_palette_agent(candidate, window, cx)
            }
            Some(CommandPaletteEntry::Setting(candidate)) => {
                self.activate_command_palette_setting(candidate, window, cx)
            }
            Some(CommandPaletteEntry::Action(action, true)) => {
                self.close_command_palette(window, cx);
                if let Some(dispatched) = command_palette_action(action) {
                    window.dispatch_action(dispatched, cx);
                }
            }
            Some(CommandPaletteEntry::Action(_, false)) => {}
            Some(CommandPaletteEntry::PluginCommand(cmd)) => {
                self.close_command_palette(window, cx);
                self.dispatch_plugin_command(
                    &cmd.plugin_id,
                    &cmd.command_id,
                    serde_json::json!({ "source": "command_palette" }),
                    window,
                    cx,
                );
            }
            None => self.close_command_palette(window, cx),
        }
    }

    /// Opens the Config Center on a matched Agent's configuration.
    pub(in crate::app) fn activate_command_palette_agent(
        &mut self,
        candidate: CommandPaletteAgentCandidate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_command_palette(window, cx);
        self.open_agent_auth_management(candidate.agent_id, cx);
    }

    /// Opens a session result and jumps to the message it matched, swapping
    /// focal authority on demand when the session belongs to another instance.
    pub(in crate::app) fn activate_command_palette_session(
        &mut self,
        result: SessionSearchResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (_, stripped) = parse_global_search_host_filter(self.command_palette_query.as_str());
        let query = normalized_session_search_query(&stripped);
        let target = result.target;
        self.session_search_highlight_item_id = None;
        self.session_search_highlight_query = target
            .as_ref()
            .and_then(|_| (!query.is_empty()).then_some(query));
        self.pending_session_search_jump = target;
        self.close_command_palette(window, cx);
        let active_id = self.runtime_registry.active_runtime_id();
        if let Some(runtime_id) = result.runtime_id
            && (runtime_id != active_id
                || (runtime_id != LOCAL_RUNTIME_ID && self.remote_client.is_none()))
        {
            self.select_scoped_session_with_options(runtime_id, result.session_id, true, true, cx);
        } else {
            self.select_session(result.session_id, cx);
            self.apply_pending_session_search_jump(cx);
            self.locate_selected_session(window, cx);
        }
    }

    /// Opens Settings on a matched entry's section and highlights that entry.
    pub(in crate::app) fn activate_command_palette_setting(
        &mut self,
        candidate: SettingsSearchCandidate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_command_palette(window, cx);
        self.open_settings(window, cx);
        self.settings_view.update(cx, |settings, cx| {
            settings.activate_settings_section(candidate.section, cx);
            settings.shortcut_note = None;
            settings.set_scroll_to_target(candidate.title.to_string(), cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn apply_pending_session_search_jump(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(target) = self.pending_session_search_jump.clone() else {
            return false;
        };
        if self.selected_session_id.as_ref() != Some(&target.session_id)
            || self.timeline.session_id.as_ref() != Some(&target.session_id)
        {
            return false;
        }
        let turns = self.conversation_turns();
        let row_matches =
            |row: &TimelineRow| {
                target.item_id.as_ref().is_some_and(|item_id| {
                    row.item_ids.iter().any(|candidate| candidate == item_id)
                }) || (row.first_sequence..=row.last_sequence).contains(&target.first_sequence)
            };
        let Some((turn_index, turn)) = turns
            .iter()
            .enumerate()
            .find(|(_, turn)| turn.id == target.turn_id || turn.rows().any(&row_matches))
        else {
            return false;
        };
        let turn_id = turn.id.clone();
        // A match inside a subagent's rows is only drawn, and so can only
        // report where it landed, once every card around it is open.
        let nested_match = |row: &&TimelineRow| match target.item_id.as_ref() {
            Some(item_id) => row.item_ids.iter().any(|candidate| candidate == item_id),
            None => row_matches(row),
        };
        if let Some(row) = turn.subagent_rows.values().flatten().find(nested_match) {
            for subagent_ref in turn.enclosing_subagent_cards(row) {
                self.timeline_command_expansion
                    .insert(timeline_subagent_card_key(&subagent_ref), true);
            }
        }
        self.pending_session_search_jump = None;
        self.session_search_highlight_item_id = target.item_id.clone();
        // Centering the turn is not enough: the matched row has to report its
        // own bounds before the offset can be nudged onto it.
        self.pending_session_search_reveal_item_id = target.item_id;
        self.timeline_process_expansion
            .insert(turn_id.clone(), true);
        self.invalidate_timeline_turn_measurement(&turn_id);
        self.timeline_scroll_wheel_idle_task = None;
        self.timeline_follow.set_following_bottom(false);
        self.timeline_scroll_to_latest_pending = false;
        self.timeline_scroll_anchor_pending = false;
        self.rebuild_timeline_sizes();
        self.timeline_scroll.scroll_to_reveal_item(turn_index);
        cx.notify();
        true
    }

    pub(in crate::app) fn selected_session(&self) -> Option<&AgentSession> {
        let selected = self.selected_session_id.as_ref()?;
        self.registered_session(selected.as_str())
    }

    /// The Agent that owns a session.
    ///
    /// The embedded browser's tab strip names the Agent session behind a page
    /// and asks here for the Agent itself, so the mark is the operating
    /// Agent's own icon instead of a generic robot. A session this client has
    /// not loaded answers `None`, which leaves the generic mark in place.
    pub(crate) fn agent_id_for_session(&self, session_id: &VibexSessionId) -> Option<&AgentId> {
        self.registered_session(session_id.as_str())
            .map(|session| &session.agent_id)
    }

    /// The workspace state key the persisted UI state was written under.
    ///
    /// The session list is not loaded yet on the first frame, so project scope
    /// falls back to the workspace the state was saved with.
    pub(in crate::app) fn restored_workspace_state_owner(&self) -> Option<String> {
        if self.ui_state.workbench.workspace_state_scope.is_session() {
            return self
                .selected_session_id
                .as_ref()
                .map(|session_id| session_id.as_str().to_string());
        }
        self.selected_session()
            .map(|session| session.workspace_id.as_str().to_string())
            .or_else(|| self.ui_state.workbench.selected_workspace_id.clone())
    }

    /// The key that scopes the workbench state `session` restores.
    ///
    /// In project scope the key is the session's project checkout, so every
    /// session looking at the same files shares one right-hand column; in
    /// session scope the key is the session itself; in group scope it is the
    /// session's group, unless the ad-hoc split is the host showing it.
    pub(in crate::app) fn workspace_state_owner(&self, session: &AgentSession) -> String {
        let scope = self.ui_state.workbench.workspace_state_scope;
        if scope.is_session() {
            return session.id.as_str().to_string();
        }
        // A session the ad-hoc split holds is shown by the split, not by its
        // group (see `active_pane_host`), and the split may put Worktrees
        // side by side. Preview tabs and file-tree paths are relative to one
        // checkout, so such a session keeps its own Worktree's column.
        let shown_by_ad_hoc_split = self.ad_hoc_pane_layout.as_ref().is_some_and(|layout| {
            layout
                .tree
                .pane_containing_session(session.id.as_str())
                .is_some()
        });
        if scope.is_group()
            && !shown_by_ad_hoc_split
            && let Some(group_id) = self
                .ui_state
                .sidebar
                .organization
                .group_of_session(session.id.as_str())
        {
            // The right rail and the preview tabs belong to the group, not to
            // the pane: switching panes must not swap the files being read.
            return format!("group:{group_id}");
        }
        session.workspace_id.as_str().to_string()
    }

    /// The workspace state key for a workspace that is being activated.
    ///
    /// Only the selected session of that workspace owns the state. Activating
    /// any other workspace leaves the key empty, so relative paths from one
    /// workspace can never render against another.
    pub(in crate::app) fn workspace_state_owner_for_workspace(
        &self,
        workspace_id: &vibex_core::WorkspaceId,
    ) -> Option<String> {
        self.selected_session()
            .filter(|session| &session.workspace_id == workspace_id)
            .map(|session| self.workspace_state_owner(session))
    }

    /// The right-hand column as it is on screen now.
    pub(in crate::app) fn current_workspace_layout(&self) -> WorkspaceLayoutState {
        WorkspaceLayoutState {
            right_rail_visible: self.ui_state.workbench.right_rail_visible,
            right_rail_width: self.ui_state.workbench.right_rail_width,
            right_rail_activity_id: self.ui_state.right_rail.selected_activity_id.clone(),
            preview_visible: self.ui_state.workbench.preview_visible,
            preview_width: self.ui_state.workbench.preview_width,
        }
    }

    /// Park the right-hand column of the scope that is on screen and install
    /// the one parked for `owner`.
    ///
    /// The rail and the editor are two halves of the same column, so
    /// they move together: switching sessions in project scope keeps both, and
    /// in session scope restores what that session last had open.
    pub(in crate::app) fn switch_workspace_layout_owner(
        &mut self,
        owner: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.workspace_layout_owner == owner {
            return;
        }
        // A column opened while no session owned it belongs to the workspace on
        // screen: the first session of that workspace inherits it when it has
        // nothing parked of its own, and a parked column always wins.
        let unowned = (self.workspace_layout_owner.is_none() && owner.is_some())
            .then(|| self.current_workspace_layout())
            .filter(|layout| !layout.is_empty());
        if let Some(previous) = self.workspace_layout_owner.take() {
            let layout = self.current_workspace_layout();
            if !layout.is_empty() {
                self.ui_state.workspace_layouts.insert(previous, layout);
            }
        }
        self.workspace_layout_owner = owner.clone();
        let parked = owner.and_then(|owner| self.ui_state.workspace_layouts.remove(&owner));
        self.apply_workspace_layout(parked.or(unowned).unwrap_or_default(), cx);
        self.queue_ui_state();
    }

    /// Install a parked right-hand column without parking the current one.
    pub(in crate::app) fn apply_workspace_layout(
        &mut self,
        layout: WorkspaceLayoutState,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.workbench.right_rail_visible = layout.right_rail_visible;
        self.ui_state.workbench.right_rail_width = layout.right_rail_width;
        self.ui_state.workbench.preview_visible = layout.preview_visible;
        self.ui_state.workbench.preview_width = layout.preview_width;
        let mode = right_rail_mode_from_activity_id(layout.right_rail_activity_id.as_deref());
        self.right_rail_mode = mode;
        self.ui_state.right_rail.selected_activity_id = layout.right_rail_activity_id;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.right_rail_mode = mode;
            cx.notify();
        });
        self.code_right_rail
            .update(cx, |right_rail, cx| right_rail.set_mode(mode, cx));
        self.set_code_preview_visible(layout.preview_visible, cx);
        // A docked panel is governed by its visibility flag; a narrow window
        // shows the same choice as an overlay instead.
        self.right_rail_overlay_open =
            !self.last_visibility.right_rail_docked && layout.right_rail_visible;
        self.preview_overlay_open = !self.last_visibility.preview_docked && layout.preview_visible;
        cx.notify();
    }

    /// Switch the setting that decides how much of the right-hand column is
    /// shared between sessions.
    pub(in crate::app) fn set_workspace_state_scope(
        &mut self,
        scope: WorkspaceStateScope,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.workbench.workspace_state_scope == scope {
            return;
        }
        self.ui_state.workbench.workspace_state_scope = scope;
        // Every parked column was keyed by the previous scope, so none of them
        // can be matched to a scope under the new one. The live column stays on
        // screen and becomes the selected session's state under the new key.
        self.ui_state.workspace_layouts.clear();
        self.workspace_layout_owner = self
            .selected_session()
            .map(|session| self.workspace_state_owner(session));
        let owner = self.workspace_layout_owner.clone();
        self.code_workbench
            .update(cx, |workbench, cx| workbench.reset_state_scopes(owner, cx));
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn session_agent_id(&self, session_id: &VibexSessionId) -> Option<AgentId> {
        self.registered_session(session_id.as_str())
            .map(|session| session.agent_id.clone())
    }

    pub(in crate::app) fn toggle_session_pin(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let pinned = !self.sidebar_state.pinned_ids.contains(session_id.as_str());
        self.set_sessions_pinned(
            std::slice::from_ref(&session_id.as_str().to_string()),
            pinned,
            cx,
        );
    }

    /// Pins or unpins every session of a menu selection as one setting.
    ///
    /// The menu shows one pin state for the selection, so the command applies
    /// that state to all of it rather than flipping each row against the rest.
    pub(in crate::app) fn set_sessions_pinned(
        &mut self,
        session_ids: &[String],
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        let mut changed_session_ids = Vec::new();
        for session_id in session_ids {
            let changed = if pinned {
                self.sidebar_state.pinned_ids.insert(session_id.clone())
            } else {
                self.sidebar_state.pinned_ids.remove(session_id)
            };
            if changed {
                changed_session_ids.push(session_id.clone());
            }
        }
        if changed_session_ids.is_empty() {
            return;
        }
        self.invalidate_sidebar_projection_cache();
        self.queue_agent_ui_state();
        self.publish_sidebar_invalidation();
        for session_id in changed_session_ids {
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetSessionPinned {
                    session_id,
                    pinned,
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_collapse_all_projects(&mut self, cx: &mut Context<Self>) {
        let project_ids = self
            .workspaces
            .iter()
            .map(|(project, _)| project.id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        let previous = self.sidebar_state.collapsed_ids.clone();
        toggle_sidebar_project_collapse_all(
            &mut self.sidebar_state.collapsed_ids,
            &mut self.collapsed_project_restore,
            &project_ids,
        );
        let next = self.sidebar_state.collapsed_ids.clone();
        let changed = previous
            .symmetric_difference(&next)
            .cloned()
            .collect::<Vec<_>>();
        self.queue_agent_ui_state();
        self.publish_sidebar_invalidation();
        for project_id in changed {
            let collapsed = next.contains(&project_id);
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetProjectCollapsed {
                    project_id,
                    collapsed,
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_collapse_all_projects_for_runtime(
        &mut self,
        runtime_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.is_focal_sidebar_runtime(runtime_id) {
            self.toggle_collapse_all_projects(cx);
            return;
        }
        let project_ids = self.sidebar_runtime_project_ids(runtime_id);
        if project_ids.is_empty() {
            return;
        }
        let mut collapsed_ids = self
            .sidebar_organization_view_for_runtime(runtime_id)
            .collapsed_project_ids;
        let previous = collapsed_ids.clone();
        let mut restore_snapshot = self.collapsed_project_restore_by_runtime.remove(runtime_id);
        toggle_sidebar_project_collapse_all(
            &mut collapsed_ids,
            &mut restore_snapshot,
            &project_ids,
        );
        if let Some(snapshot) = restore_snapshot {
            self.collapsed_project_restore_by_runtime
                .insert(runtime_id.to_string(), snapshot);
        }
        let changed = previous
            .symmetric_difference(&collapsed_ids)
            .cloned()
            .collect::<Vec<_>>();
        for project_id in changed {
            let collapsed = collapsed_ids.contains(&project_id);
            self.apply_local_collapse_mutation_if_offline(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::SetProjectCollapsed {
                    project_id,
                    collapsed,
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_collapse_all_projects_across_visible_runtimes(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let visible_ids = self.visible_aggregated_runtime_ids();
        let any_restore = visible_ids
            .iter()
            .any(|rt_id| self.sidebar_collapse_restore_active_for_runtime(rt_id));
        if any_restore {
            for rt_id in visible_ids {
                if self.sidebar_collapse_restore_active_for_runtime(&rt_id) {
                    self.toggle_collapse_all_projects_for_runtime(&rt_id, cx);
                }
            }
        } else {
            for rt_id in visible_ids {
                if self.sidebar_runtime_has_projects(&rt_id) {
                    self.toggle_collapse_all_projects_for_runtime(&rt_id, cx);
                }
            }
        }
    }

    pub(in crate::app) fn toggle_collapse_all_projects_for_toolbar(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        match self.sidebar_toolbar_target_runtime_id() {
            Some(runtime_id) => self.toggle_collapse_all_projects_for_runtime(&runtime_id, cx),
            None => self.toggle_collapse_all_projects_across_visible_runtimes(cx),
        }
    }

    pub(in crate::app) fn reveal_sidebar_organization_ancestors(
        &mut self,
        item: SidebarOrganizationItem,
    ) -> bool {
        let mut current = item;
        let mut seen = BTreeSet::new();
        let mut revealed = false;
        while let Some(parent_id) = self.ui_state.sidebar.organization.parent_of(&current) {
            if !seen.insert(parent_id.clone()) {
                break;
            }
            revealed |= self
                .ui_state
                .sidebar
                .organization
                .collapsed_folder_ids
                .remove(&parent_id);
            current = SidebarOrganizationItem::Folder(parent_id);
        }
        revealed
    }

    pub(in crate::app) fn locate_selected_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.selected_session().cloned() else {
            if let Some((pending_rt, _)) = self.pending_scoped_session_focus.clone()
                && self.reveal_runtime_in_sidebar(&pending_rt, true)
            {
                self.publish_sidebar_invalidation();
                cx.notify();
            }
            return;
        };
        let mut revealed = false;
        if self.bot_shell.bot_mode && !self.is_bot_session_record(&session) {
            self.bot_shell.bot_mode = false;
            self.bot_shell.nsh_subview = None;
            self.bot_shell.nsh_file_preview = None;
            self.bot_shell.nsh_idle_review_open = false;
            self.pause_bot_nsh_host();
            revealed = true;
        }
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        revealed |= self.reveal_runtime_in_sidebar(&active_id, true);
        // The button promises to bring the open session's row into view, so a
        // filter that hides it is cleared rather than silently leaving the
        // reader on a column with no row to scroll to. Every other frame keeps
        // the filter: only this explicit jump widens the list.
        if self.sidebar_session_filter.narrowed()
            && self.sidebar_filtered_groups().iter().all(|group| {
                !group
                    .compact_sessions
                    .iter()
                    .any(|candidate| candidate.id == session.id)
            })
        {
            self.sidebar_session_filter = SidebarSessionFilters::default();
            self.publish_sidebar_invalidation();
            revealed = true;
        }
        revealed |= reveal_sidebar_session(
            &mut self.sidebar_state.collapsed_ids,
            &mut self.ui_state.sidebar.collapsed_workspace_ids,
            session.project_id.as_str(),
            session.workspace_id.as_str(),
            self.ui_state.sidebar.hierarchy_mode,
        );
        revealed |= self.reveal_sidebar_organization_ancestors(SidebarOrganizationItem::Project(
            session.project_id.as_str().to_string(),
        ));
        revealed |= self.reveal_sidebar_organization_ancestors(SidebarOrganizationItem::Session(
            session.id.as_str().to_string(),
        ));
        if self.delegated_sessions.contains_key(session.id.as_str()) {
            self.reveal_delegated_session(session.id.as_str(), cx);
            revealed = true;
        }
        if revealed {
            self.collapsed_project_restore = None;
            self.queue_agent_ui_state();
            self.publish_sidebar_invalidation();
        }
        self.cancel_pending_sidebar_instance_tab_scroll_restore();
        let selected_session_scroll_anchor = self.selected_session_scroll_anchor.clone();
        let sidebar_scroll = self.sidebar_scroll.clone();
        let scroll_to_selected = move |window: &mut Window, cx: &mut App| {
            selected_session_scroll_anchor.scroll_to(window, cx);
            window.on_next_frame(move |_, _| {
                let offset = sidebar_scroll.offset();
                // ScrollAnchor targets both axes. The session row starts after the
                // sidebar padding, so keep this vertical-only list at x = 0.
                sidebar_scroll.set_offset(point(px(0.0), offset.y));
            });
        };
        if revealed {
            // Let the expanded project/workspace/instance render before reading the row anchor.
            window.on_next_frame(scroll_to_selected);
        } else {
            scroll_to_selected(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_sidebar_hierarchy_mode(&mut self, cx: &mut Context<Self>) {
        self.ui_state.sidebar.hierarchy_mode = match self.ui_state.sidebar.hierarchy_mode {
            SidebarHierarchyMode::Compact => SidebarHierarchyMode::Detailed,
            SidebarHierarchyMode::Detailed => SidebarHierarchyMode::Compact,
        };
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn queue_ui_state(&mut self) {
        if let Some(writer) = self.ui_writer.as_mut() {
            writer.queue(self.ui_state.clone(), unix_timestamp_ms());
            if let Err(error) = writer.flush_if_due(unix_timestamp_ms()) {
                self.persistence_note = Some(format!("UI state flush failed: {error}"));
            }
        }
    }

    pub(in crate::app) fn flush_ui_state_now(&mut self) {
        if let Some(writer) = self.ui_writer.as_mut() {
            writer.queue(self.ui_state.clone(), unix_timestamp_ms());
            if let Err(error) = writer.flush() {
                self.persistence_note = Some(format!("UI state flush failed: {error}"));
            }
        }
    }

    pub(in crate::app) fn queue_agent_ui_state(&mut self) {
        self.ui_state.workbench.selected_session_id = self
            .selected_session_id
            .as_ref()
            .map(|session_id| session_id.as_str().to_string());
        self.ui_state.sidebar.session_order = self.sidebar_state.row_order.clone();
        self.ui_state.sidebar.pinned_session_ids = self.sidebar_state.pinned_ids.clone();
        self.ui_state.sidebar.collapsed_project_ids = self.sidebar_state.collapsed_ids.clone();
        self.queue_ui_state();
    }

    pub(crate) fn persist_code_workbench_state(
        &mut self,
        state: CodeWorkbenchPersistedState,
        cx: &mut Context<Self>,
    ) {
        self.apply_code_workbench_state(state);
        let previous_note = self.persistence_note.clone();
        self.queue_ui_state();
        if self.persistence_note != previous_note {
            cx.notify();
        }
    }

    pub(in crate::app) fn apply_code_workbench_state(
        &mut self,
        state: CodeWorkbenchPersistedState,
    ) {
        if !self.ui_state.workbench.remember_layout {
            return;
        }
        self.ui_state.preview.layout = state.preview;
        self.ui_state.preview.layout_scopes = state.preview_layouts;
        if let Some(recovery) = state.recovery {
            self.ui_state.preview.editor_recovery = recovery;
        }
        self.ui_state.preview.editor_soft_wrap = state.editor_soft_wrap;
        self.ui_state.preview.editor_show_whitespaces = state.editor_show_whitespaces;
        self.ui_state.preview.editor_autosave = state.editor_autosave;
        self.ui_state.preview.editor_autosave_delay_ms = state.editor_autosave_delay_ms;
        self.ui_state.workbench.selected_workspace_id = state.workspace_id;
        self.ui_state.workbench.selected_file_path = state.selected_file_path;
        self.ui_state.workbench.selected_git_path = state.selected_git_path;
        self.ui_state.terminal.selected_terminal_id = state.selected_terminal_id;
    }

    pub(super) fn sync_agent_streaming_surface_visibility(&mut self) {
        let visible = self.is_bot_stage_open()
            || self.session_popouts.has_any()
            || (self.ui_state.workbench.active_tab == "agent" && !self.new_session_open);
        let was_visible = self
            .agent_streaming_surface_visible
            .swap(visible, Ordering::Release);
        if visible != was_visible {
            // The event bridge may discard presentation-only chunks while the
            // Agent surface is hidden. Force one authoritative catch-up when
            // the surface changes visibility in either direction so startup
            // on a non-Agent tab is covered as well. Every stored view is
            // marked, not just the borrowed one, because a group pane can be
            // showing a session the sidebar did not select.
            self.timeline.mark_lagged();
            for view in self.session_views.values_mut() {
                view.timeline.mark_lagged();
            }
            for state in self.child_agent_timelines.values_mut() {
                state.timeline.mark_lagged();
            }
        }
        if !visible {
            self.agent_poll_task = None;
        }
    }

    pub(in crate::app) fn current_workbench_route(&self) -> WorkbenchRoute {
        let mut route = workbench_route(&self.ui_state, self.selected_session_id.as_ref());
        route.runtime_id = Some(self.runtime_registry.active_runtime_id().to_string());
        route.usage_session_id = self
            .usage_session_filter
            .as_ref()
            .map(|id| id.as_str().to_string());
        route
    }

    pub(in crate::app) fn sync_current_navigation_entry(&mut self) {
        let route = self.current_workbench_route();
        self.navigation_history.replace(route);
    }

    pub(in crate::app) fn push_current_navigation_entry(&mut self) {
        let route = self.current_workbench_route();
        self.navigation_history.push(route);
    }

    pub(in crate::app) fn apply_workbench_route(
        &mut self,
        route: WorkbenchRoute,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.home_arena.update(cx, |arena, cx| arena.close(cx));
        let right_rail_activity_id = route_right_rail_activity_id(&route.right_rail);
        let selected_file_path = route.selected_file_path.clone();
        let selected_git_path = route.selected_git_path.clone();
        let selected_terminal_id = route.selected_terminal_id.clone();
        let was_management = self.ui_state.workbench.active_tab == "management";
        let was_usage = self.ui_state.workbench.active_tab == "usage";
        let was_forge = self.ui_state.workbench.active_tab == "forge";
        self.ui_state.workbench.active_tab = match route.primary_tab.as_str() {
            "management" => "management".to_string(),
            "usage" => "usage".to_string(),
            "forge" => "forge".to_string(),
            "workflows" if self.ui_state.developer.workflows_beta => "workflows".to_string(),
            _ => "agent".to_string(),
        };
        self.sync_agent_streaming_surface_visibility();
        self.sync_activity_rail_stage_auto_collapse(self.is_stage_page_open());
        self.sync_bot_browser_surface_activity(cx);
        if self.ui_state.workbench.active_tab != "agent" {
            self.clear_suggestions();
        }
        self.usage_session_filter = route
            .usage_session_id
            .as_deref()
            .and_then(|id| VibexSessionId::parse(id.to_string()).ok());
        self.ui_state.workbench.selected_workspace_id = route.workspace_id;
        self.ui_state.workbench.selected_file_path = selected_file_path.clone();
        self.ui_state.workbench.selected_git_path = selected_git_path.clone();
        self.ui_state.terminal.selected_terminal_id = selected_terminal_id.clone();
        self.ui_state.workbench.right_rail_visible = right_rail_activity_id.is_some();
        if let Some(activity_id) = right_rail_activity_id {
            let mode = right_rail_mode_from_activity_id(Some(&activity_id));
            self.ui_state.right_rail.selected_activity_id = Some(activity_id);
            self.right_rail_mode = mode;
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.right_rail_mode = mode;
                cx.notify();
            });
            self.code_right_rail
                .update(cx, |right_rail, cx| right_rail.set_mode(mode, cx));
        }

        let active_id = self.runtime_registry.active_runtime_id().to_string();
        let parsed_session_id = route
            .session_id
            .as_deref()
            .and_then(|session_id| VibexSessionId::parse(session_id).ok());
        if let Some(target_rt) = route.runtime_id.as_ref()
            && (target_rt != &active_id
                || (target_rt != LOCAL_RUNTIME_ID && self.remote_client.is_none()))
        {
            if let Some(session_id) = parsed_session_id {
                self.select_scoped_session_with_options(
                    target_rt.clone(),
                    session_id,
                    false,
                    true,
                    cx,
                );
            } else {
                self.reveal_runtime_in_sidebar(target_rt, true);
                self.switch_to_runtime(target_rt.clone(), cx);
            }
        } else if let Some(session_id) = parsed_session_id.filter(|session_id| {
            self.sessions
                .iter()
                .any(|session| &session.id == session_id)
        }) {
            self.reveal_runtime_in_sidebar(&active_id, false);
            self.select_session_with_history(session_id, false, cx);
        }
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.restore_navigation_selection(
                selected_file_path,
                selected_git_path,
                selected_terminal_id,
                window,
                cx,
            )
        });

        if self.ui_state.workbench.active_tab == "management" {
            if !was_management {
                self.management_view.update(cx, |management, cx| {
                    management.collapse_dismissed_route_group_recommendations(cx);
                });
            }
            if let Some(runtime) = self.local_authority() {
                self.management_view.update(cx, |management, cx| {
                    management.set_runtime(runtime.clone(), cx)
                });
            }
            self.sync_management_agent_ordering(cx);
            self.sync_management_pairing_context(cx);
            if !was_management {
                self.management_view
                    .update(cx, |management, cx| management.trigger_page_enter(cx));
            }
        } else if self.ui_state.workbench.active_tab == "usage" {
            let session_filter = self.usage_session_filter.clone();
            self.usage_view.update(cx, |usage, _| {
                usage.set_session_filter(session_filter.clone())
            });
            self.sync_usage_view_backends(cx);
            self.usage_view.update(cx, |usage, cx| {
                if !was_usage {
                    usage.prepare_page_enter();
                }
                usage.activate(session_filter, cx);
            });
        } else if self.ui_state.workbench.active_tab == "forge" {
            let workspace_id = if self
                .config_bound_runtime_id
                .as_deref()
                .is_some_and(|id| id != LOCAL_RUNTIME_ID)
            {
                self.forge_hub_view.read(cx).current_workspace_id()
            } else {
                self.resolve_active_forge_workspace_id()
                    .or_else(|| self.forge_hub_view.read(cx).current_workspace_id())
            };
            self.forge_hub_view.update(cx, |hub, cx| {
                hub.activate(workspace_id, None, false, cx);
                if !was_forge {
                    hub.trigger_page_enter(cx);
                }
            });
        } else if self.ui_state.developer.workflows_beta
            && self.ui_state.workbench.active_tab == "workflows"
        {
            self.sync_workflow_flowchart_workspace_context(cx);
            self.workflow_flowchart_view
                .update(cx, |wf, cx| wf.activate(cx));
        }
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn navigate_back(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let route = self.navigation_history.back().cloned();
        if let Some(route) = route {
            self.apply_workbench_route(route, window, cx);
            true
        } else {
            false
        }
    }

    pub(in crate::app) fn navigate_forward(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let route = self.navigation_history.forward().cloned();
        if let Some(route) = route {
            self.apply_workbench_route(route, window, cx);
            true
        } else {
            false
        }
    }

    pub(in crate::app) fn sidebar_panel_width(&self, visibility: WorkbenchVisibility) -> f32 {
        clamp_sidebar_panel_width(
            self.ui_state.workbench.sidebar_width,
            visibility.layout.viewport_width,
        )
    }

    /// The width the sidebar takes away from the preview panel.
    pub(in crate::app) fn preview_sidebar_reservation(
        &self,
        visibility: WorkbenchVisibility,
    ) -> f32 {
        let rail = if self.left_activity_rail_docked(visibility) {
            LEFT_ACTIVITY_RAIL_WIDTH
        } else {
            0.0
        };
        let tree = if visibility.sidebar_docked && self.ui_state.workbench.sidebar_visible {
            self.sidebar_panel_width(visibility)
        } else {
            0.0
        };
        rail + tree
    }

    pub(in crate::app) fn right_activity_bar_outer_width(&self) -> f32 {
        if self.is_unified_right_panel_style() {
            0.0
        } else if self.is_floating_sheets_style() {
            RIGHT_ACTIVITY_BAR_WIDTH + FLOATING_SHEET_GAP + FLOATING_SHEET_OUTER_MARGIN
        } else {
            RIGHT_ACTIVITY_BAR_WIDTH
        }
    }

    /// The width the window's right edge takes away from the preview panel.
    pub(in crate::app) fn preview_right_edge_reservation(
        &self,
        visibility: WorkbenchVisibility,
    ) -> f32 {
        let extra_sheet_frame =
            if !self.is_unified_right_panel_style() && self.is_floating_sheets_style() {
                FLOATING_SHEET_GAP + FLOATING_SHEET_OUTER_MARGIN
            } else {
                0.0
            };
        if !self.is_unified_right_panel_style()
            && visibility.right_rail_docked
            && self.right_rail_visible_flag()
        {
            self.right_rail_panel_width(visibility) + extra_sheet_frame
        } else if self.is_unified_right_panel_style() {
            0.0
        } else {
            RIGHT_ACTIVITY_BAR_WIDTH + extra_sheet_frame
        }
    }

    /// The width the docked preview panel is drawn at.
    ///
    /// The stored width is the reader's own choice, made with the panel's left
    /// seam, so every docked shell honours it. A Medium window used to pin the
    /// panel to the shell's own minimum instead: the seam then moved a number
    /// nothing painted, while the session page beside it kept every pixel the
    /// pinned panel did not use and could not be dragged any narrower. Compact
    /// still follows the shell, because the panel is a sheet there and draws no
    /// seam of its own.
    pub(in crate::app) fn preview_panel_width(&self, visibility: WorkbenchVisibility) -> f32 {
        match visibility.layout.kind {
            ShellKind::Wide | ShellKind::Medium => resolved_preview_panel_width(
                self.ui_state.workbench.preview_width,
                visibility.layout.viewport_width as f32,
                visibility.layout.preview_min_width,
                self.preview_sidebar_reservation(visibility),
                self.preview_right_edge_reservation(visibility),
            ),
            ShellKind::Compact => visibility.layout.preview_min_width,
        }
    }

    /// Full width the docked preview panel spans when expanded across the
    /// session column into full screen.
    pub(in crate::app) fn preview_panel_fullscreen_width(
        &self,
        visibility: WorkbenchVisibility,
    ) -> f32 {
        let unified = self.is_unified_right_panel_style();
        let extra_sheet_frame = if !unified && self.is_floating_sheets_style() {
            FLOATING_SHEET_GAP + FLOATING_SHEET_OUTER_MARGIN
        } else {
            0.0
        };
        let right_rail_reserved =
            if !unified && visibility.right_rail_docked && self.right_rail_panel_open() {
                self.right_rail_panel_width(visibility)
            } else if unified {
                0.0
            } else {
                RIGHT_ACTIVITY_BAR_WIDTH
            };
        let plugin_wb_reserved = if !self.plugin_slots.open_workbench_tabs.is_empty() {
            420.0
        } else {
            0.0
        };
        preview_panel_full_width(
            visibility.layout.viewport_width as f32,
            visibility.layout.preview_min_width,
            self.preview_sidebar_reservation(visibility),
            right_rail_reserved + extra_sheet_frame + plugin_wb_reserved,
        )
    }

    /// Live preview width while the user drags the editor seam past its docked
    /// maximum across the remaining session column toward full screen.
    pub(in crate::app) fn preview_panel_overdrag_width(
        &self,
        visibility: WorkbenchVisibility,
    ) -> Option<f32> {
        if self.preview_fullscreen_active || !visibility.preview_docked {
            return None;
        }
        let drag = self.right_panel_resize_drag?;
        if drag.panel != RightPanelKind::Preview {
            return None;
        }
        let overdrag_width = drag.overdrag_width?;
        let full_width = self.preview_panel_fullscreen_width(visibility);
        let clamped = overdrag_width.min(full_width);
        (clamped > self.preview_panel_width(visibility)).then_some(clamped)
    }

    pub(in crate::app) fn right_rail_panel_width(&self, visibility: WorkbenchVisibility) -> f32 {
        self.ui_state.workbench.right_rail_width.clamp(
            RIGHT_RAIL_PANEL_MIN_WIDTH,
            right_rail_panel_max_width(visibility.layout.viewport_width),
        )
    }

    pub(in crate::app) fn workbench_auto_collapse(
        &self,
        visibility: WorkbenchVisibility,
        _cx: &Context<Self>,
    ) -> WorkbenchAutoCollapseState {
        let preview_fullscreen = self.preview_fullscreen_active;
        let agent_workbench_active = !(self.ui_state.bot_sidebar.enabled
            && self.bot_shell.bot_mode)
            && self.ui_state.workbench.active_tab == "agent";
        let management_open = self.ui_state.workbench.active_tab == "management";
        let usage_open = self.ui_state.workbench.active_tab == "usage";
        let forge_open = self.ui_state.workbench.active_tab == "forge";
        let workflows_open = self.ui_state.developer.workflows_beta
            && self.ui_state.workbench.active_tab == "workflows";
        let preview_side_open = agent_workbench_active
            && visibility.preview_docked
            && self.preview_visible_flag()
            && !preview_fullscreen;
        // Full screen moves the panel into the workbench column, so the rail
        // keeps its width and the auto-collapse has to count it.
        let right_rail_open = agent_workbench_active
            && visibility.right_rail_docked
            && self.right_rail_visible_flag();
        let sidebar_open = (agent_workbench_active
            || management_open
            || usage_open
            || forge_open
            || workflows_open)
            && visibility.sidebar_docked
            && self.ui_state.workbench.sidebar_visible;

        calculate_workbench_auto_collapse(
            visibility.layout.viewport_width,
            sidebar_open,
            right_rail_open,
            preview_side_open,
            self.sidebar_panel_width(visibility),
            self.right_rail_panel_width(visibility),
        )
    }

    pub(in crate::app) fn right_rail_docks_when_open(&self, _cx: &Context<Self>) -> bool {
        let visibility = WorkbenchVisibility::resolve(
            self.last_visibility.layout.viewport_width,
            self.last_visibility.layout.viewport_height,
        );
        visibility.right_rail_docked
            && !(self.ui_state.bot_sidebar.enabled && self.bot_shell.bot_mode)
            && self.ui_state.workbench.active_tab == "agent"
    }

    pub(in crate::app) fn sidebar_resize_limits(
        &self,
        visibility: WorkbenchVisibility,
        _cx: &Context<Self>,
    ) -> Option<(f32, f32)> {
        if !visibility.sidebar_docked {
            return None;
        }
        Some((
            SIDEBAR_PANEL_MIN_WIDTH,
            sidebar_panel_max_width(visibility.layout.viewport_width),
        ))
    }

    pub(in crate::app) fn update_sidebar_resize(&mut self, window_x: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.sidebar_resize_drag else {
            return;
        };
        let width = (drag.start_width + window_x - drag.start_window_x)
            .round()
            .clamp(drag.min_width, drag.max_width);
        if (width - self.ui_state.workbench.sidebar_width).abs() < f32::EPSILON {
            return;
        }
        self.ui_state.workbench.sidebar_width = width;
        cx.notify();
    }

    pub(in crate::app) fn finish_sidebar_resize(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.sidebar_resize_drag.take() else {
            return;
        };
        if (self.ui_state.workbench.sidebar_width - drag.start_width).abs() >= 1.0 {
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(in crate::app) fn update_composer_terminal_resize(
        &mut self,
        window_y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.composer_terminal_resize_drag else {
            return;
        };
        // The handle sits on the terminal's top edge: dragging up grows it.
        let height = (drag.start_height - (window_y - drag.start_window_y))
            .round()
            .clamp(drag.min_height, drag.max_height);
        if (height - self.composer_terminal_height).abs() < f32::EPSILON {
            return;
        }
        self.composer_terminal_height = height;
        cx.notify();
    }

    pub(in crate::app) fn finish_composer_terminal_resize(&mut self, cx: &mut Context<Self>) {
        if self.composer_terminal_resize_drag.take().is_some() {
            cx.notify();
        }
    }

    pub(in crate::app) fn composer_terminal_height_limits(&self) -> (f32, f32) {
        let min_height = COMPOSER_TERMINAL_MIN_HEIGHT_PX;
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        let max_height = (viewport_height - COMPOSER_TERMINAL_MAX_HEIGHT_INSET_PX).max(min_height);
        (min_height, max_height)
    }

    pub(in crate::app) fn adjust_sidebar_width(&mut self, delta: f32, cx: &mut Context<Self>) {
        let Some((min_width, max_width)) = self.sidebar_resize_limits(self.last_visibility, cx)
        else {
            return;
        };
        let width = (self.sidebar_panel_width(self.last_visibility) + delta)
            .round()
            .clamp(min_width, max_width);
        if (width - self.ui_state.workbench.sidebar_width).abs() < f32::EPSILON {
            return;
        }
        self.ui_state.workbench.sidebar_width = width;
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn on_sidebar_resize_key_down(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = match event.keystroke.key.as_str() {
            "left" => -SIDEBAR_RESIZE_KEYBOARD_STEP,
            "right" => SIDEBAR_RESIZE_KEYBOARD_STEP,
            _ => return,
        };
        self.adjust_sidebar_width(delta, cx);
        cx.stop_propagation();
    }

    pub(in crate::app) fn right_panel_resize_limits(
        &self,
        panel: RightPanelKind,
        visibility: WorkbenchVisibility,
        _cx: &Context<Self>,
    ) -> Option<(f32, f32)> {
        let panel_visible = match panel {
            RightPanelKind::Preview => {
                visibility.preview_docked
                    && if self.is_unified_right_panel_style() {
                        self.unified_right_panel_open()
                    } else {
                        self.preview_visible_flag()
                    }
            }
            RightPanelKind::RightRail => {
                (visibility.right_rail_docked && self.right_rail_visible_flag())
                    || (!visibility.right_rail_docked && self.right_rail_overlay_open)
            }
        };
        // Full screen puts the panel in the workbench column, so its own
        // resize handle is gone while the rail beside it keeps working.
        let preview_panel_fullscreen =
            matches!(panel, RightPanelKind::Preview) && self.preview_fullscreen_active;
        if !panel_visible || preview_panel_fullscreen {
            return None;
        }
        match panel {
            RightPanelKind::Preview => Some(preview_panel_width_limits(
                visibility.layout.viewport_width as f32,
                visibility.layout.preview_min_width,
                self.preview_sidebar_reservation(visibility),
                self.preview_right_edge_reservation(visibility),
            )),
            RightPanelKind::RightRail => Some((
                RIGHT_RAIL_PANEL_MIN_WIDTH,
                right_rail_panel_max_width(visibility.layout.viewport_width),
            )),
        }
    }

    pub(in crate::app) fn right_panel_width(
        &self,
        panel: RightPanelKind,
        visibility: WorkbenchVisibility,
    ) -> f32 {
        match panel {
            RightPanelKind::Preview => self.preview_panel_width(visibility),
            RightPanelKind::RightRail => self.right_rail_panel_width(visibility),
        }
    }

    pub(in crate::app) fn set_right_panel_width(&mut self, panel: RightPanelKind, width: f32) {
        match panel {
            RightPanelKind::Preview => self.ui_state.workbench.preview_width = width,
            RightPanelKind::RightRail => self.ui_state.workbench.right_rail_width = width,
        }
    }

    pub(in crate::app) fn update_right_panel_resize(
        &mut self,
        window_x: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.right_panel_resize_drag else {
            return;
        };
        if drag.panel == RightPanelKind::Preview
            && let Some(fullscreen_width) = drag.fullscreen_width
        {
            match resolve_preview_resize_drag(
                drag.start_width,
                drag.start_window_x,
                window_x,
                drag.min_width,
                drag.max_width,
                fullscreen_width,
            ) {
                PreviewResizeDragUpdate::Docked(width) => {
                    let overdrag_changed = drag.overdrag_width.is_some();
                    if let Some(active) = self.right_panel_resize_drag.as_mut() {
                        active.overdrag_width = None;
                    }
                    let width_changed =
                        (width - self.right_panel_width(drag.panel, self.last_visibility)).abs()
                            >= f32::EPSILON;
                    if !width_changed && !overdrag_changed {
                        return;
                    }
                    self.set_right_panel_width(drag.panel, width);
                    cx.notify();
                }
                PreviewResizeDragUpdate::Overdrag(overdrag_width) => {
                    let docked_changed = (drag.max_width
                        - self.right_panel_width(drag.panel, self.last_visibility))
                    .abs()
                        >= f32::EPSILON;
                    let overdrag_changed = drag
                        .overdrag_width
                        .is_none_or(|prev| (prev - overdrag_width).abs() >= f32::EPSILON);
                    if !docked_changed && !overdrag_changed {
                        return;
                    }
                    self.set_right_panel_width(drag.panel, drag.max_width);
                    if let Some(active) = self.right_panel_resize_drag.as_mut() {
                        active.overdrag_width = Some(overdrag_width);
                    }
                    cx.notify();
                }
                PreviewResizeDragUpdate::EnterFullscreen => {
                    self.right_panel_resize_drag = None;
                    self.set_right_panel_width(drag.panel, drag.restore_width);
                    self.code_workbench
                        .update(cx, |workbench, cx| workbench.enter_fullscreen(cx));
                    cx.notify();
                }
            }
            return;
        }
        let width = resized_right_panel_width(
            drag.start_width,
            drag.start_window_x,
            window_x,
            drag.min_width,
            drag.max_width,
        );
        if (width - self.right_panel_width(drag.panel, self.last_visibility)).abs() < f32::EPSILON {
            return;
        }
        self.set_right_panel_width(drag.panel, width);
        cx.notify();
    }

    pub(in crate::app) fn finish_right_panel_resize(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.right_panel_resize_drag.take() else {
            return;
        };
        if drag.panel == RightPanelKind::Preview && drag.overdrag_width.is_some() {
            // Releasing inside the overdrag zone before reaching the left edge
            // glides the panel back to its docked ceiling so the session column
            // keeps its minimum width.
            self.preview_fullscreen_sweep = true;
        }
        if (self.right_panel_width(drag.panel, self.last_visibility) - drag.start_width).abs()
            >= 1.0
        {
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(in crate::app) fn drag_fps_hud(
        &mut self,
        cursor: Point<Pixels>,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.fps_hud_drag else {
            return;
        };
        if !cx.has_active_drag() {
            // The pointer left the window without a mouse up reaching the
            // workbench, so the HUD stops following it.
            self.fps_hud_drag = None;
            return;
        }
        let offset = dragged_fps_hud_offset(drag.offset, drag.start_cursor, cursor, viewport);
        if offset == self.fps_hud_offset {
            return;
        }
        self.fps_hud_offset = offset;
        cx.notify();
    }

    pub(in crate::app) fn finish_fps_hud_drag(&mut self, cx: &mut Context<Self>) {
        if self.fps_hud_drag.take().is_none() {
            return;
        }
        cx.notify();
    }

    pub(in crate::app) fn set_fps_monitor_enabled(
        &mut self,
        enabled: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.developer.show_fps_monitor = enabled;
        if enabled {
            // Every open starts from the middle of the window rather than
            // wherever the last drag left the HUD.
            self.fps_hud_offset = FpsHudOffset::default();
            self.start_fps_monitor_recording(window.window_handle().window_id(), cx);
        } else {
            // Dropping the monitor releases GPUI's frame trace and the HUD's
            // resource sampler; dropping the recorder stops the sampling task.
            self.fps_monitor = None;
            self.fps_hud_drag = None;
            self.fps_monitor_recorder = None;
        }
        self.queue_ui_state();
        cx.notify();
    }

    /// Records what the developer FPS HUD measures into the diagnostics folder,
    /// once per [`performance_log::SAMPLE_INTERVAL`], until the HUD is switched
    /// off or the write fails.
    pub(in crate::app) fn start_fps_monitor_recording(
        &mut self,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) {
        if self.fps_monitor_recorder.is_some() {
            return;
        }
        let Some(path) = self
            .config
            .as_ref()
            .map(|config| performance_log::fps_monitor_log_path(&config.home_dir))
        else {
            return;
        };
        let workbench = cx.weak_entity();
        self.fps_monitor_recorder = Some(cx.spawn(async move |_, cx| {
            let mut recorder = performance_log::FpsMonitorRecorder::new(window_id, path);
            loop {
                cx.background_executor()
                    .timer(performance_log::SAMPLE_INTERVAL)
                    .await;
                // Context that decides how the interval should be read: an
                // inactive window is throttled, and the same build costs more
                // in a large session than in an empty one.
                let context = workbench
                    .update(cx, |this, _| performance_log::FpsMonitorContext {
                        window_active: !motion::window_is_inactive(),
                        session_count: this.sessions.len() as u32,
                        timeline_rows: this.timeline.items.len() as u32,
                    })
                    .unwrap_or_default();
                recorder.set_context(context);
                let Some(line) = recorder.sample_line() else {
                    continue;
                };
                let path = recorder.path().to_path_buf();
                let write = cx.background_spawn(async move {
                    performance_log::append_sample_line(&path, &line)
                });
                if let Err(error) = write.await {
                    // Writing is the whole point of the recording, so a failure
                    // ends it and says so rather than losing samples quietly.
                    let _ = workbench.update(cx, |this, cx| {
                        this.persistence_note = Some(format!(
                            "FPS monitor samples could not be written ({error})"
                        ));
                        cx.notify();
                    });
                    return;
                }
            }
        }));
    }

    pub(in crate::app) fn adjust_right_panel_width(
        &mut self,
        panel: RightPanelKind,
        delta: f32,
        cx: &mut Context<Self>,
    ) {
        let Some((minimum, maximum)) =
            self.right_panel_resize_limits(panel, self.last_visibility, cx)
        else {
            return;
        };
        let width = (self.right_panel_width(panel, self.last_visibility) + delta)
            .round()
            .clamp(minimum, maximum);
        self.set_right_panel_width(panel, width);
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn sidebar_active_visible(&self) -> bool {
        (self.last_visibility.sidebar_docked && self.ui_state.workbench.sidebar_visible)
            || self.sidebar_overlay_open
    }

    pub(in crate::app) fn close_sidebar_hover_preview(&mut self) {
        self.sidebar_hover_preview_close_task = None;
        self.sidebar_hover_preview_open = false;
        self.sidebar_hover_sources &= !(SidebarHoverSource::FloatingPanel as u8);
        // The menu entity that armed the latch is gone; clear it so a stale
        // latch can never keep a future preview permanently open.
        self.sidebar_menu_hover_latch = false;
    }

    pub(in crate::app) fn retain_sidebar_hover_preview(&mut self) {
        self.sidebar_hover_preview_close_task = None;
    }

    pub(in crate::app) fn set_sidebar_context_menu_target_for_runtime_menu(
        &mut self,
        menu_id: EntityId,
        runtime_id: String,
        target: SidebarContextMenuTarget,
        cx: &mut Context<Self>,
    ) {
        let changed = self.sidebar_context_menu_target.as_ref() != Some(&target)
            || self.sidebar_context_menu_id != Some(menu_id)
            || self.sidebar_context_menu_runtime_id.as_deref() != Some(runtime_id.as_str());
        self.sidebar_context_menu_id = Some(menu_id);
        self.sidebar_context_menu_runtime_id = Some(runtime_id);
        self.sidebar_context_menu_target = Some(target);
        if changed {
            cx.notify();
        }
    }

    pub(in crate::app) fn clear_sidebar_context_menu_target_for_menu(
        &mut self,
        menu_id: EntityId,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_context_menu_id == Some(menu_id) {
            self.sidebar_context_menu_id = None;
            self.sidebar_context_menu_runtime_id = None;
            if self.sidebar_context_menu_target.take().is_some() {
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn clear_sidebar_context_menu_target(&mut self, cx: &mut Context<Self>) {
        self.sidebar_context_menu_id = None;
        self.sidebar_context_menu_runtime_id = None;
        if self.sidebar_context_menu_target.take().is_some() {
            cx.notify();
        }
    }

    /// Marks the sidebar row that owns `menu` and clears the highlight when
    /// that specific popup dismisses (item click, Escape, or outside click).
    /// Comparing `menu_id` keeps an older menu's dismiss from clearing a newly
    /// opened menu's target.
    #[cfg(test)]
    pub(in crate::app) fn bind_sidebar_context_menu_target(
        menu: &Entity<PopupMenu>,
        target: SidebarContextMenuTarget,
        entity: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let runtime_id = entity
            .read_with(cx, |this, _| this.active_sidebar_runtime_id())
            .unwrap_or_else(|_| LOCAL_RUNTIME_ID.to_string());
        Self::bind_sidebar_context_menu_target_for_runtime(
            menu, runtime_id, target, entity, window, cx,
        );
    }

    pub(in crate::app) fn bind_sidebar_context_menu_target_for_runtime(
        menu: &Entity<PopupMenu>,
        runtime_id: String,
        target: SidebarContextMenuTarget,
        entity: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let menu_id = menu.entity_id();
        let _ = entity.update(cx, |this, cx| {
            this.set_sidebar_context_menu_target_for_runtime_menu(menu_id, runtime_id, target, cx);
        });
        let dismiss_entity = entity.clone();
        window
            .subscribe(
                menu,
                cx,
                move |_: Entity<PopupMenu>, _: &DismissEvent, _, cx| {
                    let _ = dismiss_entity.update(cx, |this, cx| {
                        this.clear_sidebar_context_menu_target_for_menu(menu_id, cx);
                    });
                },
            )
            .detach();
        let release_entity = entity.clone();
        cx.observe_release(menu, move |_, cx| {
            let _ = release_entity.update(cx, |this, cx| {
                this.clear_sidebar_context_menu_target_for_menu(menu_id, cx);
            });
        })
        .detach();
    }

    pub(in crate::app) fn set_sidebar_project_appearance_popover_for_runtime(
        &mut self,
        runtime_id: Option<String>,
        project_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let next_runtime_id = project_id.as_ref().and(runtime_id);
        if self.sidebar_project_appearance_popover != project_id
            || self.sidebar_project_appearance_popover_runtime_id != next_runtime_id
        {
            self.sidebar_project_appearance_popover = project_id;
            self.sidebar_project_appearance_popover_runtime_id = next_runtime_id;
            cx.notify();
        }
    }

    /// The appearance a project row draws with.
    ///
    /// A stored choice always wins. With none, the temporary session project
    /// starts on its own mark — the green sparkle — because that row is not a
    /// directory the reader picked and should not look like one. Both the row
    /// and the appearance popover read through here, so the picker shows the
    /// same default the row is drawing.
    pub(in crate::app) fn sidebar_project_appearance(
        &self,
        project_id: &str,
    ) -> SidebarProjectAppearance {
        if let Some(appearance) = self.ui_state.sidebar.project_appearances.get(project_id) {
            return appearance.clone();
        }
        self.default_sidebar_project_appearance(project_id)
    }

    pub(in crate::app) fn sidebar_project_appearance_for_runtime(
        &self,
        runtime_id: &str,
        project_id: &str,
    ) -> SidebarProjectAppearance {
        if self.sidebar_runtime_uses_focal_live(runtime_id) {
            return self.sidebar_project_appearance(project_id);
        }
        let org_view = self.sidebar_organization_view_for_runtime(runtime_id);
        if let Some(appearance) = org_view.project_appearances.get(project_id) {
            return appearance.clone();
        }
        self.default_sidebar_project_appearance_for_runtime(runtime_id, project_id)
    }

    /// The appearance a project row falls back to while the reader has not
    /// chosen one.
    pub(in crate::app) fn default_sidebar_project_appearance(
        &self,
        project_id: &str,
    ) -> SidebarProjectAppearance {
        self.workspaces
            .iter()
            .find(|(project, _)| project.id.as_str() == project_id)
            .map(|(project, _)| sidebar_project_default_appearance(project))
            .unwrap_or_else(|| {
                let runtime_id = self.active_sidebar_runtime_id();
                self.mirrored_default_sidebar_project_appearance(&runtime_id, project_id)
            })
    }

    pub(in crate::app) fn mirrored_default_sidebar_project_appearance(
        &self,
        runtime_id: &str,
        project_id: &str,
    ) -> SidebarProjectAppearance {
        self.sidebar_mirrors
            .get(runtime_id)
            .and_then(|mirror| mirror.projects.iter().find(|p| p.id.as_str() == project_id))
            .map(|p| {
                let project = ProjectRecord {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    root_path: p.root_path.clone(),
                    created_at_ms: 0,
                    updated_at_ms: 0,
                };
                sidebar_project_default_appearance(&project)
            })
            .unwrap_or_default()
    }

    pub(in crate::app) fn default_sidebar_project_appearance_for_runtime(
        &self,
        runtime_id: &str,
        project_id: &str,
    ) -> SidebarProjectAppearance {
        if self.sidebar_runtime_uses_focal_live(runtime_id) {
            return self.default_sidebar_project_appearance(project_id);
        }
        self.mirrored_default_sidebar_project_appearance(runtime_id, project_id)
    }

    /// The name a project row shows: the reader's language for the temporary
    /// session project, and the project's own name for everything else.
    pub(in crate::app) fn sidebar_project_display_name(&self, project: &ProjectRecord) -> String {
        project_display_name(self.resolved_locale(), project)
    }

    pub(in crate::app) fn store_sidebar_project_appearance(
        &mut self,
        project_id: String,
        appearance: SidebarProjectAppearance,
        cx: &mut Context<Self>,
    ) {
        // Storing the default forgets the entry, so the row keeps following
        // whatever that project's own default is — which is not the same value
        // for every project: the temporary session project has its own mark.
        if appearance == self.default_sidebar_project_appearance(&project_id) {
            self.ui_state
                .sidebar
                .project_appearances
                .remove(&project_id);
        } else {
            self.ui_state
                .sidebar
                .project_appearances
                .insert(project_id, appearance);
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn store_sidebar_project_appearance_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: String,
        appearance: SidebarProjectAppearance,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.store_sidebar_project_appearance(project_id, appearance, cx);
            return;
        }
        let authority = self.sidebar_authority_for_runtime(runtime_id);
        let default_appearance =
            self.default_sidebar_project_appearance_for_runtime(runtime_id, &project_id);
        let base_view = self.sidebar_organization_view_for_runtime(runtime_id);
        if authority != self.ui_state.sidebar.active_authority()
            && !self
                .ui_state
                .sidebar
                .authority_arrangements
                .contains_key(&authority)
        {
            self.ui_state
                .sidebar
                .mutate_arrangement_for(&authority, |arrangement| {
                    arrangement.organization = base_view.organization.clone();
                    arrangement.collapsed_project_ids = base_view.collapsed_project_ids.clone();
                    arrangement.collapsed_workspace_ids = base_view.collapsed_workspace_ids.clone();
                    arrangement.pinned_session_ids = base_view.pinned_session_ids.clone();
                    arrangement.session_order = base_view.session_order.clone();
                    arrangement.session_order_anchored_at_ms =
                        base_view.session_order_anchored_at_ms;
                    arrangement.project_order = base_view.project_order.clone();
                    arrangement.workspace_order = base_view.workspace_order.clone();
                    arrangement.project_appearances = base_view.project_appearances.clone();
                    arrangement.worktree_titles = base_view.worktree_titles.clone();
                    arrangement.project_location_preferences =
                        base_view.project_location_preferences.clone();
                });
        }
        self.ui_state
            .sidebar
            .mutate_arrangement_for(&authority, |arrangement| {
                if appearance == default_appearance {
                    arrangement.project_appearances.remove(&project_id);
                } else {
                    arrangement
                        .project_appearances
                        .insert(project_id.clone(), appearance.clone());
                }
            });
        let updated_view = self.sidebar_organization_view_for_runtime(runtime_id);
        self.sidebar_mirrors
            .update_organization(runtime_id, updated_view.to_remote());
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_sidebar_project_logo_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: String,
        logo: SidebarProjectLogo,
        cx: &mut Context<Self>,
    ) {
        let mut appearance = self.sidebar_project_appearance_for_runtime(runtime_id, &project_id);
        if appearance.logo == logo && appearance.custom_logo_file.is_none() {
            return;
        }
        appearance.logo = logo;
        appearance.custom_logo_file = None;
        self.store_sidebar_project_appearance_for_runtime(runtime_id, project_id, appearance, cx);
    }

    pub(in crate::app) fn auto_select_sidebar_project_logo_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: String,
        cx: &mut Context<Self>,
    ) {
        let logo = if self.sidebar_runtime_uses_focal_live(runtime_id) {
            let Some(project) = self
                .workspaces
                .iter()
                .find(|(project, _)| project.id.as_str() == project_id)
                .map(|(project, _)| project)
            else {
                return;
            };
            if project.is_temporary() {
                SidebarProjectLogo::Sparkles
            } else {
                sidebar_project_logo_for_new_project(&project.id, &project.name)
            }
        } else {
            let Some(project) = self
                .sidebar_mirrors
                .get(runtime_id)
                .and_then(|m| m.projects.iter().find(|p| p.id.as_str() == project_id))
            else {
                return;
            };
            let project_record = ProjectRecord {
                id: project.id.clone(),
                name: project.name.clone(),
                root_path: project.root_path.clone(),
                created_at_ms: 0,
                updated_at_ms: 0,
            };
            if project_record.is_temporary() {
                SidebarProjectLogo::Sparkles
            } else {
                sidebar_project_logo_for_new_project(&project.id, &project.name)
            }
        };
        self.set_sidebar_project_logo_for_runtime(runtime_id, project_id, logo, cx);
    }

    pub(in crate::app) fn randomize_sidebar_project_logo_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: String,
        cx: &mut Context<Self>,
    ) {
        let appearance = self.sidebar_project_appearance_for_runtime(runtime_id, &project_id);
        let exclude = appearance
            .custom_logo_file
            .is_none()
            .then_some(appearance.logo);
        let logo = sidebar_project_logo_random_distinct(exclude);
        self.set_sidebar_project_logo_for_runtime(runtime_id, project_id, logo, cx);
    }

    pub(in crate::app) fn set_sidebar_project_logo_color_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: String,
        color: SidebarProjectLogoColor,
        cx: &mut Context<Self>,
    ) {
        let mut appearance = self.sidebar_project_appearance_for_runtime(runtime_id, &project_id);
        if appearance.color == color {
            return;
        }
        appearance.color = color;
        self.store_sidebar_project_appearance_for_runtime(runtime_id, project_id, appearance, cx);
    }

    pub(in crate::app) fn clear_sidebar_project_custom_logo_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: String,
        cx: &mut Context<Self>,
    ) {
        let mut appearance = self.sidebar_project_appearance_for_runtime(runtime_id, &project_id);
        if appearance.custom_logo_file.take().is_some() {
            self.store_sidebar_project_appearance_for_runtime(
                runtime_id, project_id, appearance, cx,
            );
        }
    }

    pub(in crate::app) fn choose_sidebar_project_custom_logo_for_runtime(
        &mut self,
        runtime_id: String,
        project_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_project_logo_upload_task.is_some() {
            return;
        }
        let Some(home) = self.config.as_ref().map(|config| config.home_dir.clone()) else {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Error,
                    locale::text(
                        "Project icon storage is unavailable",
                        "项目图标存储不可用",
                        "專案圖示儲存空間無法使用",
                    ),
                ),
                cx,
            );
            return;
        };
        let picker = gpui_tokio::Tokio::spawn(cx, async move {
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title(locale::text(
                    "Choose project icon",
                    "选择项目图标",
                    "選擇專案圖示",
                ))
                .add_filter(
                    "Images",
                    &[
                        "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "ico", "svg",
                    ],
                )
                .pick_file()
                .await
            else {
                return Ok(None);
            };
            import_sidebar_project_logo(file.path(), &home).map(Some)
        });
        self.sidebar_project_logo_upload_task =
            Some(cx.spawn_in(window, async move |entity, cx| {
                let outcome = picker.await;
                let _ = entity.update_in(cx, |this, window, cx| {
                    this.sidebar_project_logo_upload_task = None;
                    match outcome {
                        Ok(Ok(Some(file_name))) => {
                            let mut appearance = this
                                .sidebar_project_appearance_for_runtime(&runtime_id, &project_id);
                            appearance.custom_logo_file = Some(file_name);
                            this.store_sidebar_project_appearance_for_runtime(
                                &runtime_id,
                                project_id.clone(),
                                appearance,
                                cx,
                            );
                        }
                        Ok(Ok(None)) => {}
                        Ok(Err(error)) => {
                            hint_layer::push(
                                window,
                                hint_notification(
                                    NotificationType::Error,
                                    format!(
                                        "{}: {error}",
                                        locale::text(
                                            "Could not use project icon",
                                            "无法使用项目图标",
                                            "無法使用專案圖示",
                                        )
                                    ),
                                ),
                                cx,
                            );
                        }
                        Err(error) => {
                            hint_layer::push(
                                window,
                                hint_notification(
                                    NotificationType::Error,
                                    format!(
                                        "{}: {error}",
                                        locale::text(
                                            "Could not open project icon",
                                            "无法打开项目图标",
                                            "無法開啟專案圖示",
                                        )
                                    ),
                                ),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            }));
    }

    pub(in crate::app) fn dismiss_sidebar_for_navigation(&mut self) {
        self.sidebar_project_appearance_popover = None;
        let hover_preview_was_open = self.sidebar_hover_preview_open;
        let next = sidebar_display_after_navigation(
            self.ui_state.workbench.sidebar_visible,
            hover_preview_was_open,
        );
        let requested_open_changed = self.ui_state.workbench.sidebar_visible != next.requested_open;
        self.ui_state.workbench.sidebar_visible = next.requested_open;
        self.sidebar_overlay_open = next.drawer_open;
        if hover_preview_was_open {
            self.suppress_sidebar_hover_preview();
        } else {
            self.close_sidebar_hover_preview();
        }
        if requested_open_changed {
            self.queue_ui_state();
        }
    }

    pub(in crate::app) fn suppress_sidebar_hover_preview(&mut self) {
        self.sidebar_hover_preview_suppressed_until =
            Some(Instant::now() + SIDEBAR_HOVER_PREVIEW_SUPPRESS_DELAY);
        self.close_sidebar_hover_preview();
    }

    pub(in crate::app) fn open_sidebar_hover_preview(&mut self, cx: &mut Context<Self>) {
        self.sidebar_hover_preview_close_task = None;
        if !self.ui_state.sidebar.hover_peek_enabled || self.sidebar_active_visible() {
            self.sidebar_hover_preview_open = false;
            return;
        }
        if let Some(suppressed_until) = self.sidebar_hover_preview_suppressed_until {
            if Instant::now() < suppressed_until {
                return;
            }
            self.sidebar_hover_preview_suppressed_until = None;
        }
        if !self.sidebar_hover_preview_open {
            self.sidebar_hover_preview_open = true;
            cx.notify();
        }
    }

    pub(in crate::app) fn schedule_sidebar_hover_preview_close(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar_hover_preview_open
            || self.sidebar_picker_task.is_some()
            || self
                .sidebar_rename_target
                .as_ref()
                .is_some_and(|target| !matches!(target, SidebarRenameTarget::TitleSession(_)))
            || self.sidebar_menu_hover_latch
        {
            return;
        }
        self.sidebar_hover_preview_close_task = None;
        self.sidebar_hover_preview_close_task = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(SIDEBAR_HOVER_PREVIEW_CLOSE_DELAY)
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.sidebar_hover_preview_close_task = None;
                if this.sidebar_hover_preview_open && this.sidebar_hover_sources == 0 {
                    this.sidebar_hover_preview_open = false;
                    this.sidebar_hover_sources &= !(SidebarHoverSource::FloatingPanel as u8);
                    cx.notify();
                }
            });
        }));
    }

    pub(in crate::app) fn handle_sidebar_hover(
        &mut self,
        source: SidebarHoverSource,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let bit = source as u8;
        if hovered {
            self.sidebar_hover_sources |= bit;
            self.open_sidebar_hover_preview(cx);
        } else {
            self.sidebar_hover_sources &= !bit;
            if self.sidebar_hover_sources == 0 {
                self.schedule_sidebar_hover_preview_close(cx);
            }
        }
    }

    /// Arms the menu latch for a sidebar popup menu. While latched, the hover
    /// preview stays open even when the pointer moves onto the popup menu
    /// (which occludes the sidebar panel and fires `on_hover(false)`).
    pub(in crate::app) fn begin_sidebar_menu_hover(&mut self, cx: &mut Context<Self>) {
        self.sidebar_menu_hover_latch = true;
        self.retain_sidebar_hover_preview();
        cx.notify();
    }

    /// Releases the menu latch when the popup menu dismisses. Re-arms the
    /// auto-close only when the pointer has not returned to the sidebar.
    pub(in crate::app) fn end_sidebar_menu_hover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_menu_hover_latch = false;
        if !self.sidebar_hover_preview_open {
            return;
        }
        let viewport_width = self.last_visibility.layout.viewport_width;
        let rail_extra = if self.left_activity_rail_docked(self.last_visibility) {
            LEFT_ACTIVITY_RAIL_WIDTH + 8.0
        } else {
            0.0
        };
        let position = window.mouse_position();
        let over_trigger = (position.x <= px(TITLE_BAR_COLLAPSED_SIDEBAR_WIDTH)
            && position.y <= px(TITLE_BAR_HEIGHT))
            || (rail_extra > 0.0 && position.x <= px(LEFT_ACTIVITY_RAIL_WIDTH));
        let over_panel = position.y >= px(TITLE_BAR_HEIGHT)
            && position.x <= px(sidebar_floating_width(viewport_width) + rail_extra);
        if !over_trigger && !over_panel {
            self.schedule_sidebar_hover_preview_close(cx);
        }
    }

    /// Subscribes to the popup menu's dismiss event so the latch is released
    /// on every dismissal path (item click, Escape, click outside). The
    /// subscription is detached because it is bound to the menu entity itself,
    /// which drops when the menu closes.
    pub(in crate::app) fn hold_sidebar_hover_preview_for_menu(
        menu: &Entity<PopupMenu>,
        entity: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let latch_entity = entity.clone();
        let subscription = window.subscribe(
            menu,
            cx,
            move |_: Entity<PopupMenu>, _: &DismissEvent, window, cx| {
                let _ = latch_entity.update(cx, |this, cx| {
                    this.end_sidebar_menu_hover(window, cx);
                });
            },
        );
        subscription.detach();
    }

    pub(in crate::app) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        let docked = self.last_visibility.sidebar_docked;
        let was_closing =
            self.sidebar_overlay_open || (docked && self.ui_state.workbench.sidebar_visible);
        let next = toggled_sidebar_display(
            docked,
            self.ui_state.workbench.sidebar_visible,
            self.sidebar_overlay_open,
        );
        let visibility_changed = self.ui_state.workbench.sidebar_visible != next.requested_open;
        self.ui_state.workbench.sidebar_visible = next.requested_open;
        self.sidebar_overlay_open = next.drawer_open;
        if visibility_changed {
            self.queue_ui_state();
        }
        if was_closing {
            self.suppress_sidebar_hover_preview();
        } else {
            self.close_sidebar_hover_preview();
        }
        cx.notify();
    }

    pub(in crate::app) fn right_rail_visible_flag(&self) -> bool {
        if self.new_session_open {
            self.new_session_right_rail_open
        } else {
            self.ui_state.workbench.right_rail_visible
        }
    }

    pub(in crate::app) fn preview_visible_flag(&self) -> bool {
        if self.new_session_open {
            self.new_session_preview_open
        } else {
            self.ui_state.workbench.preview_visible
        }
    }

    pub(in crate::app) fn set_right_rail_visible_flag(&mut self, visible: bool) -> bool {
        if self.new_session_open {
            self.new_session_right_rail_open = visible;
            false
        } else {
            let changed = self.ui_state.workbench.right_rail_visible != visible;
            self.ui_state.workbench.right_rail_visible = visible;
            changed
        }
    }

    pub(in crate::app) fn set_preview_visible_flag(&mut self, visible: bool) -> bool {
        if self.new_session_open {
            self.new_session_preview_open = visible;
            false
        } else {
            let changed = self.ui_state.workbench.preview_visible != visible;
            self.ui_state.workbench.preview_visible = visible;
            changed
        }
    }

    /// Resets the New Session home's right-hand panels to collapsed so entering
    /// the home shows only the slim right activity bar by default without
    /// altering any existing session's persisted layout.
    pub(super) fn reset_new_session_right_panels(&mut self, cx: &mut Context<Self>) {
        self.new_session_right_rail_open = false;
        self.new_session_preview_open = false;
        self.right_rail_overlay_open = false;
        self.preview_overlay_open = false;
        self.child_agent_panel_active = false;
        self.computer_panel_active = false;
        self.drop_embedded_phone_panel(true);
        self.plugin_slots.deactivate_right_rail(cx);
        self.set_code_side_chat_supported(false, cx);
        if self.preview_fullscreen_active {
            self.code_workbench
                .update(cx, |workbench, cx| workbench.exit_fullscreen(cx));
        }
    }

    pub(in crate::app) fn new_session_target_workspace(&self) -> Option<WorkspaceRecord> {
        if let Some(workspace) = self.new_session_workspace.selected_workspace() {
            return Some(workspace.clone());
        }
        if let Some(origin_id) = self.new_session_workspace.origin_workspace_id.as_ref()
            && let Some((_, workspace)) = self
                .workspaces
                .iter()
                .find(|(_, workspace)| &workspace.id == origin_id)
        {
            return Some(workspace.clone());
        }
        if let Some(project_id) = self.new_session_workspace.project_id.as_ref()
            && let Some((_, workspace)) = self.current_checkout_for_project(project_id)
        {
            return Some(workspace);
        }
        None
    }

    pub(in crate::app) fn new_session_workspace_state_owner(
        &self,
        workspace_id: &vibex_core::WorkspaceId,
    ) -> Option<String> {
        let scope = self.ui_state.workbench.workspace_state_scope;
        if scope.is_session() {
            return None;
        }
        if scope.is_group()
            && let Some(group_id) = self.new_session_group_id.as_ref()
        {
            return Some(format!("group:{group_id}"));
        }
        Some(workspace_id.as_str().to_string())
    }

    /// Keeps `CodeWorkbench` and `CodeRightRail` aligned with the project
    /// selected on the New Session home, or detaches (after parking any
    /// outgoing scope) when the draft targets a temporary session.
    pub(super) fn sync_code_workbench_for_new_session(&mut self, cx: &mut Context<Self>) {
        if !self.new_session_open || self.bot_shell.bot_mode {
            return;
        }
        let Some(workspace) = self.new_session_target_workspace() else {
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.park_and_detach_workspace(cx);
            });
            if self.right_rail_mode == RightRailMode::Git {
                self.fall_back_right_rail_to_files(cx);
            }
            return;
        };
        let workspace_id = workspace.id.clone();
        if let Some(backend) = self.backend.clone() {
            let state_owner = self.new_session_workspace_state_owner(&workspace.id);
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.sync_workspace(
                    backend,
                    workspace.id,
                    std::path::PathBuf::from(workspace.root_path),
                    state_owner,
                    cx,
                );
            });
        }
        if self.right_rail_mode == RightRailMode::Git
            && self
                .workspace_contexts
                .get(workspace_id.as_str())
                .is_some_and(|context| !context.git_available)
        {
            self.fall_back_right_rail_to_files(cx);
        }
    }

    pub(in crate::app) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        if self.is_unified_right_panel_style() {
            self.toggle_unified_right_panel(cx);
            return;
        }
        if self.preview_panel_open() {
            self.collapse_code_preview(cx);
            return;
        }
        if self.ui_state.right_rail.split_policy.is_single_column() {
            self.close_right_rail(cx);
        }
        if self.last_visibility.preview_docked {
            if self.set_preview_visible_flag(true) {
                self.queue_ui_state();
            }
        } else {
            (self.preview_overlay_open, self.right_rail_overlay_open) =
                toggle_exclusive_overlay(self.preview_overlay_open, self.right_rail_overlay_open);
            if self.new_session_open {
                self.new_session_preview_open = self.preview_overlay_open;
            }
        }
        if self.ui_state.workbench.preview_window_mode.is_window()
            && let Some(window_handle) = self.window_handle
        {
            self.detach_preview_window(window_handle, cx);
        }
        cx.notify();
    }

    /// Opens the editor panel where the user configured it to open.
    pub(crate) fn reveal_code_preview(&mut self, cx: &mut Context<Self>) {
        self.show_code_preview_inline(cx);
        if self.ui_state.workbench.preview_window_mode.is_window()
            && let Some(window_handle) = self.window_handle
        {
            self.detach_preview_window(window_handle, cx);
        }
    }

    /// Makes the panel visible without moving it between hosts.
    ///
    /// The dock, detach, and hand-back paths use this: they have already
    /// decided where the panel lives, and re-reading the preference there would
    /// undo the move they are in the middle of.
    pub(in crate::app) fn show_code_preview_inline(&mut self, cx: &mut Context<Self>) {
        if !self.is_unified_right_panel_style()
            && self.ui_state.right_rail.split_policy.is_single_column()
        {
            self.close_right_rail(cx);
        }
        let visibility_changed = self.set_preview_visible_flag(true);
        if !self.last_visibility.preview_docked {
            self.preview_overlay_open = true;
            self.right_rail_overlay_open = false;
        }
        if visibility_changed {
            self.queue_ui_state();
        }
        cx.notify();
    }

    /// Collapses the editor panel without touching its tabs.
    ///
    /// The rail's logo button and the panel header's close button both land
    /// here, so hiding the panel means one thing wherever it is asked for: the
    /// tabs stay open and the panel comes back exactly as it was left.
    ///
    /// Collapsing the panel closes its window too; the workbench clears the
    /// handle first so the window teardown does not read as "dock it back".
    pub(crate) fn collapse_code_preview(&mut self, cx: &mut Context<Self>) {
        if !self.preview_panel_open() {
            return;
        }
        if self.last_visibility.preview_docked {
            if self.set_preview_visible_flag(false) {
                self.queue_ui_state();
            }
        } else {
            self.preview_overlay_open = false;
            if self.new_session_open {
                self.new_session_preview_open = false;
            }
        }
        self.code_workbench
            .update(cx, |workbench, cx| workbench.exit_fullscreen(cx));
        self.close_preview_window(cx);
        cx.notify();
    }

    pub(crate) fn reveal_file_in_right_rail(&mut self, cx: &mut Context<Self>) {
        self.open_right_rail_mode(RightRailMode::Files, cx);
    }

    /// Moves the rail off a Git column the current workspace cannot fill.
    ///
    /// A folder that is not a Git repository keeps its Files panel; only the
    /// Git activity disappears. The panel stays open on the surface that still
    /// has content, so a workspace switch does not also close the rail the
    /// reader was using.
    pub(crate) fn fall_back_right_rail_to_files(&mut self, cx: &mut Context<Self>) {
        if self.right_rail_mode == RightRailMode::Git {
            self.right_rail_mode = RightRailMode::Files;
        }
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.right_rail_mode = RightRailMode::Files;
            cx.notify();
        });
        self.code_right_rail.update(cx, |right_rail, cx| {
            right_rail.set_mode(RightRailMode::Files, cx)
        });
        if !self.new_session_open {
            self.ui_state.right_rail.selected_activity_id =
                Some(right_rail_activity_id(RightRailMode::Files).to_string());
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(crate) fn close_right_rail(&mut self, cx: &mut Context<Self>) {
        let visibility_changed = self.set_right_rail_visible_flag(false);
        self.right_rail_overlay_open = false;
        self.child_agent_panel_active = false;
        self.computer_panel_active = false;
        self.plugin_slots.begin_right_rail_close(false);
        self.drop_embedded_phone_panel(true);
        if visibility_changed {
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(in crate::app) fn open_child_agent_timeline(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if !self.child_agent_tabs.contains(&session_id) {
            self.child_agent_tabs.push(session_id.clone());
        }
        self.child_agent_active_tab = Some(session_id.clone());
        self.ensure_child_agent_timeline(session_id, false, cx);
        self.open_child_agent_panel(cx);
    }

    pub(in crate::app) fn open_child_agent_panel(&mut self, cx: &mut Context<Self>) {
        if self.child_agent_tabs.is_empty() {
            let child_session_id = self.timeline.rows().into_iter().rev().find_map(|row| {
                timeline_row_delegation(&row, &self.timeline.items)
                    .map(|delegation| delegation.child_session_id)
            });
            let Some(child_session_id) = child_session_id else {
                return;
            };
            self.child_agent_tabs.push(child_session_id.clone());
            self.child_agent_active_tab = Some(child_session_id.clone());
            self.ensure_child_agent_timeline(child_session_id, false, cx);
        }
        if self.is_unified_right_panel_style() {
            self.child_agent_panel_active = true;
            self.open_unified_right_rail_tool_tab("child-agents".to_string(), None, None, cx);
            return;
        }
        self.child_agent_panel_active = true;
        self.computer_panel_active = false;
        self.plugin_slots.deactivate_right_rail(cx);
        self.drop_embedded_phone_panel(true);
        if self.ui_state.right_rail.split_policy.is_single_column() {
            self.collapse_code_preview(cx);
        }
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
        cx.notify();
    }

    pub(in crate::app) fn toggle_child_agent_panel(&mut self, cx: &mut Context<Self>) {
        if self.right_rail_panel_open() && self.child_agent_panel_active {
            self.close_right_rail(cx);
        } else {
            self.open_child_agent_panel(cx);
        }
    }

    pub(in crate::app) fn select_child_agent_tab(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self.child_agent_tabs.contains(&session_id) {
            self.child_agent_active_tab = Some(session_id.clone());
            self.ensure_child_agent_timeline(session_id, false, cx);
            cx.notify();
        }
    }

    pub(in crate::app) fn close_child_agent_tab(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .child_agent_tabs
            .iter()
            .position(|candidate| candidate == session_id)
        else {
            return;
        };
        self.child_agent_tabs.remove(index);
        // The tab's retained text views and scroll state go with it: nothing
        // paints those surfaces again until the child is reopened, and a rail
        // that keeps every child it ever showed pays for timelines nobody
        // reads.
        self.child_agent_markdown_states.remove(session_id.as_str());
        self.child_agent_timeline_scrollers
            .remove(session_id.as_str());
        self.child_agent_timeline_scroller_revisions
            .remove(session_id.as_str());
        if self.child_agent_active_tab.as_ref() == Some(session_id) {
            self.child_agent_active_tab = self
                .child_agent_tabs
                .get(index)
                .cloned()
                .or_else(|| self.child_agent_tabs.last().cloned());
        }
        if self.child_agent_tabs.is_empty() {
            self.child_agent_panel_active = false;
            self.close_right_rail(cx);
            return;
        }
        cx.notify();
    }

    pub(in crate::app) fn open_right_rail_mode(
        &mut self,
        mode: RightRailMode,
        cx: &mut Context<Self>,
    ) {
        if mode == RightRailMode::Git && !self.selected_session_supports_git() {
            return;
        }
        if self.is_unified_right_panel_style() {
            let tool_id = match mode {
                RightRailMode::Files => "files",
                RightRailMode::Git => "git",
            };
            if mode == RightRailMode::Files {
                self.code_right_rail.update(cx, |right_rail, cx| {
                    right_rail.set_mode(RightRailMode::Files, cx)
                });
            }
            self.open_unified_right_rail_tool_tab(tool_id.to_string(), None, None, cx);
            return;
        }
        self.child_agent_panel_active = false;
        self.computer_panel_active = false;
        self.plugin_slots.deactivate_right_rail(cx);
        self.drop_embedded_phone_panel(true);
        let activity_id = right_rail_activity_id(mode).to_string();
        let mode_changed =
            self.ui_state.right_rail.selected_activity_id.as_ref() != Some(&activity_id);
        self.right_rail_mode = mode;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.right_rail_mode = mode;
            cx.notify();
        });
        self.code_right_rail
            .update(cx, |right_rail, cx| right_rail.set_mode(mode, cx));
        if !self.new_session_open {
            self.ui_state.right_rail.selected_activity_id = Some(activity_id);
        }
        if self.ui_state.right_rail.split_policy.is_single_column() {
            self.collapse_code_preview(cx);
        }
        let visibility_changed = self.set_right_rail_visible_flag(true);
        if !self.right_rail_docks_when_open(cx) {
            self.right_rail_overlay_open = true;
            self.preview_overlay_open = false;
        } else {
            self.right_rail_overlay_open = false;
        }
        if visibility_changed || (!self.new_session_open && mode_changed) {
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_right_rail_mode(
        &mut self,
        mode: RightRailMode,
        cx: &mut Context<Self>,
    ) {
        let current_mode = self.right_rail_mode;
        let panel_open = if self.last_visibility.right_rail_docked {
            self.right_rail_visible_flag()
        } else {
            self.right_rail_overlay_open
        };
        if panel_open
            && (self.new_session_open
                || (!self.child_agent_panel_active
                    && !self.computer_panel_active
                    && !self.phone_panel.active))
            && self.plugin_slots.active_right_rail.is_none()
            && current_mode == mode
        {
            self.close_right_rail(cx);
        } else {
            self.open_right_rail_mode(mode, cx);
        }
    }

    pub(in crate::app) fn toggle_right_rail(&mut self, cx: &mut Context<Self>) {
        if self.is_unified_right_panel_style() {
            self.toggle_unified_right_panel(cx);
            return;
        }
        let panel_open = if self.last_visibility.right_rail_docked {
            self.right_rail_visible_flag()
        } else {
            self.right_rail_overlay_open
        };
        if panel_open {
            self.close_right_rail(cx);
            return;
        }
        if !self.new_session_open && self.child_agent_panel_active {
            self.open_child_agent_panel(cx);
            return;
        }
        let mode = if self.right_rail_mode == RightRailMode::Git
            && !self.selected_session_supports_git()
        {
            RightRailMode::Files
        } else {
            self.right_rail_mode
        };
        self.open_right_rail_mode(mode, cx);
    }

    pub(in crate::app) fn right_rail_panel_open(&self) -> bool {
        let requested_open = if self.last_visibility.right_rail_docked {
            self.right_rail_visible_flag()
        } else {
            self.right_rail_overlay_open
        };
        if (!self.new_session_open
            && (self.child_agent_panel_active
                || self.computer_panel_active
                || self.phone_panel.active))
            || self.plugin_slots.active_right_rail.is_some()
        {
            return requested_open;
        }
        if self.right_rail_mode == RightRailMode::Git && !self.selected_session_supports_git() {
            return false;
        }
        requested_open
    }

    /// Whether the editor panel is on screen right now.
    ///
    /// A docked panel follows its visibility flag; a window too narrow to dock
    /// it shows the same choice as an overlay, exactly like the right rail.
    pub(in crate::app) fn preview_panel_open(&self) -> bool {
        if self.last_visibility.preview_docked {
            self.preview_visible_flag()
        } else {
            self.preview_overlay_open
        }
    }

    pub(in crate::app) fn active_right_rail_workspace_id(&self) -> Option<vibex_core::WorkspaceId> {
        if self.new_session_open {
            return self
                .new_session_target_workspace()
                .map(|workspace| workspace.id);
        }
        self.selected_session()
            .map(|session| session.workspace_id.clone())
    }

    pub(in crate::app) fn selected_session_supports_git(&self) -> bool {
        let Some(workspace_id) = self.active_right_rail_workspace_id() else {
            return false;
        };
        if let Some(context) = self.workspace_contexts.get(workspace_id.as_str()) {
            return context.git_available;
        }
        self.code_git_status_snapshot
            .borrow()
            .as_deref()
            .is_some_and(|status| status.workspace_id == workspace_id)
    }

    /// The right rail's active panel.
    ///
    /// Both panels are cached views of their own, so nothing here runs during
    /// the workbench's render pass — the panel that owns an element tree also
    /// owns its frame requests. See [`ChildAgentRailView`].
    pub(in crate::app) fn render_right_rail_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(plugin_panel) = self.plugin_slots.render_right_rail_panel(cx) {
            return plugin_panel;
        }
        if !self.new_session_open
            && self.phone_panel.active
            && let Some(surface) = self.phone_panel.embedded.clone()
        {
            return surface
                .cached(StyleRefinement::default().size_full())
                .into_any_element();
        }
        if !self.new_session_open
            && self.computer_panel_active
            && let Some(surface) = self.computer_panel_embedded.clone()
        {
            return surface
                .cached(StyleRefinement::default().size_full())
                .into_any_element();
        }
        if !self.new_session_open && self.child_agent_panel_active {
            // The rail owns its element tree: see [`ChildAgentRailView`]. It is
            // embedded here rather than built inline because everything the rail
            // mounts that animates would otherwise repaint the whole workbench.
            self.ensure_child_agent_rail_view(cx)
                .cached(StyleRefinement::default().size_full())
                .into_any_element()
        } else {
            self.code_right_rail
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element()
        }
    }

    /// The activity bar buttons (built-in + enabled right-rail plugins) in the
    /// reader's persisted order.
    pub(in crate::app) fn right_rail_activity_order(&self) -> Vec<RightRailBarItem> {
        let plugin_keys: Vec<crate::plugin_slots::PluginSlotKey> = self
            .plugin_slots
            .entries_for_slot(vibex_core::PluginSlotKind::RightRail)
            .into_iter()
            .map(|entry| entry.key)
            .collect();
        resolved_right_rail_bar_order(&self.ui_state.right_rail.activity_order, &plugin_keys)
    }

    /// Remembers which side of a button a dragged activity would land on.
    pub(in crate::app) fn track_right_rail_activity_drop(
        &mut self,
        item: RightRailBarItem,
        bounds: gpui::Bounds<gpui::Pixels>,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let position = if position.y < bounds.origin.y + bounds.size.height * 0.5 {
            RightRailActivityDropPosition::Before
        } else {
            RightRailActivityDropPosition::After
        };
        let next = RightRailActivityDropTarget { item, position };
        if self.right_rail_activity_drop_target.as_ref() != Some(&next) {
            self.right_rail_activity_drop_target = Some(next);
            cx.notify();
        }
    }

    /// Moves a dropped activity button (built-in or plugin) beside the one it
    /// landed on.
    pub(in crate::app) fn drop_right_rail_activity(
        &mut self,
        dragged: RightRailBarItem,
        target: RightRailBarItem,
        position: RightRailActivityDropPosition,
        cx: &mut Context<Self>,
    ) {
        self.right_rail_activity_drop_target = None;
        let current_order = self.right_rail_activity_order();
        let next = reordered_right_rail_bar_ids(
            &self.ui_state.right_rail.activity_order,
            &current_order,
            &dragged,
            &target,
            position,
        );
        if self.ui_state.right_rail.activity_order != next {
            self.ui_state.right_rail.activity_order = next;
            self.sync_unified_right_workbench_snapshot(cx);
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(in crate::app) fn render_right_rail_activity_bar(
        &mut self,
        bottom_pad: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let git_available = self.selected_session_supports_git();
        let active_mode = if git_available {
            self.right_rail_mode
        } else {
            RightRailMode::Files
        };
        let panel_open = self.right_rail_panel_open();
        let preview_open = self.preview_panel_open();
        let pending_commit_count = self.git_pending_commit_count;
        let show_git_badge =
            self.ui_state.workbench.show_git_change_count && pending_commit_count > 0;
        let child_agents_available = !self.new_session_open
            && (has_managed_child_agent_delegations(&self.timeline.items)
                || !self.child_agent_tabs.is_empty());
        let side_chat_session_id = (!self.new_session_open)
            .then(|| self.selected_session_side_chat_id())
            .flatten();
        let computer_available = !self.new_session_open && self.selected_session_has_computer();
        let phone_available =
            !self.new_session_open && self.selected_session_phone_device_id().is_some();
        let side_chat_active = preview_open
            && side_chat_session_id
                .as_deref()
                .is_some_and(|id| self.code_active_side_chat_session_ids.borrow().contains(id));
        // The insertion line only draws while a drag is in flight, so a
        // finished or cancelled drag cannot leave one behind.
        let drop_target = cx
            .has_active_drag()
            .then(|| self.right_rail_activity_drop_target.clone())
            .flatten();

        let plugin_entries: HashMap<
            crate::plugin_slots::PluginSlotKey,
            crate::plugin_slots::PluginSlotEntry,
        > = self
            .plugin_slots
            .entries_for_slot(vibex_core::PluginSlotKind::RightRail)
            .into_iter()
            .map(|entry| (entry.key.clone(), entry))
            .collect();
        let ordered_items = self.right_rail_activity_order();
        let mut activities = Vec::with_capacity(ordered_items.len());
        for item in ordered_items {
            if self
                .ui_state
                .right_rail
                .activity_hidden
                .contains(&item.id())
            {
                continue;
            }
            let (slot_id, button, drag_plugin_icon): (
                SharedString,
                AnyElement,
                Option<crate::plugin_slots::PluginSlotIcon>,
            ) = match &item {
                RightRailBarItem::Builtin(activity) => {
                    let activity = *activity;
                    let available = match activity {
                        RightRailActivity::Git => git_available,
                        RightRailActivity::ChildAgents => child_agents_available,
                        RightRailActivity::SideChat => side_chat_session_id.is_some(),
                        RightRailActivity::Computer => computer_available,
                        RightRailActivity::Phone => phone_available,
                        _ => true,
                    };
                    if !available {
                        continue;
                    }
                    let button = match activity {
                        RightRailActivity::Editor => {
                            right_rail_activity_button("activity-preview", activity.icon())
                                .tooltip(if preview_open {
                                    locale::text("Collapse editor", "收起编辑器", "收起編輯器")
                                } else {
                                    locale::text("Open editor", "打开编辑器", "開啟編輯器")
                                })
                                .selected(preview_open)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx)))
                                .into_any_element()
                        }
                        RightRailActivity::Files => crate::animated_icon::hover_icon_wrapper(
                            "right-rail-icon:files",
                            cx.entity_id(),
                            Button::new("activity-files")
                                .ghost()
                                .size(px(RIGHT_ACTIVITY_BUTTON_SIZE))
                                .p(px(0.0))
                                .child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::Folder,
                                        "right-rail-icon:files",
                                    )
                                    .size(px(16.0)),
                                )
                                .tooltip(locale::text("Files", "文件", "檔案"))
                                .selected(
                                    panel_open
                                        && !self.child_agent_panel_active
                                        && !self.computer_panel_active
                                        && !self.phone_panel.active
                                        && self.plugin_slots.active_right_rail.is_none()
                                        && active_mode == RightRailMode::Files,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_right_rail_mode(RightRailMode::Files, cx)
                                })),
                        ),
                        RightRailActivity::Git => {
                            let git = crate::animated_icon::hover_icon_wrapper(
                                "right-rail-icon:git",
                                cx.entity_id(),
                                Button::new("activity-git")
                                    .ghost()
                                    .size(px(RIGHT_ACTIVITY_BUTTON_SIZE))
                                    .p(px(0.0))
                                    .child(
                                        crate::animated_icon::AnimatedIcon::for_hover_key(
                                            crate::animated_icon::AnimatedIconKind::GitBranch,
                                            "right-rail-icon:git",
                                        )
                                        .size(px(16.0)),
                                    )
                                    .tooltip("Git")
                                    .selected(
                                        panel_open
                                            && !self.child_agent_panel_active
                                            && !self.computer_panel_active
                                            && !self.phone_panel.active
                                            && self.plugin_slots.active_right_rail.is_none()
                                            && active_mode == RightRailMode::Git,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_right_rail_mode(RightRailMode::Git, cx)
                                    })),
                            );
                            div()
                                .relative()
                                .child(git)
                                .when(show_git_badge, |this| {
                                    this.child(git_activity_badge(pending_commit_count, cx))
                                })
                                .into_any_element()
                        }
                        RightRailActivity::ChildAgents => crate::animated_icon::hover_icon_wrapper(
                            "right-rail-icon:child-agents",
                            cx.entity_id(),
                            Button::new("activity-child-agents")
                                .ghost()
                                .size(px(RIGHT_ACTIVITY_BUTTON_SIZE))
                                .p(px(0.0))
                                .child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::Bot,
                                        "right-rail-icon:child-agents",
                                    )
                                    .size(px(16.0)),
                                )
                                .tooltip(locale::text(
                                    "Child Agent timelines",
                                    "子 Agent 时间线",
                                    "子 Agent 時間線",
                                ))
                                .selected(panel_open && self.child_agent_panel_active)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.toggle_child_agent_panel(cx)),
                                ),
                        ),
                        RightRailActivity::SideChat => {
                            let menu_entity = cx.weak_entity();
                            let delete_side_chat_id = side_chat_session_id.clone();
                            div()
                                .id("activity-side-chat-wrap")
                                .on_hover(motion::hover_listener(
                                    cx.entity_id(),
                                    "right-rail-icon:side-chat",
                                ))
                                .child(
                                    Button::new("activity-side-chat")
                                        .ghost()
                                        .size(px(RIGHT_ACTIVITY_BUTTON_SIZE))
                                        .p(px(0.0))
                                        .child(
                                            crate::animated_icon::AnimatedIcon::for_hover_key(
                                                crate::animated_icon::AnimatedIconKind::MessageSquare,
                                                "right-rail-icon:side-chat",
                                            )
                                            .size(px(16.0)),
                                        )
                                        .tooltip(if side_chat_active {
                                            locale::text("Collapse side chat", "收起侧聊", "收起側聊")
                                        } else {
                                            locale::text("Side Chat", "侧聊", "側聊")
                                        })
                                        .selected(side_chat_active)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_side_chat_for_selected(window, cx)
                                        })),
                                )
                                .context_menu(move |menu, _, _| {
                                    let toggle_entity = menu_entity.clone();
                                    let delete_entity = menu_entity.clone();
                                    let delete_id = delete_side_chat_id.clone();
                                    let primary_label = if side_chat_active {
                                        locale::text("Collapse Side Chat", "收起侧聊", "收起側聊")
                                    } else {
                                        locale::text("Open Side Chat", "打开侧聊", "開啟側聊")
                                    };
                                    let mut menu = menu.min_w(px(180.0)).max_w(px(220.0)).item(
                                        PopupMenuItem::new(primary_label)
                                            .icon(
                                                Icon::default()
                                                    .path("icons/vibex/message-square.svg"),
                                            )
                                            .on_click(move |_, window, cx| {
                                                let _ = toggle_entity.update(cx, |this, cx| {
                                                    this.toggle_side_chat_for_selected(window, cx);
                                                });
                                            }),
                                    );
                                    if let Some(sid) = delete_id {
                                        menu = menu.separator().item(
                                            PopupMenuItem::new(locale::text(
                                                "Delete Side Chat",
                                                "删除侧聊",
                                                "刪除側聊",
                                            ))
                                            .icon(Icon::default().path("icons/vibex/trash-2.svg"))
                                            .on_click(move |_, window, cx| {
                                                let _ = delete_entity.update(cx, |this, cx| {
                                                    this.confirm_or_delete_side_chat(
                                                        &sid, window, cx,
                                                    );
                                                });
                                            }),
                                        );
                                    }
                                    menu
                                })
                                .into_any_element()
                        }
                        RightRailActivity::Computer => crate::animated_icon::hover_icon_wrapper(
                            "right-rail-icon:computer",
                            cx.entity_id(),
                            Button::new("activity-computer")
                                .ghost()
                                .size(px(RIGHT_ACTIVITY_BUTTON_SIZE))
                                .p(px(0.0))
                                .child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::Monitor,
                                        "right-rail-icon:computer",
                                    )
                                    .size(px(16.0)),
                                )
                                .tooltip(if panel_open && self.computer_panel_active {
                                    locale::text(
                                        "Collapse computer preview",
                                        "收起电脑控制预览",
                                        "收起電腦控制預覽",
                                    )
                                } else {
                                    locale::text("Computer preview", "电脑控制预览", "電腦控制預覽")
                                })
                                .selected(panel_open && self.computer_panel_active)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_computer_rail_panel(cx)
                                })),
                        ),
                        RightRailActivity::Phone => crate::animated_icon::hover_icon_wrapper(
                            "right-rail-icon:phone",
                            cx.entity_id(),
                            Button::new("activity-phone")
                                .ghost()
                                .size(px(RIGHT_ACTIVITY_BUTTON_SIZE))
                                .p(px(0.0))
                                .child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::Smartphone,
                                        "right-rail-icon:phone",
                                    )
                                    .size(px(16.0)),
                                )
                                .tooltip(if panel_open && self.phone_panel.active {
                                    locale::text(
                                        "Collapse phone preview",
                                        "收起手机控制预览",
                                        "收起手機控制預覽",
                                    )
                                } else {
                                    locale::text("Phone preview", "手机控制预览", "手機控制預覽")
                                })
                                .selected(panel_open && self.phone_panel.active)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.toggle_phone_rail_panel(cx)),
                                ),
                        ),
                    };
                    (
                        SharedString::from(format!("right-rail-activity-slot-{}", activity.id())),
                        button,
                        None,
                    )
                }
                RightRailBarItem::Plugin(key) => {
                    let Some(entry) = plugin_entries.get(key) else {
                        continue;
                    };
                    let selected = panel_open
                        && self.plugin_slots.active_right_rail.as_ref() == Some(&entry.key);
                    let click_key = entry.key.clone();
                    let custom_icon = self
                        .plugin_slots
                        .icon_for_slot(&entry.key, cx.theme().mode.is_dark());
                    let tooltip_text = format!("{} · {}", entry.view_title, entry.plugin_name);
                    let id = SharedString::from(format!("activity-{}", entry.key.persisted_id()));
                    let button = right_rail_plugin_activity_button(id, custom_icon.clone())
                        .tooltip(tooltip_text)
                        .selected(selected)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_right_rail_plugin(click_key.clone(), window, cx);
                        }))
                        .into_any_element();
                    (
                        SharedString::from(format!(
                            "right-rail-plugin-slot-{}",
                            entry.key.persisted_id()
                        )),
                        button,
                        custom_icon,
                    )
                }
            };

            let drop_position = drop_target
                .as_ref()
                .filter(|target| target.item == item)
                .map(|target| target.position);
            let drag_item = item.clone();
            let move_item = item.clone();
            let drop_item = item;
            activities.push(
                div()
                    .id(slot_id)
                    .relative()
                    .flex_none()
                    .child(button)
                    // Dragging any built-in or plugin button past its neighbours
                    // reorders the bar; the order is persisted across restarts.
                    .on_drag(
                        RightRailActivityDrag {
                            item: drag_item,
                            plugin_icon: drag_plugin_icon,
                        },
                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                    )
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<RightRailActivityDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            this.track_right_rail_activity_drop(
                                move_item.clone(),
                                event.bounds,
                                event.event.position,
                                cx,
                            );
                        },
                    ))
                    .on_drop(
                        cx.listener(move |this, drag: &RightRailActivityDrag, _, cx| {
                            let position = this
                                .right_rail_activity_drop_target
                                .as_ref()
                                .filter(|target| target.item == drop_item)
                                .map(|target| target.position)
                                .unwrap_or(RightRailActivityDropPosition::Before);
                            this.drop_right_rail_activity(
                                drag.item.clone(),
                                drop_item.clone(),
                                position,
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .when_some(drop_position, |this, position| {
                        this.child(right_rail_activity_drop_line(position, cx))
                    })
                    .into_any_element(),
            );
        }

        let floating_sheets = self.is_floating_sheets_style();
        let is_dark = cx.theme().is_dark();
        let frame_width = if floating_sheets {
            RIGHT_ACTIVITY_BAR_WIDTH + FLOATING_SHEET_GAP + FLOATING_SHEET_OUTER_MARGIN
        } else {
            RIGHT_ACTIVITY_BAR_WIDTH
        };
        let bar_bg = if floating_sheets {
            theme::sheet_surface(is_dark)
        } else {
            cx.theme().background
        };
        let sheet_border = floating_sheets
            .then(|| theme::sheet_border_color(&self.ui_state.appearance, false, is_dark));

        // The bar starts below the floating chrome rather than painting behind
        // it. Its column reaches the window's top edge, and a surface there
        // would be a second layer under the title bar's own right-hand cluster:
        // two translucent pages over one wallpaper read as a pale block, and
        // this is exactly the strip that showed it.
        v_flex()
            .id("right-rail-activity-bar-frame")
            .w(px(frame_width))
            .h_full()
            .flex_none()
            .pt(px(TITLE_BAR_HEIGHT))
            .when(floating_sheets, |this| {
                this.pl(px(FLOATING_SHEET_GAP))
                    .pr(px(FLOATING_SHEET_OUTER_MARGIN))
                    .pb(px(bottom_pad))
            })
            .child(
                v_flex()
                    .id("right-rail-activity-bar")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .gap(px(RIGHT_ACTIVITY_ITEM_GAP))
                    // Inset right panels float as borderless rounded cards in
                    // Tiled mode, while FloatingSheets frames the fixed rail
                    // itself as a rounded top-and-bottom Sheet card matching
                    // sibling Sheet height and corner radius.
                    .bg(bar_bg)
                    .when_some(sheet_border, |this, border| {
                        this.rounded(px(FLOATING_SHEET_RADIUS))
                            .overflow_hidden()
                            .border_1()
                            .border_color(border)
                            .when(!is_dark, |card| card.shadow_xs())
                    })
                    .pt(px(RIGHT_ACTIVITY_BAR_VERTICAL_PADDING))
                    .pb(px(RIGHT_ACTIVITY_BAR_VERTICAL_PADDING))
                    .children(activities)
                    .child(div().flex_1()),
            )
            .into_any_element()
    }

    pub(in crate::app) fn open_management(&mut self, cx: &mut Context<Self>) {
        let left_bot_stage = self.prepare_leave_bot_stage_for_page(cx);
        let sidebar_was_open = self.sidebar_overlay_open || self.sidebar_hover_preview_open;
        self.dismiss_sidebar_for_navigation();
        self.home_arena.update(cx, |arena, cx| arena.close(cx));
        self.new_session_open = false;
        self.new_session_error = None;
        self.clear_suggestions();
        if self.ui_state.workbench.active_tab == "management" {
            if left_bot_stage {
                self.management_view
                    .update(cx, |management, cx| management.trigger_page_enter(cx));
            }
            if sidebar_was_open || left_bot_stage {
                cx.notify();
            }
            return;
        }
        self.sync_current_navigation_entry();
        self.usage_session_filter = None;
        self.ui_state.workbench.active_tab = "management".to_string();
        self.sync_agent_streaming_surface_visibility();
        self.sync_bot_browser_surface_activity(cx);
        self.queue_ui_state();
        self.management_view.update(cx, |management, cx| {
            management.collapse_dismissed_route_group_recommendations(cx);
        });
        self.sync_config_target_views(cx);
        self.sync_management_agent_ordering(cx);
        self.sync_management_pairing_context(cx);
        // The cards carry the persisted per-Agent tool answers, and the local
        // authority may have been replaced since they were last pushed.
        self.sync_agent_tool_state(cx);
        self.management_view
            .update(cx, |management, cx| management.trigger_page_enter(cx));
        self.push_current_navigation_entry();
        cx.notify();
    }

    pub(in crate::app) fn open_usage(
        &mut self,
        session_filter: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        let left_bot_stage = self.prepare_leave_bot_stage_for_page(cx);
        let sidebar_was_open = self.sidebar_overlay_open || self.sidebar_hover_preview_open;
        self.dismiss_sidebar_for_navigation();
        self.home_arena.update(cx, |arena, cx| arena.close(cx));
        self.new_session_open = false;
        self.new_session_error = None;
        self.clear_suggestions();
        if self.ui_state.workbench.active_tab == "usage"
            && self.usage_session_filter == session_filter
        {
            if left_bot_stage {
                self.usage_view
                    .update(cx, |usage, cx| usage.trigger_page_enter(cx));
            }
            if sidebar_was_open || left_bot_stage {
                cx.notify();
            }
            return;
        }
        self.sync_current_navigation_entry();
        self.ui_state.workbench.active_tab = "usage".to_string();
        self.usage_session_filter = session_filter.clone();
        self.sync_agent_streaming_surface_visibility();
        self.sync_bot_browser_surface_activity(cx);
        self.queue_ui_state();
        self.sync_usage_view_backends(cx);
        self.usage_view.update(cx, |usage, cx| {
            usage.prepare_page_enter();
            usage.activate(session_filter, cx);
        });
        self.push_current_navigation_entry();
        cx.notify();
    }

    pub(in crate::app) fn is_repo_hub_eligible_workspace(
        &self,
        project: &vibex_core::ProjectRecord,
        ws: &vibex_core::WorkspaceRecord,
    ) -> bool {
        !project.is_temporary()
            && !self.is_bot_home_workspace_record(ws)
            && !self.is_bot_home_root_path(&project.root_path)
    }

    pub(in crate::app) fn resolve_session_forge_workspace_id(
        &self,
    ) -> Option<vibex_core::WorkspaceId> {
        self.selected_session()
            .filter(|session| !self.is_bot_session_record(session))
            .filter(|session| {
                self.workspaces
                    .iter()
                    .find(|(_, ws)| ws.id == session.workspace_id)
                    .is_none_or(|(project, ws)| self.is_repo_hub_eligible_workspace(project, ws))
            })
            .map(|session| session.workspace_id.clone())
            .or_else(|| self.resolve_active_forge_workspace_id())
    }

    pub(in crate::app) fn resolve_active_forge_workspace_id(
        &self,
    ) -> Option<vibex_core::WorkspaceId> {
        self.ui_state
            .workbench
            .repo_hub_workspace_id
            .as_deref()
            .and_then(|saved_id| {
                if self.workspaces.is_empty() {
                    return vibex_core::WorkspaceId::parse(saved_id).ok();
                }
                self.workspaces
                    .iter()
                    .find(|(project, ws)| {
                        ws.id.as_str() == saved_id
                            && self.is_repo_hub_eligible_workspace(project, ws)
                    })
                    .map(|(_, ws)| ws.id.clone())
            })
            .or_else(|| {
                self.selected_session()
                    .filter(|session| !self.is_bot_session_record(session))
                    .filter(|session| {
                        self.workspaces
                            .iter()
                            .find(|(_, ws)| ws.id == session.workspace_id)
                            .is_none_or(|(project, ws)| {
                                self.is_repo_hub_eligible_workspace(project, ws)
                            })
                    })
                    .map(|session| session.workspace_id.clone())
            })
            .or_else(|| {
                let selected_id = self.ui_state.workbench.selected_workspace_id.as_deref()?;
                self.workspaces
                    .iter()
                    .find(|(project, ws)| {
                        ws.id.as_str() == selected_id
                            && self.is_repo_hub_eligible_workspace(project, ws)
                    })
                    .map(|(_, ws)| ws.id.clone())
            })
            .or_else(|| {
                self.workspaces
                    .iter()
                    .find(|(project, ws)| self.is_repo_hub_eligible_workspace(project, ws))
                    .map(|(_, ws)| ws.id.clone())
            })
    }

    pub(in crate::app) fn open_project_directory_picker_for_forge_hub(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let locale_mode = self.ui_state.appearance.locale;
        let workbench = cx.weak_entity();
        let hub_backend = self.forge_hub_view.read(cx).backend();
        let targeting_remote = self
            .config_bound_runtime_id
            .as_deref()
            .is_some_and(|id| id != LOCAL_RUNTIME_ID)
            || self.remote_client.is_some();
        let source = if targeting_remote
            && hub_backend
                .capabilities()
                .workspace
                .supports(BackendOperation::WorkspaceBrowseDirectories)
        {
            DirectoryBrowseTarget::Authority((*hub_backend).clone())
        } else {
            DirectoryBrowseTarget::Local
        };
        let initial_dir = (!source.is_authority())
            .then(|| {
                self.resolve_active_forge_workspace_id()
                    .and_then(|ws_id| {
                        self.workspaces
                            .iter()
                            .find(|(_, ws)| ws.id == ws_id)
                            .map(|(_, ws)| PathBuf::from(&ws.root_path))
                    })
                    .filter(|p| p.is_dir())
            })
            .flatten();
        let on_pick: DirectoryPickHandler = Arc::new(move |root_path, window, cx| {
            workbench
                .update(cx, |workbench, cx| {
                    workbench.open_picked_workspace_for_forge_hub(root_path, window, cx);
                })
                .is_ok()
        });
        let favorites = self.ui_state.workbench.favorite_project_directories.clone();
        let favorites_workbench = cx.weak_entity();
        let on_favorites_change: DirectoryFavoritesHandler = Arc::new(move |favorites, cx| {
            let _ = favorites_workbench.update(cx, |workbench, cx| {
                workbench.set_favorite_project_directories(favorites, cx);
            });
        });
        let dialog_view: Entity<DirectoryPickerDialog> = cx.new(|cx| {
            DirectoryPickerDialog::new(
                locale_mode,
                initial_dir,
                favorites,
                source,
                on_pick,
                on_favorites_change,
                window,
                cx,
            )
        });
        let title = locale::text(
            "Open repository directory",
            "打开本地仓库目录",
            "開啟本機倉庫目錄",
        );
        let viewport = window.viewport_size();
        let dialog_width = (f32::from(viewport.width) - 48.0).clamp(420.0, 640.0);
        let dialog_height = (f32::from(viewport.height) - 48.0).clamp(1.0, 520.0);
        let dialog_entity = dialog_view.downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let is_dark = cx.theme().is_dark();
            let popover = theme::semantic_color("popover", is_dark);
            let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
            let footer = dialog_entity
                .update(cx, |picker, cx| picker.render_footer(cx).into_any_element())
                .unwrap_or_else(|_| div().into_any_element());
            let content_view = dialog_view.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(title)
                .w(px(dialog_width))
                .max_w(px(dialog_width))
                .h(px(dialog_height))
                .rounded(px(14.0))
                .bg(popover)
                .text_color(popover_foreground)
                .border_color(popover_foreground.opacity(0.10))
                .keyboard(false)
                .on_ok(|_, _, _| false)
                .overlay(true)
                .overlay_closable(true)
                .content(move |content, _, _| {
                    content
                        .min_h_0()
                        .overflow_hidden()
                        .pt(px(4.0))
                        .child(content_view.clone())
                })
                .footer(footer)
        });
        cx.notify();
    }

    pub(in crate::app) fn open_picked_workspace_for_forge_hub(
        &mut self,
        root_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.forge_hub_view.read(cx).backend();
        let is_primary_backend = self
            .config_bound_runtime_id
            .as_deref()
            .is_none_or(|id| id == LOCAL_RUNTIME_ID);
        let entity = cx.weak_entity();
        let opener = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .workspace()
                .open_workspace(
                    MutationRequest::new(OpenWorkspaceRequest {
                        root_path,
                        mode: Some(WorkspaceMode::CurrentCheckout),
                    })
                    .with_idempotency_key(format!("forge-hub-open-workspace:{}", RequestId::new())),
                )
                .await
        });
        self.sidebar_picker_task = Some(cx.spawn_in(window, async move |_, cx| {
            let outcome = opener.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.sidebar_picker_task = None;
                match outcome {
                    Ok(Ok(summary)) => {
                        let workspace_id = summary.workspace.id.clone();
                        if is_primary_backend {
                            let project_id = summary.project.id.clone();
                            let is_new_project = this
                                .workspaces
                                .iter()
                                .all(|(project, _)| project.id != project_id);
                            if is_new_project && !summary.project.is_temporary() {
                                this.store_sidebar_project_appearance(
                                    project_id.as_str().to_string(),
                                    SidebarProjectAppearance {
                                        logo: sidebar_project_logo_for_new_project(
                                            &project_id,
                                            &summary.project.name,
                                        ),
                                        color: sidebar_project_logo_color_for_new_project(
                                            &project_id,
                                        ),
                                        custom_logo_file: None,
                                    },
                                    cx,
                                );
                            }
                            this.workspaces
                                .retain(|(_, workspace)| workspace.id != summary.workspace.id);
                            this.workspaces.push((summary.project, summary.workspace));
                            this.reconcile_sidebar_state();
                            this.ui_state.workbench.repo_hub_workspace_id =
                                Some(workspace_id.as_str().to_string());
                            this.ui_state.workbench.repo_hub.all_projects_scope = false;
                            this.ui_state
                                .workbench
                                .repo_hub
                                .clear_workspace_selections();
                            this.queue_ui_state();
                            this.refresh_workspace_contexts(cx);
                        }
                        this.forge_hub_view.update(cx, |hub, cx| {
                            hub.set_all_projects_scope_false();
                            hub.activate(Some(workspace_id), None, false, cx);
                        });
                    }
                    Ok(Err(error)) => {
                        let msg = format!("{}: {}", error.code, error.message);
                        hint_layer::push(
                            window,
                            hint_notification(NotificationType::Error, msg).autohide(true),
                            cx,
                        );
                    }
                    Err(error) => {
                        let msg = error.to_string();
                        hint_layer::push(
                            window,
                            hint_notification(NotificationType::Error, msg).autohide(true),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn notify_forge_hub_workspaces_changed(&mut self, cx: &mut Context<Self>) {
        self.forge_hub_view.update(cx, |hub, cx| {
            hub.refresh_available_workspaces(false, cx);
        });
    }

    pub(in crate::app) fn open_forge_hub(
        &mut self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        focus_pr_number: Option<u64>,
        open_create_pr: bool,
        cx: &mut Context<Self>,
    ) {
        let left_bot_stage = self.prepare_leave_bot_stage_for_page(cx);
        let sidebar_was_open = self.sidebar_overlay_open || self.sidebar_hover_preview_open;
        self.dismiss_sidebar_for_navigation();
        self.home_arena.update(cx, |arena, cx| arena.close(cx));
        self.new_session_open = false;
        self.new_session_error = None;
        self.clear_suggestions();
        let explicit_workspace = workspace_id.is_some();
        let resolved_ws = workspace_id.or_else(|| {
            if self
                .config_bound_runtime_id
                .as_deref()
                .is_some_and(|id| id != LOCAL_RUNTIME_ID)
            {
                self.forge_hub_view.read(cx).current_workspace_id()
            } else {
                self.resolve_active_forge_workspace_id()
                    .or_else(|| self.forge_hub_view.read(cx).current_workspace_id())
            }
        });
        let can_persist_repo_hub = self.config_bound_runtime_id.as_deref().is_none()
            || self.config_bound_runtime_id.as_deref() == Some(LOCAL_RUNTIME_ID)
            || resolved_ws
                .as_ref()
                .is_some_and(|ws_id| self.workspaces.iter().any(|(_, ws)| ws.id == *ws_id));
        if self.ui_state.workbench.active_tab == "forge"
            && focus_pr_number.is_none()
            && !open_create_pr
            && resolved_ws.is_some()
        {
            self.sync_config_target_views(cx);
            self.forge_hub_view.update(cx, |hub, cx| {
                if explicit_workspace {
                    hub.set_all_projects_scope_false();
                }
                hub.activate(resolved_ws.clone(), None, false, cx);
                if left_bot_stage {
                    hub.trigger_page_enter(cx);
                }
            });
            if explicit_workspace && can_persist_repo_hub {
                if let Some(ws_id) = resolved_ws {
                    self.ui_state.workbench.repo_hub_workspace_id =
                        Some(ws_id.as_str().to_string());
                }
                self.ui_state.workbench.repo_hub = self.forge_hub_view.read(cx).persisted_state();
                self.queue_ui_state();
            }
            if sidebar_was_open || left_bot_stage {
                cx.notify();
            }
            return;
        }
        self.sync_current_navigation_entry();
        self.ui_state.workbench.active_tab = "forge".to_string();
        self.sync_agent_streaming_surface_visibility();
        self.sync_bot_browser_surface_activity(cx);
        self.sync_config_target_views(cx);
        self.forge_hub_view.update(cx, |hub, cx| {
            if explicit_workspace {
                hub.set_all_projects_scope_false();
            }
            hub.activate(resolved_ws.clone(), focus_pr_number, open_create_pr, cx);
            hub.trigger_page_enter(cx);
        });
        if (explicit_workspace || focus_pr_number.is_some()) && can_persist_repo_hub {
            if let Some(ws_id) = resolved_ws {
                self.ui_state.workbench.repo_hub_workspace_id = Some(ws_id.as_str().to_string());
            }
            self.ui_state.workbench.repo_hub = self.forge_hub_view.read(cx).persisted_state();
        }
        self.queue_ui_state();
        self.push_current_navigation_entry();
        cx.notify();
    }

    pub(in crate::app) fn sync_workflow_flowchart_workspace_context(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.selected_session().cloned() {
            self.workflow_flowchart_view.update(cx, |wf, cx| {
                wf.set_workspace_context(
                    session.workspace_root,
                    session.workspace_mode,
                    Some(session.project_id),
                    Some(session.workspace_id),
                    None,
                    cx,
                );
            });
        } else if let Some((_, ws)) = self.workspaces.first().cloned() {
            self.workflow_flowchart_view.update(cx, |wf, cx| {
                wf.set_workspace_context(
                    ws.root_path,
                    ws.mode,
                    Some(ws.project_id),
                    Some(ws.id),
                    None,
                    cx,
                );
            });
        }
    }

    pub(in crate::app) fn open_workflows(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.developer.workflows_beta {
            return;
        }
        let left_bot_stage = self.prepare_leave_bot_stage_for_page(cx);
        let sidebar_was_open = self.sidebar_overlay_open || self.sidebar_hover_preview_open;
        self.dismiss_sidebar_for_navigation();
        self.home_arena.update(cx, |arena, cx| arena.close(cx));
        self.new_session_open = false;
        self.new_session_error = None;
        self.clear_suggestions();
        self.sync_workflow_flowchart_workspace_context(cx);
        if self.ui_state.workbench.active_tab == "workflows" {
            self.sync_config_target_views(cx);
            self.workflow_flowchart_view
                .update(cx, |wf, cx| wf.activate(cx));
            if sidebar_was_open || left_bot_stage {
                cx.notify();
            }
            return;
        }
        self.sync_current_navigation_entry();
        self.ui_state.workbench.active_tab = "workflows".to_string();
        self.sync_agent_streaming_surface_visibility();
        self.sync_bot_browser_surface_activity(cx);
        self.queue_ui_state();
        self.sync_config_target_views(cx);
        self.workflow_flowchart_view
            .update(cx, |wf, cx| wf.activate(cx));
        self.push_current_navigation_entry();
        cx.notify();
    }

    pub(in crate::app) fn open_forge_token(
        &mut self,
        token: vibex_ui::ForgeComposerToken,
        cx: &mut Context<Self>,
    ) {
        let resolved_ws = self.resolve_session_forge_workspace_id();
        match token {
            vibex_ui::ForgeComposerToken::Pr(num) => {
                self.open_forge_hub(resolved_ws, Some(num), false, cx);
            }
            vibex_ui::ForgeComposerToken::Issue(num) => {
                self.open_forge_hub(resolved_ws.clone(), None, false, cx);
                self.forge_hub_view.update(cx, |hub, cx| {
                    hub.activate_issue(resolved_ws, num, cx);
                });
            }
            vibex_ui::ForgeComposerToken::CiRun(run_id) => {
                self.open_forge_hub(resolved_ws.clone(), None, false, cx);
                self.forge_hub_view.update(cx, |hub, cx| {
                    hub.activate_ci_run(resolved_ws, run_id, cx);
                });
            }
            vibex_ui::ForgeComposerToken::GenericNumber(num) => {
                let is_known_issue = {
                    let hub = self.forge_hub_view.read(cx);
                    !hub.cached_prs().iter().any(|pr| pr.number == num)
                        && hub.cached_issues().iter().any(|issue| issue.number == num)
                };
                if is_known_issue {
                    self.open_forge_hub(resolved_ws.clone(), None, false, cx);
                    self.forge_hub_view.update(cx, |hub, cx| {
                        hub.activate_issue(resolved_ws, num, cx);
                    });
                } else {
                    self.open_forge_hub(resolved_ws, Some(num), false, cx);
                }
            }
        }
    }

    pub(in crate::app) fn render_composer_forge_strip(
        &self,
        composer_input: &Entity<TextareaState>,
        composer_draft: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.ui_state.workbench.repo_hub_composer_references {
            return None;
        }
        let tokens = vibex_ui::parse_composer_forge_tokens(composer_draft);
        let trailing_word = composer_draft
            .split_whitespace()
            .last()
            .filter(|_| !composer_draft.ends_with(char::is_whitespace))
            .unwrap_or("");
        let trailing_lower = trailing_word.to_ascii_lowercase();
        let trigger_pr = trailing_lower.starts_with("@pr") || trailing_word.starts_with('#');
        let trigger_issue = trailing_lower.starts_with("@issue") || trailing_word.starts_with('#');
        let trigger_ci = trailing_lower.starts_with("@ci");

        if tokens.is_empty() && !trigger_pr && !trigger_issue && !trigger_ci {
            return None;
        }

        let hub = self.forge_hub_view.read(cx);
        let prs = hub.cached_prs();
        let issues = hub.cached_issues();
        let ci_runs = hub.cached_ci_runs();

        let mut suggestions: Vec<(String, String)> = Vec::new();
        if trigger_pr || trigger_issue || trigger_ci {
            let filter_digits: String = trailing_word
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect();
            if trigger_pr {
                for pr in prs
                    .iter()
                    .filter(|pr| {
                        filter_digits.is_empty()
                            || pr.number.to_string().starts_with(&filter_digits)
                    })
                    .take(3)
                {
                    let label = format!("@pr:{} {}", pr.number, pr.title);
                    let snippet = format!(
                        "@pr:{} ({} | {} -> {}) ",
                        pr.number, pr.title, pr.head_ref, pr.base_ref
                    );
                    suggestions.push((label, snippet));
                }
            }
            if trigger_issue && suggestions.len() < 4 {
                for issue in issues
                    .iter()
                    .filter(|i| {
                        filter_digits.is_empty() || i.number.to_string().starts_with(&filter_digits)
                    })
                    .take(4usize.saturating_sub(suggestions.len()))
                {
                    let label = format!("@issue:{} {}", issue.number, issue.title);
                    let snippet = format!("@issue:{} ({}) ", issue.number, issue.title);
                    suggestions.push((label, snippet));
                }
            }
            if trigger_ci && suggestions.len() < 4 {
                for run in ci_runs
                    .iter()
                    .filter(|r| {
                        filter_digits.is_empty() || r.run_id.to_string().starts_with(&filter_digits)
                    })
                    .take(4usize.saturating_sub(suggestions.len()))
                {
                    let label = format!("@ci:{} {}", run.run_id, run.workflow_name);
                    let snippet = format!(
                        "@ci:{} ({} | {:?}) ",
                        run.run_id, run.workflow_name, run.status
                    );
                    suggestions.push((label, snippet));
                }
            }
        }

        let mut unique_tokens = Vec::new();
        for tok in tokens {
            if !unique_tokens.contains(&tok) && unique_tokens.len() < 4 {
                unique_tokens.push(tok);
            }
        }

        if suggestions.is_empty() && unique_tokens.is_empty() {
            return None;
        }

        let token_chips: Vec<AnyElement> = unique_tokens
            .into_iter()
            .enumerate()
            .map(|(idx, tok)| {
                let (label, dot_color) = match tok {
                    vibex_ui::ForgeComposerToken::Pr(n) => {
                        let matched = prs.iter().find(|pr| pr.number == n);
                        let color = match matched.map(|p| p.check_rollup) {
                            Some(vibex_core::CheckRollupState::Failing) => cx.theme().danger,
                            Some(vibex_core::CheckRollupState::Passing) => cx.theme().success,
                            Some(vibex_core::CheckRollupState::Pending) => cx.theme().warning,
                            _ => cx.theme().primary,
                        };
                        let text = match matched {
                            Some(p) => format!("PR #{} · {}", p.number, p.title),
                            None => format!("PR #{n}"),
                        };
                        (text, color)
                    }
                    vibex_ui::ForgeComposerToken::Issue(n) => {
                        let matched = issues.iter().find(|i| i.number == n);
                        let text = match matched {
                            Some(i) => format!("Issue #{} · {}", i.number, i.title),
                            None => format!("Issue #{n}"),
                        };
                        (text, cx.theme().info)
                    }
                    vibex_ui::ForgeComposerToken::CiRun(id) => {
                        let matched = ci_runs.iter().find(|r| r.run_id == id);
                        let color = match matched.map(|r| r.status) {
                            Some(vibex_core::CheckRollupState::Failing) => cx.theme().danger,
                            Some(vibex_core::CheckRollupState::Passing) => cx.theme().success,
                            _ => cx.theme().warning,
                        };
                        let text = match matched {
                            Some(r) => format!("CI #{} · {}", r.run_id, r.workflow_name),
                            None => format!("CI #{id}"),
                        };
                        (text, color)
                    }
                    vibex_ui::ForgeComposerToken::GenericNumber(n) => {
                        if let Some(p) = prs.iter().find(|pr| pr.number == n) {
                            let color = match p.check_rollup {
                                vibex_core::CheckRollupState::Failing => cx.theme().danger,
                                vibex_core::CheckRollupState::Passing => cx.theme().success,
                                vibex_core::CheckRollupState::Pending => cx.theme().warning,
                                _ => cx.theme().primary,
                            };
                            (format!("#{} · {}", p.number, p.title), color)
                        } else if let Some(i) = issues.iter().find(|i| i.number == n) {
                            (format!("#{} · {}", i.number, i.title), cx.theme().info)
                        } else {
                            (format!("#{n}"), cx.theme().muted_foreground)
                        }
                    }
                };
                h_flex()
                    .id(ElementId::Name(format!("composer-forge-chip-{idx}").into()))
                    .px_2()
                    .py(px(2.0))
                    .gap_1()
                    .items_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.7))
                    .bg(cx.theme().secondary.opacity(0.4))
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().secondary.opacity(0.75)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_forge_token(tok.clone(), cx);
                    }))
                    .child(div().size(px(6.0)).rounded_full().bg(dot_color))
                    .child(
                        div()
                            .max_w(px(200.0))
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(label),
                    )
                    .into_any_element()
            })
            .collect();

        let trigger_len = trailing_word.len();
        let input_for_suggestions = composer_input.clone();
        let suggestion_chips: Vec<AnyElement> = suggestions
            .into_iter()
            .enumerate()
            .map(|(idx, (label, snippet))| {
                let input_entity = input_for_suggestions.clone();
                h_flex()
                    .id(ElementId::Name(format!("composer-forge-pick-{idx}").into()))
                    .px_2()
                    .py(px(2.0))
                    .gap_1()
                    .items_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(cx.theme().primary.opacity(0.45))
                    .bg(cx.theme().primary.opacity(0.1))
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().primary.opacity(0.2)))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let snippet = snippet.clone();
                        input_entity.update(cx, |input, cx| {
                            let current = input.value().to_string();
                            let prefix_len = current.len().saturating_sub(trigger_len);
                            let mut next = current[..prefix_len].to_string();
                            next.push_str(&snippet);
                            input.set_value(next, window, cx);
                        });
                    }))
                    .child(
                        div()
                            .max_w(px(220.0))
                            .truncate()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().primary)
                            .child(label),
                    )
                    .into_any_element()
            })
            .collect();

        Some(
            h_flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .children(suggestion_chips)
                .children(token_chips)
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_user_message_forge_chips(
        &self,
        row_id: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut outside_code = String::new();
        let mut in_fence = false;
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            if !in_fence {
                outside_code.push_str(line);
                outside_code.push(' ');
            }
        }
        let tokens = vibex_ui::parse_composer_forge_tokens(&outside_code);
        if tokens.is_empty() {
            return None;
        }
        let mut unique = Vec::new();
        for tok in tokens {
            if !unique.contains(&tok) && unique.len() < 4 {
                unique.push(tok);
            }
        }
        let hub = self.forge_hub_view.read(cx);
        let prs = hub.cached_prs();
        let issues = hub.cached_issues();
        let ci_runs = hub.cached_ci_runs();

        let chips: Vec<AnyElement> = unique
            .into_iter()
            .enumerate()
            .map(|(idx, tok)| {
                let (label, dot_color) = match tok {
                    vibex_ui::ForgeComposerToken::Pr(n) => {
                        let matched = prs.iter().find(|pr| pr.number == n);
                        let color = match matched.map(|p| p.check_rollup) {
                            Some(vibex_core::CheckRollupState::Failing) => cx.theme().danger,
                            Some(vibex_core::CheckRollupState::Passing) => cx.theme().success,
                            Some(vibex_core::CheckRollupState::Pending) => cx.theme().warning,
                            _ => cx.theme().primary,
                        };
                        (format!("PR #{n}"), color)
                    }
                    vibex_ui::ForgeComposerToken::Issue(n) => {
                        (format!("Issue #{n}"), cx.theme().info)
                    }
                    vibex_ui::ForgeComposerToken::CiRun(id) => {
                        let matched = ci_runs.iter().find(|r| r.run_id == id);
                        let color = match matched.map(|r| r.status) {
                            Some(vibex_core::CheckRollupState::Failing) => cx.theme().danger,
                            Some(vibex_core::CheckRollupState::Passing) => cx.theme().success,
                            _ => cx.theme().warning,
                        };
                        (format!("CI #{id}"), color)
                    }
                    vibex_ui::ForgeComposerToken::GenericNumber(n) => {
                        if let Some(p) = prs.iter().find(|pr| pr.number == n) {
                            let color = match p.check_rollup {
                                vibex_core::CheckRollupState::Failing => cx.theme().danger,
                                vibex_core::CheckRollupState::Passing => cx.theme().success,
                                vibex_core::CheckRollupState::Pending => cx.theme().warning,
                                _ => cx.theme().primary,
                            };
                            (format!("#{n} · PR"), color)
                        } else if issues.iter().any(|i| i.number == n) {
                            (format!("#{n} · Issue"), cx.theme().info)
                        } else {
                            (format!("#{n}"), cx.theme().muted_foreground)
                        }
                    }
                };
                h_flex()
                    .id(ElementId::Name(
                        format!("user-msg-forge-chip-{row_id}-{idx}").into(),
                    ))
                    .px_2()
                    .py(px(1.0))
                    .gap_1()
                    .items_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.65))
                    .bg(cx.theme().secondary.opacity(0.35))
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().secondary.opacity(0.75)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_forge_token(tok.clone(), cx);
                    }))
                    .child(div().size(px(6.0)).rounded_full().bg(dot_color))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(label),
                    )
                    .into_any_element()
            })
            .collect();

        Some(
            h_flex()
                .flex_wrap()
                .justify_end()
                .gap_1()
                .children(chips)
                .into_any_element(),
        )
    }

    pub(in crate::app) fn request_agent_subscription_quota(
        &mut self,
        agent_id_raw: &str,
        force_refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(agent_id) = AgentId::parse(agent_id_raw) else {
            return;
        };
        let key = agent_id.as_str().to_string();
        if self.agent_quota_loading.contains(&key) {
            return;
        }
        if !force_refresh
            && let Some(cached) = self.agent_subscription_quotas.get(&key)
            && cached.status != vibex_core::AgentQuotaStatus::Error
            && unix_timestamp_ms().saturating_sub(cached.fetched_at_ms) < 60_000
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let authority_generation = self.authority_generation;
        self.agent_quota_loading.insert(key.clone());
        cx.notify();

        let request_agent_id = agent_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .agent_subscription_quota(request_agent_id, force_refresh)
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.authority_generation != authority_generation {
                        return;
                    }
                    this.agent_quota_loading.remove(&key);
                    match outcome {
                        Ok(Ok(quota)) => {
                            this.agent_subscription_quotas.insert(key, quota);
                        }
                        Ok(Err(error)) => {
                            tracing::warn!(
                                target: "vibex_desktop",
                                agent_id = %agent_id.as_str(),
                                error_code = %error.code,
                                error_message = %error.message,
                                "failed to fetch agent subscription quota"
                            );
                            let note = locale::localize_error_message(&format!(
                                "{}: {}",
                                error.code, error.message
                            ));
                            let agent_label = vibex_core::builtin_agent_definitions()
                                .into_iter()
                                .find(|def| def.id == agent_id)
                                .map(|def| def.label)
                                .unwrap_or_else(|| agent_id.as_str().to_string());
                            this.agent_subscription_quotas.insert(
                                key,
                                vibex_core::AgentSubscriptionQuota {
                                    agent_id: agent_id.clone(),
                                    agent_label,
                                    status: vibex_core::AgentQuotaStatus::Error,
                                    source: "error".to_string(),
                                    account_label: None,
                                    plan_label: None,
                                    auth_mode: None,
                                    windows: Vec::new(),
                                    balances: Vec::new(),
                                    details: Vec::new(),
                                    note: Some(note),
                                    fetched_at_ms: unix_timestamp_ms(),
                                },
                            );
                        }
                        Err(error) => {
                            tracing::warn!(
                                target: "vibex_desktop",
                                agent_id = %agent_id.as_str(),
                                error = %error,
                                "agent subscription quota task failed"
                            );
                            let agent_label = vibex_core::builtin_agent_definitions()
                                .into_iter()
                                .find(|def| def.id == agent_id)
                                .map(|def| def.label)
                                .unwrap_or_else(|| agent_id.as_str().to_string());
                            this.agent_subscription_quotas.insert(
                                key,
                                vibex_core::AgentSubscriptionQuota {
                                    agent_id: agent_id.clone(),
                                    agent_label,
                                    status: vibex_core::AgentQuotaStatus::Error,
                                    source: "error".to_string(),
                                    account_label: None,
                                    plan_label: None,
                                    auth_mode: None,
                                    windows: Vec::new(),
                                    balances: Vec::new(),
                                    details: Vec::new(),
                                    note: Some(error.to_string()),
                                    fetched_at_ms: unix_timestamp_ms(),
                                },
                            );
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn refresh_agent_auth_contexts(&mut self, cx: &mut Context<Self>) {
        if self.agent_auth_contexts_loading {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let authority_generation = self.authority_generation;
        self.agent_auth_contexts_loading = true;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().list_agent_auth_contexts().await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.authority_generation != authority_generation {
                        return;
                    }
                    this.agent_auth_contexts_loading = false;
                    if let Ok(Ok(contexts)) = outcome {
                        let mut by_agent: BTreeMap<String, AgentAuthContext> = BTreeMap::new();
                        for context in contexts {
                            let key = context.agent_id.as_str().to_string();
                            let replace = match by_agent.get(&key) {
                                None => true,
                                Some(existing) => {
                                    let new_auth = context.status
                                        == vibex_core::AgentAuthContextStatus::Authenticated;
                                    let old_auth = existing.status
                                        == vibex_core::AgentAuthContextStatus::Authenticated;
                                    (new_auth && !old_auth)
                                        || (new_auth == old_auth
                                            && context.updated_at_ms > existing.updated_at_ms)
                                }
                            };
                            if replace {
                                by_agent.insert(key, context);
                            }
                        }
                        this.agent_auth_contexts = by_agent;
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn present_agent_quota_limit_notice(
        &mut self,
        notice: &vibex_core::AgentQuotaLimitNotice,
        cx: &mut Context<Self>,
    ) {
        let locale = locale::current_locale().shared();
        let title = vibex_ui::format_quota_limit_notice_title(notice, locale);
        let body = vibex_ui::format_quota_limit_notice_body(notice, locale);
        let tone = match notice.kind {
            vibex_core::AgentQuotaLimitNoticeKind::Warning90 => NotificationType::Warning,
            vibex_core::AgentQuotaLimitNoticeKind::Exhausted => NotificationType::Error,
            vibex_core::AgentQuotaLimitNoticeKind::Recovered => NotificationType::Success,
        };
        let message = format!("{title} — {body}");
        if cx.active_window().is_some() {
            let hint = hint_notification(tone, message.clone());
            if self.push_hint_to_mounted_window(hint, false, cx) {
                return;
            }
        }
        if self.ui_state.desktop_behavior.notifications_enabled {
            cx.show_system_notification(SystemNotification {
                tag: SharedString::from(format!(
                    "agent-quota:{}:{}",
                    notice.agent_id.as_str(),
                    notice.window_id
                )),
                title: SharedString::from(title),
                body: SharedString::from(body),
                actions: Vec::new(),
            });
        }
    }

    pub(in crate::app) fn render_new_session_readiness_indicator(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let agent_id = self.new_session_agent_id.as_ref()?;
        let agent = self.agent_snapshot(agent_id)?;
        let auth_context = self.agent_auth_contexts.get(agent_id.as_str());
        let quota = self.agent_subscription_quotas.get(agent_id.as_str());
        let summary = vibex_ui::project_agent_readiness_summary(&agent, auth_context, quota);
        let resolved_locale = locale::current_locale();
        let locale = resolved_locale.shared();
        let click_agent_id = agent_id.clone();
        let downloading = is_new_session_agent_downloading(&agent);
        let missing_managed_runtime = is_new_session_agent_missing_managed_runtime(&agent);

        let (trigger_button, aria_label) = if downloading {
            let button = Button::new("new-session-readiness-trigger")
                .xsmall()
                .ghost()
                .h(px(28.0))
                .px_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().size(px(6.0)).rounded_full().bg(cx.theme().success))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale.text("Installing", "正在安装", "正在安裝")),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_agent_auth_management(click_agent_id.clone(), cx);
                }));
            (
                button,
                locale.text(
                    "Managed runtime is installing",
                    "托管运行时正在安装",
                    "託管執行階段正在安裝",
                ),
            )
        } else if missing_managed_runtime {
            let action_label = new_session_agent_missing_runtime_action_label(&agent, locale);
            let button = Button::new("new-session-readiness-trigger")
                .xsmall()
                .outline()
                .h(px(28.0))
                .px_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().size(px(6.0)).rounded_full().bg(cx.theme().warning))
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().warning)
                                .child(action_label),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.install_new_session_managed_agent(click_agent_id.clone(), cx);
                }));
            (button, action_label)
        } else if summary.needs_sign_in {
            let button = Button::new("new-session-readiness-trigger")
                .xsmall()
                .outline()
                .h(px(28.0))
                .px_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().size(px(6.0)).rounded_full().bg(cx.theme().warning))
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().warning)
                                .child(locale.text("Sign in", "去登录", "前往登入")),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_agent_auth_management(click_agent_id.clone(), cx);
                }));
            (
                button,
                locale.text(
                    "Sign in to Agent account",
                    "登录 Agent 账号",
                    "登入 Agent 帳號",
                ),
            )
        } else if let Some(remaining) = summary.tightest_remaining_percent {
            let pct = remaining.round().clamp(0.0, 100.0) as u8;
            let (ring_color, text_color, emphasized) = match summary.quota_tone {
                vibex_ui::AgentQuotaTone::Critical => (cx.theme().danger, cx.theme().danger, true),
                vibex_ui::AgentQuotaTone::Warning => (cx.theme().warning, cx.theme().warning, true),
                vibex_ui::AgentQuotaTone::Healthy | vibex_ui::AgentQuotaTone::Unknown => (
                    cx.theme().muted_foreground,
                    cx.theme().muted_foreground,
                    false,
                ),
            };
            let button = Button::new("new-session-readiness-trigger")
                .xsmall()
                .ghost()
                .h(px(28.0))
                .px_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            ProgressCircle::new("new-session-readiness-ring")
                                .size(px(COMPOSER_FOOTER_RING_SIZE / PROGRESS_CIRCLE_DRAWN_SCALE))
                                .value(remaining.clamp(0.0, 100.0) as f32)
                                .color(ring_color),
                        )
                        .child(
                            div()
                                .text_xs()
                                .when(emphasized, |this| this.font_medium())
                                .text_color(text_color)
                                .child(format!("{pct}%")),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_agent_auth_management(click_agent_id.clone(), cx);
                }));
            (
                button,
                locale.text(
                    "Agent account and quota details",
                    "查看 Agent 账号与额度详情",
                    "檢視 Agent 帳號與額度詳情",
                ),
            )
        } else {
            let dot_color = if summary.is_ready {
                cx.theme().success.opacity(0.75)
            } else {
                cx.theme().muted_foreground.opacity(0.6)
            };
            let quiet_label = summary
                .plan_capsule
                .clone()
                .unwrap_or_else(|| summary.origin_badge.label(locale).to_string());
            let button = Button::new("new-session-readiness-trigger")
                .xsmall()
                .ghost()
                .h(px(28.0))
                .px_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().size(px(6.0)).rounded_full().bg(dot_color))
                        .child(
                            div()
                                .max_w(px(110.0))
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(quiet_label),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_agent_auth_management(click_agent_id.clone(), cx);
                }));
            (
                button,
                locale.text(
                    "Agent account and runtime details",
                    "查看 Agent 账号与来源详情",
                    "檢視 Agent 帳號與來源詳情",
                ),
            )
        };

        let trigger = button_with_aria_label(trigger_button, aria_label);
        let app_weak = cx.entity().downgrade();
        let app_weak_open = app_weak.clone();
        let open_agent_id = agent_id.as_str().to_string();
        let hover_agent_id = agent_id.clone();

        Some(
            HoverCard::new("new-session-readiness-hover-card")
                .anchor(Anchor::BottomRight)
                .open_delay(Duration::from_millis(160))
                .close_delay(Duration::from_millis(260))
                .p_0()
                .trigger(trigger)
                .on_open_change(move |open, _, cx| {
                    if *open {
                        let aid = open_agent_id.clone();
                        let _ = app_weak_open.update(cx, |this, cx| {
                            this.request_agent_subscription_quota(&aid, false, cx);
                        });
                    }
                })
                .content(move |_, _, cx| {
                    let hover_entity = cx.entity().downgrade();
                    let snapshot = app_weak.upgrade().and_then(|app| {
                        let state = app.read(cx);
                        let agent = state.agent_snapshot(&hover_agent_id)?;
                        let auth_context = state
                            .agent_auth_contexts
                            .get(hover_agent_id.as_str())
                            .cloned();
                        let quota = state
                            .agent_subscription_quotas
                            .get(hover_agent_id.as_str())
                            .cloned();
                        let quota_loading =
                            state.agent_quota_loading.contains(hover_agent_id.as_str());
                        Some((agent, auth_context, quota, quota_loading))
                    });

                    let Some((agent, auth_context, quota, quota_loading)) = snapshot else {
                        return div().into_any_element();
                    };

                    let resolved_locale = locale::current_locale();
                    let locale = resolved_locale.shared();
                    let summary = vibex_ui::project_agent_readiness_summary(
                        &agent,
                        auth_context.as_ref(),
                        quota.as_ref(),
                    );
                    let origin_label = summary.origin_badge.label(locale);
                    let remaining_label = summary.remaining_label(locale);
                    let reset_hint = summary.reset_hint(unix_timestamp_ms(), locale);
                    let has_detailed_windows =
                        quota.as_ref().is_some_and(|q| !q.windows.is_empty());

                    let refresh_app = app_weak.clone();
                    let refresh_hover = hover_entity.clone();
                    let refresh_agent_raw = hover_agent_id.as_str().to_string();

                    let manage_app = app_weak.clone();
                    let manage_agent_id = hover_agent_id.clone();

                    let theme = cx.theme();
                    let bar_color = match summary.quota_tone {
                        vibex_ui::AgentQuotaTone::Healthy => theme.success,
                        vibex_ui::AgentQuotaTone::Warning => theme.warning,
                        vibex_ui::AgentQuotaTone::Critical => theme.danger,
                        vibex_ui::AgentQuotaTone::Unknown => theme.muted_foreground,
                    };

                    let header = h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_semibold()
                                .text_size(px(12.5))
                                .child(agent.label.clone()),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme.secondary.opacity(0.75))
                                        .text_size(px(11.0))
                                        .text_color(theme.muted_foreground)
                                        .child(origin_label),
                                )
                                .child(
                                    Button::new("new-session-readiness-refresh")
                                        .xsmall()
                                        .ghost()
                                        .compact()
                                        .icon(crate::theme::refresh_icon())
                                        .disabled(quota_loading)
                                        .tooltip(locale.text(
                                            "Refresh account quota",
                                            "刷新订阅额度",
                                            "重新整理訂閱額度",
                                        ))
                                        .on_click(move |_, _, cx| {
                                            let aid = refresh_agent_raw.clone();
                                            let _ = refresh_app.update(cx, |this, cx| {
                                                this.request_agent_subscription_quota(
                                                    &aid, true, cx,
                                                );
                                            });
                                            let _ = refresh_hover.update(cx, |_, cx| cx.notify());
                                        }),
                                ),
                        );

                    let identity =
                        if summary.plan_capsule.is_some() || summary.account_label.is_some() {
                            Some(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(px(11.5))
                                    .when_some(summary.plan_capsule.clone(), |this, plan| {
                                        this.child(
                                            div()
                                                .flex_none()
                                                .font_medium()
                                                .text_color(theme.popover_foreground)
                                                .child(plan),
                                        )
                                    })
                                    .when(
                                        summary.plan_capsule.is_some()
                                            && summary.account_label.is_some(),
                                        |this| {
                                            this.child(
                                                div()
                                                    .flex_none()
                                                    .text_color(theme.muted_foreground.opacity(0.6))
                                                    .child("·"),
                                            )
                                        },
                                    )
                                    .when_some(summary.account_label.clone(), |this, account| {
                                        this.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(theme.muted_foreground)
                                                .child(account),
                                        )
                                    }),
                            )
                        } else {
                            None
                        };

                    let hover_downloading = is_new_session_agent_downloading(&agent);
                    let hover_missing_runtime =
                        is_new_session_agent_missing_managed_runtime(&agent);
                    let body = if hover_downloading {
                        Some(
                            div()
                                .w_full()
                                .p_2p5()
                                .rounded(px(8.0))
                                .bg(theme.muted.opacity(0.28))
                                .border_1()
                                .border_color(theme.border.opacity(0.55))
                                .text_size(px(11.5))
                                .text_color(theme.muted_foreground)
                                .child(locale.text(
                                    "Installing Vibex-managed runtime. You can start chatting as soon as it finishes.",
                                    "正在安装 Vibex 托管运行时，安装完成后即可开始对话。",
                                    "正在安裝 Vibex 託管執行階段，安裝完成後即可開始對話。",
                                ))
                                .into_any_element(),
                        )
                    } else if hover_missing_runtime {
                        Some(
                            div()
                                .w_full()
                                .p_2p5()
                                .rounded(px(8.0))
                                .bg(theme.warning.opacity(0.10))
                                .border_1()
                                .border_color(theme.warning.opacity(0.28))
                                .text_size(px(11.5))
                                .text_color(theme.warning)
                                .child(new_session_agent_missing_runtime_notice(&agent))
                                .into_any_element(),
                        )
                    } else if summary.needs_sign_in {
                        Some(
                            div()
                                .w_full()
                                .p_2p5()
                                .rounded(px(8.0))
                                .bg(theme.warning.opacity(0.10))
                                .border_1()
                                .border_color(theme.warning.opacity(0.28))
                                .text_size(px(11.5))
                                .text_color(theme.warning)
                                .child(locale.text(
                                    "Sign in to this Agent before starting a session.",
                                    "当前未检测到有效登录态，请先完成账号认证。",
                                    "目前未偵測到有效登入狀態，請先完成帳號認證。",
                                ))
                                .into_any_element(),
                        )
                    } else if let Some(quota_data) =
                        quota.as_ref().filter(|q| !q.windows.is_empty())
                    {
                        let mut box_col = v_flex()
                            .w_full()
                            .gap_2()
                            .p_2p5()
                            .rounded(px(8.0))
                            .bg(theme.muted.opacity(0.28))
                            .border_1()
                            .border_color(theme.border.opacity(0.55));
                        for window in &quota_data.windows {
                            box_col =
                                box_col.child(crate::usage_hover::render_compact_quota_bar_row(
                                    window,
                                    resolved_locale,
                                    cx,
                                ));
                        }
                        Some(box_col.into_any_element())
                    } else if let Some(remaining) = summary.tightest_remaining_percent {
                        let fill_ratio = (remaining / 100.0).clamp(0.0, 1.0) as f32;
                        Some(
                            v_flex()
                                .w_full()
                                .gap_1p5()
                                .p_2p5()
                                .rounded(px(8.0))
                                .bg(theme.muted.opacity(0.28))
                                .border_1()
                                .border_color(theme.border.opacity(0.55))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .text_size(px(11.5))
                                        .child(div().text_color(theme.muted_foreground).child(
                                            locale.text(
                                                "Remaining quota",
                                                "当前周期余量",
                                                "目前週期餘量",
                                            ),
                                        ))
                                        .when_some(remaining_label.clone(), |this, label| {
                                            this.child(
                                                div()
                                                    .font_semibold()
                                                    .text_color(bar_color)
                                                    .child(label),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(5.0))
                                        .rounded_full()
                                        .bg(theme.border.opacity(0.5))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(relative(fill_ratio))
                                                .rounded_full()
                                                .bg(bar_color),
                                        ),
                                )
                                .into_any_element(),
                        )
                    } else if quota_loading {
                        Some(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.muted_foreground)
                                .child(locale.text(
                                    "Checking account quota",
                                    "正在读取账户额度",
                                    "正在讀取帳戶額度",
                                ))
                                .into_any_element(),
                        )
                    } else {
                        None
                    };

                    let footer_note = if hover_downloading {
                        locale
                            .text("Installing", "正在安装", "正在安裝")
                            .to_string()
                    } else if hover_missing_runtime {
                        if vibex_core::builtin_agent_launch_class(&agent.id)
                            == vibex_core::AgentLaunchClass::AdapterBridgedCli
                        {
                            locale
                                .text("Adapter required", "需要适配器", "需要適配器")
                                .to_string()
                        } else {
                            locale
                                .text(
                                    "Managed runtime required",
                                    "需要托管运行时",
                                    "需要託管執行階段",
                                )
                                .to_string()
                        }
                    } else if summary.needs_sign_in {
                        locale
                            .text("Authentication required", "需要认证", "需要認證")
                            .to_string()
                    } else if !has_detailed_windows && let Some(hint) = reset_hint {
                        hint
                    } else if summary.is_ready {
                        locale
                            .text("Ready to start", "已就绪", "已就緒")
                            .to_string()
                    } else {
                        origin_label.to_string()
                    };

                    let manage_button = {
                        let base = Button::new("new-session-readiness-manage").xsmall();
                        if hover_missing_runtime {
                            let label =
                                new_session_agent_missing_runtime_action_label(&agent, locale);
                            base.outline().label(label).on_click(move |_, _, cx| {
                                let agent_id = manage_agent_id.clone();
                                let _ = manage_app.update(cx, |this, cx| {
                                    this.install_new_session_managed_agent(agent_id, cx);
                                });
                            })
                        } else {
                            let styled = if summary.needs_sign_in {
                                base.outline()
                                    .label(locale.text("Sign in", "去登录", "前往登入"))
                            } else {
                                base.ghost().compact().label(locale.text(
                                    "Account & runtime",
                                    "账号与来源",
                                    "帳號與來源",
                                ))
                            };
                            styled.on_click(move |_, _, cx| {
                                let agent_id = manage_agent_id.clone();
                                let _ = manage_app.update(cx, |this, cx| {
                                    this.open_agent_auth_management(agent_id, cx);
                                });
                            })
                        }
                    };

                    v_flex()
                        .id("new-session-readiness-hover-surface")
                        .w(px(300.0))
                        .max_w(px(320.0))
                        .gap_2p5()
                        .p_3()
                        .text_xs()
                        .text_color(theme.popover_foreground)
                        .child(header)
                        .when_some(identity, |this, row| this.child(row))
                        .when_some(body, |this, section| this.child(section))
                        .when_some(summary.upgrade_command.clone(), |this, cmd| {
                            this.child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(theme.muted_foreground)
                                    .child(cmd),
                            )
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .pt_2()
                                .border_t_1()
                                .border_color(theme.border.opacity(0.45))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(theme.muted_foreground)
                                        .child(footer_note),
                                )
                                .child(manage_button),
                        )
                        .into_any_element()
                })
                .into_any_element(),
        )
    }

    pub(in crate::app) fn open_management_and_discover_agents(&mut self, cx: &mut Context<Self>) {
        self.open_management(cx);
        self.management_view.update(cx, |management, cx| {
            management.request_local_agent_discovery(cx);
        });
    }

    /// Installs the Vibex-managed ACP adapter or runtime directly from the
    /// new-session page while preserving the Agent's `AgentProgramPreference`
    /// (so local `claude`/`codex` CLIs bridge cleanly once the adapter lands).
    pub(in crate::app) fn install_new_session_managed_agent(
        &mut self,
        agent_id: AgentId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            self.new_session_error = Some("Local backend is not ready".into());
            cx.notify();
            return;
        };
        let install_key = agent_id.as_str().to_string();
        if !self
            .onboarding
            .installing_agent_ids
            .insert(install_key.clone())
        {
            return;
        }
        if let Some(agent) = self
            .agent_snapshots
            .iter_mut()
            .find(|agent| agent.id == agent_id)
        {
            agent.managed_install.status = AgentManagedInstallStatus::Installing;
        }
        self.new_session_error = None;
        self.watch_new_session_agent_downloads(cx);
        cx.notify();

        let authority_generation = self.authority_generation;
        let parsed_agent_id = agent_id.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .install_managed_agent(MutationRequest::new(parsed_agent_id.clone()))
                .await
                .map_err(remote_error_into_vibex)?;
            backend
                .management()
                .refresh_agent_snapshot(vibex_core::AgentRefreshSnapshotRequest {
                    agent_id: parsed_agent_id,
                    cwd_scope: None,
                })
                .await
                .map_err(remote_error_into_vibex)?;
            Ok::<(), vibex_core::VibexError>(())
        });
        let entity = cx.weak_entity();
        let task = cx.spawn(async move |_, cx: &mut gpui::AsyncApp| {
            let outcome = job.await;
            let _ = entity.update(cx, |this, cx| {
                this.onboarding.installing_agent_ids.remove(&install_key);
                this.onboarding.agent_install_tasks.remove(&install_key);
                if this.authority_generation != authority_generation {
                    return;
                }
                match outcome {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        this.new_session_error = Some(error.to_string());
                    }
                    Err(error) => {
                        this.new_session_error = Some(error.to_string());
                    }
                }
                this.load_agent_configured_catalog(cx);
                cx.notify();
            });
        });
        self.onboarding
            .agent_install_tasks
            .insert(agent_id.as_str().to_string(), task);
    }

    pub(in crate::app) fn sync_management_pairing_context(&mut self, cx: &mut Context<Self>) {
        self.sync_management_pairing_context_inner(true, cx);
    }

    pub(in crate::app) fn sync_management_pairing_context_inner(
        &mut self,
        refresh_if_changed: bool,
        cx: &mut Context<Self>,
    ) {
        // A focal session's workspace ID belongs to the workbench's active
        // authority; when Config Center is targeting a different instance, use
        // that target instance's global scope instead of sending a foreign
        // workspace ID across authorities.
        let context = if self.management_matches_active_authority() {
            self.selected_session()
                .map(|session| {
                    (
                        Some(session.workspace_root.clone()),
                        Some(session.workspace_id.clone()),
                        Some(session.id.as_str().to_string()),
                        session.workspace_mode,
                    )
                })
                .or_else(|| {
                    let selected_workspace_id =
                        self.ui_state.workbench.selected_workspace_id.as_deref()?;
                    self.workspaces
                        .iter()
                        .find(|(_, workspace)| workspace.id.as_str() == selected_workspace_id)
                        .map(|(_, workspace)| {
                            (
                                Some(workspace.root_path.clone()),
                                Some(workspace.id.clone()),
                                None,
                                workspace.mode,
                            )
                        })
                })
        } else {
            None
        };
        let (workspace, workspace_id, session_id, workspace_mode) =
            context.unwrap_or((None, None, None, WorkspaceMode::CurrentCheckout));
        let mode = match workspace_mode {
            WorkspaceMode::CurrentCheckout => "current_checkout",
            WorkspaceMode::VibexWorktree => "vibex_worktree",
        };
        self.management_view.update(cx, |management, cx| {
            if refresh_if_changed {
                management.set_pairing_context(workspace, workspace_id, session_id, mode, cx);
            } else {
                management.set_pairing_context_without_refresh(
                    workspace,
                    workspace_id,
                    session_id,
                    mode,
                    cx,
                );
            }
        });
    }

    pub(in crate::app) fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        self.toggle_sidebar(cx);
    }

    pub(in crate::app) fn on_toggle_preview(
        &mut self,
        _: &TogglePreview,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        self.toggle_preview(cx);
    }

    pub(in crate::app) fn on_toggle_right_rail(
        &mut self,
        _: &ToggleRightRail,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        self.toggle_right_rail(cx);
    }

    pub(in crate::app) fn on_toggle_bot_live_copilot(
        &mut self,
        _: &ToggleBotLiveCoPilot,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        self.toggle_bot_live_copilot_shortcut(cx);
    }

    pub(in crate::app) fn on_toggle_bot_live_mute(
        &mut self,
        _: &ToggleBotLiveMute,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        self.toggle_bot_live_mute_shortcut(cx);
    }

    pub(in crate::app) fn on_toggle_composer_mode(
        &mut self,
        _: &ToggleComposerMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open || !self.conversation_context_active() {
            return;
        }
        if self.composer_terminal_mode {
            self.composer_terminal_mode = false;
            self.sync_composer_terminal_surface_activity(cx);
            if let Some(input) = self.composer_input_entity() {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            cx.notify();
            return;
        }
        // The shortcut is the button's twin: in panel mode it puts the panel
        // away again instead of swapping the Composer for a terminal.
        if self.composer_terminal_opens_in_panel() && self.composer_terminal_panel_open {
            self.set_composer_terminal_panel_open(false, cx);
            if let Some(input) = self.composer_input_entity() {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            return;
        }
        if self.terminal_transport(cx).is_none() {
            return;
        }
        self.switch_to_composer_terminal(window.window_handle(), window, cx);
    }

    pub(in crate::app) fn on_open_conversation_find(
        &mut self,
        _: &OpenConversationFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        self.open_conversation_find(window, cx);
    }

    pub(in crate::app) fn on_open_command_palette(
        &mut self,
        _: &OpenCommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        self.toggle_command_palette(window, cx);
    }

    pub(in crate::app) fn on_new_session(
        &mut self,
        _: &NewSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open || self.agent_action_pending || self.sidebar_picker_task.is_some() {
            return;
        }
        self.open_new_project_session(window, cx);
    }

    pub(in crate::app) fn on_pair_mobile_device(
        &mut self,
        _: &PairMobileDevice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        self.open_pairing(window, cx);
    }

    pub(in crate::app) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        // The settings dialog is modal; a palette still up would paint over it.
        self.close_command_palette(window, cx);
        self.toggle_settings(window, cx);
    }

    pub(in crate::app) fn on_open_runtime_manager(
        &mut self,
        _: &OpenRuntimeManager,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open {
            return;
        }
        self.toggle_runtime_manager(cx);
    }

    pub(in crate::app) fn on_close_session_pane(
        &mut self,
        _: &CloseSessionPane,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Refused, and left to whoever else binds the chord, unless the split
        // is on screen; see `ad_hoc_split_on_screen`.
        if !self.close_focused_ad_hoc_pane(cx) {
            cx.propagate();
        }
    }

    pub(in crate::app) fn on_split_session_right(
        &mut self,
        _: &SplitSessionRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open
            || !self.split_active_session_pane(vibex_desktop_model::SplitDirection::Horizontal, cx)
        {
            cx.propagate();
        }
    }

    pub(in crate::app) fn on_split_session_down(
        &mut self,
        _: &SplitSessionDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open
            || !self.split_active_session_pane(vibex_desktop_model::SplitDirection::Vertical, cx)
        {
            cx.propagate();
        }
    }

    pub(in crate::app) fn on_focus_next_session_pane(
        &mut self,
        _: &FocusNextSessionPane,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open || !self.focus_adjacent_session_pane(1, cx) {
            cx.propagate();
        }
    }

    pub(in crate::app) fn on_focus_prev_session_pane(
        &mut self,
        _: &FocusPrevSessionPane,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.open || !self.focus_adjacent_session_pane(-1, cx) {
            cx.propagate();
        }
    }

    pub(in crate::app) fn on_navigate_back(
        &mut self,
        _: &NavigateBack,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.navigate_back(window, cx) {
            cx.propagate();
        }
    }

    pub(in crate::app) fn on_navigate_forward(
        &mut self,
        _: &NavigateForward,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.navigate_forward(window, cx) {
            cx.propagate();
        }
    }

    pub(in crate::app) fn on_retry_runtime(
        &mut self,
        _: &RetryRuntime,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.runtime_status, RuntimeStatus::Starting) {
            self.begin_runtime_start(cx);
            cx.notify();
        }
    }

    pub(in crate::app) fn on_save_active_file(
        &mut self,
        _: &SaveActiveFile,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench
            .update(cx, |workbench, cx| workbench.save_active_editor(cx));
    }

    pub(in crate::app) fn on_goto_line_in_editor(
        &mut self,
        _: &GoToLineInEditor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench
            .update(cx, |workbench, cx| workbench.begin_goto_line(window, cx));
    }

    pub(in crate::app) fn on_open_quick_open(
        &mut self,
        _: &OpenQuickOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench
            .update(cx, |workbench, cx| workbench.open_quick_open(window, cx));
    }

    pub(in crate::app) fn on_focus_workspace_search(
        &mut self,
        _: &FocusWorkspaceSearch,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_right_rail_mode(RightRailMode::Files, cx);
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.request_focus_workspace_search(cx);
        });
    }

    pub(in crate::app) fn on_open_document_outline(
        &mut self,
        _: &OpenDocumentOutline,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.open_document_outline(window, cx);
        });
    }

    pub(in crate::app) fn on_toggle_line_comment(
        &mut self,
        _: &ToggleLineComment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.toggle_line_comment_active(window, cx);
        });
    }

    pub(in crate::app) fn on_format_active_file(
        &mut self,
        _: &FormatActiveFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.format_active_file(window, cx);
        });
    }

    pub(in crate::app) fn on_zoom_editor_in(
        &mut self,
        _: &ZoomEditorIn,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench
            .update(cx, |workbench, cx| workbench.zoom_editor(Some(1), cx));
    }

    pub(in crate::app) fn on_zoom_editor_out(
        &mut self,
        _: &ZoomEditorOut,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench
            .update(cx, |workbench, cx| workbench.zoom_editor(Some(-1), cx));
    }

    pub(in crate::app) fn on_zoom_editor_reset(
        &mut self,
        _: &ZoomEditorReset,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench
            .update(cx, |workbench, cx| workbench.zoom_editor(None, cx));
    }

    pub(in crate::app) fn on_send_selection_to_chat(
        &mut self,
        _: &SendSelectionToChat,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.send_selection_to_chat(cx);
        });
    }

    /// The rephraser's shortcut acts on whichever prompt Composer is on screen
    /// — the new-session home page or the selected session's Composer: the
    /// first press opens the panel, a press on an open, ready panel runs it.
    pub(in crate::app) fn on_rephrase_composer_draft(
        &mut self,
        _: &RephraseComposerDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Only where a prompt Composer with the wand is on screen: not during
        // onboarding, not in the bot space, and not over a terminal (the
        // Composer's own terminal mode or a terminal session).
        if self.onboarding.open || self.bot_shell.bot_mode {
            return;
        }
        if self.ui_state.workbench.active_tab == "agent" && self.new_session_open {
            self.toggle_new_session_rephrase_from_shortcut(window, cx);
            return;
        }
        if !self.conversation_context_active()
            || self.composer_terminal_mode
            || self
                .selected_session()
                .is_some_and(AgentSession::is_terminal)
        {
            return;
        }
        self.toggle_composer_rephrase_from_shortcut(window, cx);
    }

    pub(in crate::app) fn insert_composer_text_reference(
        &mut self,
        text: String,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            return;
        }
        let Some(composer_input) = (if self.new_session_open {
            Some(self.new_session_input.clone())
        } else {
            self.composer_input.clone()
        }) else {
            return;
        };
        composer_input.update(cx, |input, cx| {
            let existing = input.value();
            let needs_leading_space = !existing.is_empty()
                && !existing.ends_with(char::is_whitespace)
                && !text.starts_with(char::is_whitespace);
            let insertion = if needs_leading_space {
                format!(" {text} ")
            } else if text.ends_with('\n') || text.ends_with(' ') {
                text
            } else {
                format!("{text} ")
            };
            input.replace(insertion, window, cx);
            if focus {
                input.focus(window, cx);
            }
        });
        cx.notify();
    }

    /// Dispatch inline Diff review comments to the active Agent session (or
    /// open a prefilled new session when no chat session is active). When
    /// `auto_send` is true and the active composer has no unsent draft or
    /// attachments, submit immediately; otherwise append and focus the
    /// composer so existing user input is never clobbered.
    pub(in crate::app) fn send_diff_review_to_agent(
        &mut self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        prompt: String,
        auto_send: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if prompt.trim().is_empty() {
            return;
        }
        let has_active_chat_session = !self.new_session_open
            && self.view_session_id.is_some()
            && !self.composer_terminal_mode
            && !self
                .selected_session()
                .is_some_and(AgentSession::is_terminal);
        if !has_active_chat_session {
            self.open_new_session_with_prompt(workspace_id, prompt, window, cx);
            return;
        }
        let composer_input = self.ensure_composer_input(window, cx);
        let composer_empty = composer_input.read(cx).value().trim().is_empty()
            && self.composer_attachments.is_empty()
            && self.composer_queue_edit_in_composer.is_none();
        if auto_send && composer_empty {
            composer_input.update(cx, |input, cx| {
                input.set_value(prompt, window, cx);
            });
            self.submit_composer(window, cx);
            window.push_notification(
                (
                    NotificationType::Success,
                    locale::text(
                        "Diff review sent to Agent",
                        "已将 Diff 批注发送给 Agent",
                        "已將 Diff 批註傳送給 Agent",
                    ),
                ),
                cx,
            );
        } else {
            self.insert_composer_text_reference(prompt, true, window, cx);
            window.push_notification(
                (
                    NotificationType::Info,
                    locale::text(
                        "Diff review inserted into composer",
                        "已将 Diff 批注填入输入框",
                        "已將 Diff 批註填入輸入框",
                    ),
                ),
                cx,
            );
        }
    }

    pub(in crate::app) fn set_theme(
        &mut self,
        mode: ModelThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.appearance.theme = mode;
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.sync_workbench_window_backdrop(window, cx);
        self.queue_ui_state();
        cx.notify();
    }

    /// Change one appearance's palette, leaving the other appearance's choice
    /// intact — the two slots are independent by design.
    pub(in crate::app) fn set_theme_variant(
        &mut self,
        mode: GpuiThemeMode,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mark_live_theme_authoring_user_override();
        let selection = &mut self.ui_state.appearance.theme_selection;
        match mode {
            GpuiThemeMode::Light => selection.select_light(id),
            GpuiThemeMode::Dark => selection.select_dark(id),
        }
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.sync_workbench_window_backdrop(window, cx);
        self.queue_ui_state();
        cx.notify();
    }

    /// Applies both light and dark palettes of a paired theme family in one
    /// update so neither appearance slot lags behind.
    pub(in crate::app) fn set_theme_pair(
        &mut self,
        light_id: &str,
        dark_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mark_live_theme_authoring_user_override();
        let selection = &mut self.ui_state.appearance.theme_selection;
        selection.select_light(light_id);
        selection.select_dark(dark_id);
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.sync_workbench_window_backdrop(window, cx);
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_locale(
        &mut self,
        mode: LocaleMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.appearance.locale = mode;
        locale::apply_locale(mode);
        self.sync_locale_dependents(window, cx);
        crate::system_tray::update_locale(self.resolved_locale(), cx);
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn sync_locale_dependents(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let strings = self.strings();
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_placeholder(strings.sidebar_rename_placeholder, window, cx)
        });
        self.user_message_edit_input.update(cx, |input, cx| {
            input.set_placeholder(
                locale::text("Edit message", "编辑消息", "編輯訊息"),
                window,
                cx,
            )
        });
        if let Some(input) = self.composer_input_entity() {
            input.update(cx, |input, cx| {
                input.set_placeholder(strings.message_agent, window, cx)
            });
            self.composer_applied_placeholder = SharedString::from(strings.message_agent);
        }
        self.sync_new_session_input_placeholder(window, cx);
        self.new_session_worktree_name_input
            .update(cx, |input, cx| {
                input.set_placeholder(
                    locale::text("Worktree name", "Worktree 名称", "Worktree 名稱"),
                    window,
                    cx,
                )
            });
        self.new_session_worktree_path_input
            .update(cx, |input, cx| {
                input.set_placeholder(
                    locale::text("Managed path", "托管路径", "受管路徑"),
                    window,
                    cx,
                )
            });
        self.new_session_project_search.update(cx, |input, cx| {
            input.set_placeholder(strings.new_session_search_project, window, cx)
        });
        self.code_workbench
            .update(cx, |workbench, cx| workbench.sync_locale(window, cx));
        self.code_right_rail
            .update(cx, |right_rail, cx| right_rail.sync_locale(window, cx));
        if let Some(git_rail) = self.code_git_rail.as_ref() {
            git_rail.update(cx, |right_rail, cx| right_rail.sync_locale(window, cx));
        }
        self.management_view
            .update(cx, |management, cx| management.sync_locale(window, cx));
        // `sync_locale_dependents` can run while `FoundationSettings` is on the
        // stack (`SetLocale` and `UndoChanges` dispatch inside
        // `FoundationSettings::update`), so updating it synchronously would
        // double-lease `FoundationSettings` and panic.
        let settings_view = self.settings_view.clone();
        window.defer(cx, move |_window, cx| {
            settings_view.update(cx, |settings, cx| {
                settings.notify_settings_changed(cx);
            });
        });
        self.usage_view.update(cx, |_, cx| cx.notify());
        self.forge_hub_view.update(cx, |_, cx| cx.notify());
    }

    pub(in crate::app) fn set_window_scale_percent(
        &mut self,
        percent: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clamped = percent.clamp(75, 200);
        if self.ui_state.appearance.window_scale_percent == clamped {
            return;
        }
        self.ui_state.appearance.window_scale_percent = clamped;
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.invalidate_timeline_layout_measurements();
        self.rebuild_timeline_sizes();
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_interface_font_family(
        &mut self,
        family: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(family) = family.as_deref()
            && let Err(error) = crate::platform::load_selected_font_families(cx, &[family])
        {
            eprintln!("vibex-fonts: {error}");
        }
        self.ui_state.appearance.interface_font.family = family;
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_code_font_family(
        &mut self,
        family: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(family) = family.as_deref()
            && let Err(error) = crate::platform::load_selected_font_families(cx, &[family])
        {
            eprintln!("vibex-fonts: {error}");
        }
        self.ui_state.appearance.code_font.family = family;
        let code_family = self
            .ui_state
            .appearance
            .code_font
            .family
            .clone()
            .unwrap_or_else(|| crate::theme::default_mono_font_family().to_string());
        let code_size = self.ui_state.appearance.code_font.size;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_code_font(code_family, code_size, cx)
        });
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn adjust_interface_font(
        &mut self,
        size_delta: i16,
        weight_delta: i16,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.appearance.interface_font.size = adjust_u16(
            self.ui_state.appearance.interface_font.size,
            size_delta,
            12,
            24,
        );
        self.ui_state.appearance.interface_font.weight = adjust_u16(
            self.ui_state.appearance.interface_font.weight,
            weight_delta,
            100,
            900,
        );
        Theme::global_mut(cx).font_size = theme::scaled_font_size(
            self.ui_state.appearance.interface_font.size,
            self.ui_state.appearance.window_scale_percent,
        );
        apply_code_font_weight(self.ui_state.appearance.code_font.weight, cx);
        self.invalidate_timeline_layout_measurements();
        self.rebuild_timeline_sizes();
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn adjust_code_font(
        &mut self,
        size_delta: i16,
        weight_delta: i16,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.appearance.code_font.size =
            adjust_u16(self.ui_state.appearance.code_font.size, size_delta, 10, 24);
        self.ui_state.appearance.code_font.weight = adjust_u16(
            self.ui_state.appearance.code_font.weight,
            weight_delta,
            100,
            900,
        );
        Theme::global_mut(cx).mono_font_size = theme::scaled_font_size(
            self.ui_state.appearance.code_font.size,
            self.ui_state.appearance.window_scale_percent,
        );
        apply_code_font_weight(self.ui_state.appearance.code_font.weight, cx);
        self.invalidate_timeline_layout_measurements();
        self.rebuild_timeline_sizes();
        let code_family = self
            .ui_state
            .appearance
            .code_font
            .family
            .clone()
            .unwrap_or_else(|| crate::theme::default_mono_font_family().to_string());
        let code_size = self.ui_state.appearance.code_font.size;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_code_font(code_family, code_size, cx)
        });
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_terminal_ligatures(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.ui_state.appearance.terminal_ligatures = enabled;
        apply_terminal_visuals(
            self.ui_state.appearance.terminal_ligatures,
            self.ui_state.appearance.terminal_opacity_percent,
            cx,
        );
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_terminal_opacity_percent(
        &mut self,
        percent: u16,
        cx: &mut Context<Self>,
    ) {
        let clamped = percent.clamp(60, 100);
        if self.ui_state.appearance.terminal_opacity_percent == clamped {
            return;
        }
        self.ui_state.appearance.terminal_opacity_percent = clamped;
        apply_terminal_visuals(
            self.ui_state.appearance.terminal_ligatures,
            self.ui_state.appearance.terminal_opacity_percent,
            cx,
        );
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_session_turn_preview_rail(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.session.turn_preview_rail = enabled;
        if !enabled {
            self.turn_preview_rail_visible = false;
            self.turn_preview_active_index = None;
            for view in self.session_views.values_mut() {
                view.turn_preview_rail_visible = false;
                view.turn_preview_active_index = None;
            }
        }
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_session_content_width(
        &mut self,
        mode: SessionContentWidthMode,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.session.content_width = mode;
        self.invalidate_timeline_layout_measurements();
        self.rebuild_timeline_sizes();
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_reasoning_display_mode(
        &mut self,
        mode: ReasoningDisplayMode,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.session.reasoning_display_mode == mode {
            return;
        }
        self.ui_state.session.reasoning_display_mode = mode;
        self.reasoning_expansion.clear();
        self.invalidate_timeline_render_caches();
        self.rebuild_timeline_sizes();
        self.queue_ui_state();
        self.sync_timeline_display_settings_to_runtime(cx);
        cx.notify();
    }

    /// Choose how an expanded reasoning body is drawn while it streams.
    ///
    /// The choice reshapes an expanded reasoning row, so it invalidates the
    /// measurements taken against the old shape rather than merely repainting:
    /// a thought's row is now a fixed window instead of the whole body, and a
    /// virtual-list extent left holding the old height would leave the rows
    /// below it either slack or clipped.
    pub(in crate::app) fn set_reasoning_expansion_mode(
        &mut self,
        mode: ReasoningExpansionMode,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.session.reasoning_expansion_mode == mode {
            return;
        }
        self.ui_state.session.reasoning_expansion_mode = mode;
        self.invalidate_timeline_layout_measurements();
        self.rebuild_timeline_sizes();
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_reasoning_expanded_by_default(
        &mut self,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.session.reasoning_expanded_by_default == expanded {
            return;
        }
        self.ui_state.session.reasoning_expanded_by_default = expanded;
        self.reasoning_expansion.clear();
        self.invalidate_timeline_layout_measurements();
        self.rebuild_timeline_sizes();
        self.queue_ui_state();
        self.sync_timeline_display_settings_to_runtime(cx);
        cx.notify();
    }

    pub(in crate::app) fn set_enhanced_command_execution_display(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.session.enhanced_command_execution_display = enabled;
        self.invalidate_timeline_layout_measurements();
        self.rebuild_timeline_sizes();
        self.queue_ui_state();
        self.sync_timeline_display_settings_to_runtime(cx);
        cx.notify();
    }

    pub(in crate::app) fn set_enhanced_file_operation_display(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.session.enhanced_file_operation_display = enabled;
        self.invalidate_timeline_layout_measurements();
        self.rebuild_timeline_sizes();
        self.queue_ui_state();
        self.sync_timeline_display_settings_to_runtime(cx);
        cx.notify();
    }

    pub(in crate::app) fn set_intelligent_ui_mode(
        &mut self,
        mode: vibex_core::IntelligentUiMode,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.session.intelligent_ui_mode == mode {
            return;
        }
        self.ui_state.session.intelligent_ui_mode = mode;
        if let Some(runtime) = &self.runtime {
            runtime.agent().manager().set_intelligent_ui_mode(mode);
        }
        self.queue_ui_state();
        cx.notify();
    }

    /// Keeps runs of tool calls folded while the Agent works.
    ///
    /// The fold changes which rows are drawn, not which rows exist, so the
    /// measured heights are dropped and the page is rebuilt from the new
    /// disclosure. It does not clear the reader's own choices: a run they
    /// opened stays open, and a folded one can always be opened again.
    pub(in crate::app) fn set_auto_collapse_tool_calls(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.session.auto_collapse_tool_calls == enabled {
            return;
        }
        self.ui_state.session.auto_collapse_tool_calls = enabled;
        self.invalidate_timeline_layout_measurements();
        self.rebuild_timeline_sizes();
        self.queue_ui_state();
        self.sync_timeline_display_settings_to_runtime(cx);
        cx.notify();
    }

    pub(in crate::app) fn set_show_agent_generation_status(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.session.show_agent_generation_status = enabled;
        if !enabled {
            self.agent_generation_stats = None;
        }
        self.queue_ui_state();
        self.sync_timeline_display_settings_to_runtime(cx);
        cx.notify();
    }

    pub(in crate::app) fn sync_timeline_display_settings_to_runtime(&self, cx: &App) {
        let settings = AgentTimelineDisplaySettings {
            show_agent_generation_status: self.ui_state.session.show_agent_generation_status,
            reasoning_display_mode: match self.ui_state.session.reasoning_display_mode {
                ReasoningDisplayMode::LatestAtBottom => {
                    AgentTimelineReasoningDisplayMode::LatestAtBottom
                }
                ReasoningDisplayMode::Timeline => AgentTimelineReasoningDisplayMode::Timeline,
            },
            reasoning_expanded_by_default: self.ui_state.session.reasoning_expanded_by_default,
            enhanced_command_execution_display: self
                .ui_state
                .session
                .enhanced_command_execution_display,
            enhanced_file_operation_display: self.ui_state.session.enhanced_file_operation_display,
            auto_collapse_tool_calls: self.ui_state.session.auto_collapse_tool_calls,
        };
        if let Some(runtime) = self.local_authority() {
            runtime.set_timeline_display_settings(settings);
        } else if let Some(backend) = self.backend.clone()
            && let Some(handle) = self.plugin_tokio_handle(cx)
        {
            handle.spawn(async move {
                let _ = backend
                    .agent()
                    .set_timeline_display_settings(vibex_backend::MutationRequest::new(settings))
                    .await;
            });
        }
    }

    pub(in crate::app) fn sync_composer_draft_to_runtime(&self, session_id: &str, cx: &App) {
        let text = self.composer_drafts.get(session_id).and_then(|draft| {
            let (text, _) = composer_submission_payload(draft.content.text(), &draft.attachments);
            (!text.trim().is_empty()).then_some(text)
        });
        if let Some(runtime) = self.local_authority() {
            runtime.set_session_composer_draft(session_id, text);
        } else if let Some(backend) = self.backend.clone()
            && let Ok(parsed_id) = VibexSessionId::parse(session_id.to_string())
            && let Some(handle) = self.plugin_tokio_handle(cx)
        {
            let seq_map = self.remote_draft_sync_seq.clone();
            let key = session_id.to_string();
            let seq = {
                let mut guard = seq_map.lock().unwrap_or_else(|e| e.into_inner());
                let entry = guard.entry(key.clone()).or_insert(0);
                *entry = entry.wrapping_add(1);
                *entry
            };
            let flush_immediately = text.is_none();
            handle.spawn(async move {
                if !flush_immediately {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    let latest = seq_map
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&key)
                        .copied()
                        .unwrap_or(0);
                    if latest != seq {
                        return;
                    }
                }
                let _ = backend.agent().set_composer_draft(parsed_id, text).await;
            });
        }
    }

    pub(in crate::app) fn sync_all_composer_drafts_to_runtime(&self) {
        let Some(runtime) = self.local_authority() else {
            return;
        };
        let drafts = self
            .composer_drafts
            .drafts
            .iter()
            .filter_map(|(session_id, draft)| {
                let (text, _) =
                    composer_submission_payload(draft.content.text(), &draft.attachments);
                (!text.trim().is_empty()).then_some((session_id.clone(), text))
            })
            .collect();
        runtime.replace_session_composer_drafts(drafts);
    }

    pub(in crate::app) fn resolve_or_fetch_remote_workspace_image(
        &self,
        workspace_id: &vibex_core::WorkspaceId,
        relative_path: &str,
    ) -> Option<PathBuf> {
        let key = (workspace_id.as_str().to_string(), relative_path.to_string());
        let mut guard = self
            .remote_image_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match guard.get(&key) {
            Some(RemoteWorkspaceImageCacheEntry::Ready(path)) if path.is_file() => {
                Some(path.clone())
            }
            Some(
                RemoteWorkspaceImageCacheEntry::Loading | RemoteWorkspaceImageCacheEntry::Failed,
            ) => None,
            _ => {
                guard.insert(key, RemoteWorkspaceImageCacheEntry::Loading);
                let _ = self
                    .remote_image_fetch_tx
                    .send((workspace_id.clone(), relative_path.to_string()));
                None
            }
        }
    }

    pub(in crate::app) fn start_remote_image_fetcher(
        &mut self,
        mut rx: mpsc::UnboundedReceiver<(vibex_core::WorkspaceId, String)>,
        cx: &mut Context<Self>,
    ) {
        let cache = self.remote_image_cache.clone();
        let cache_dir = self
            .config
            .as_ref()
            .map(|cfg| cfg.home_dir.join("desktop").join("remote-image-cache"))
            .unwrap_or_else(|| std::env::temp_dir().join("vibex-remote-image-cache"));
        self.remote_image_fetch_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some((workspace_id, relative_path)) = rx.recv().await {
                    let backend_opt = entity
                        .read_with(cx, |this, _| {
                            this.remote_client
                                .is_some()
                                .then(|| this.backend.clone())
                                .flatten()
                        })
                        .ok()
                        .flatten();
                    let Some(backend) = backend_opt else {
                        let key = (workspace_id.as_str().to_string(), relative_path);
                        cache.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                        continue;
                    };
                    let key = (workspace_id.as_str().to_string(), relative_path.clone());
                    let dir = cache_dir.clone();
                    let cache_for_task = cache.clone();
                    let entity_for_task = entity.clone();
                    let ws_for_read = workspace_id.clone();
                    let rel_for_read = relative_path.clone();
                    let runner = gpui_tokio::Tokio::spawn(cx, async move {
                        const MAX_REMOTE_IMAGE_BYTES: usize = 8 * 1024 * 1024;
                        let bytes = backend
                            .file()
                            .read_file_bytes(
                                ws_for_read,
                                rel_for_read.clone(),
                                MAX_REMOTE_IMAGE_BYTES,
                            )
                            .await
                            .ok()?;
                        tokio::task::spawn_blocking(move || {
                            use std::hash::{Hash as _, Hasher as _};
                            std::fs::create_dir_all(&dir).ok()?;
                            let mut hasher = std::collections::hash_map::DefaultHasher::new();
                            key.0.hash(&mut hasher);
                            key.1.hash(&mut hasher);
                            let hash = hasher.finish();
                            let ext = Path::new(&rel_for_read)
                                .extension()
                                .and_then(|e| e.to_str())
                                .filter(|e| {
                                    e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric())
                                })
                                .unwrap_or("img");
                            let dest = dir.join(format!("{hash:016x}.{ext}"));
                            std::fs::write(&dest, &bytes).ok()?;
                            Some(dest)
                        })
                        .await
                        .ok()
                        .flatten()
                    });
                    cx.spawn(async move |cx| {
                        let fetched = runner.await.ok().flatten();
                        let entry = match fetched {
                            Some(path) => RemoteWorkspaceImageCacheEntry::Ready(path),
                            None => RemoteWorkspaceImageCacheEntry::Failed,
                        };
                        {
                            let mut guard =
                                cache_for_task.lock().unwrap_or_else(|e| e.into_inner());
                            if guard.len() > 256 {
                                guard.clear();
                            }
                            guard.insert((workspace_id.as_str().to_string(), relative_path), entry);
                        }
                        let _ = entity_for_task.update(cx, |this, cx| {
                            this.remote_image_cache_revision =
                                this.remote_image_cache_revision.wrapping_add(1);
                            this.timeline_image_dimensions.clear();
                            cx.notify();
                        });
                    })
                    .detach();
                }
            },
        ));
    }

    pub(in crate::app) fn start_ssh_askpass_listener(&mut self, cx: &mut Context<Self>) {
        // The askpass callback lives in a process-global static; registering it
        // from parallel `#[gpui::test]` benches would drop another test's sender
        // from the wrong thread and trip GPUI's `TestScheduler` determinism check.
        if cfg!(test) {
            return;
        }
        let (tx, mut rx) =
            mpsc::unbounded_channel::<crate::ssh_connection::command::SshAskpassRequest>();
        crate::ssh_connection::command::register_ssh_askpass_handler(Arc::new(move |req| {
            let _ = tx.send(req);
        }));
        self.ssh_askpass_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(request) = rx.recv().await {
                    let _ = entity.update(cx, |this, cx| {
                        this.open_ssh_askpass_dialog(request, cx);
                    });
                }
            },
        ));
    }

    pub(in crate::app) fn open_ssh_askpass_dialog(
        &mut self,
        request: crate::ssh_connection::command::SshAskpassRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(window_handle) = self.window_handle else {
            let _ = request.response.send(None);
            return;
        };

        let _ = window_handle.update(cx, |_, window, cx| {
            open_ssh_askpass_dialog_in_window(request, window, cx);
        });
    }

    /// Detects OS sleep/wake (lid open) via wall-clock jump against a 2-second
    /// sleep and immediately probes all remote transports instead of waiting
    /// up to 45 seconds for TCP/WebSocket heartbeats to time out.
    pub(in crate::app) fn start_remote_wake_watchdog(&mut self, cx: &mut Context<Self>) {
        self.remote_wake_watchdog_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let mut last_wall = std::time::SystemTime::now();
                loop {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let now_wall = std::time::SystemTime::now();
                    let jumped = now_wall
                        .duration_since(last_wall)
                        .is_ok_and(|delta| delta >= Duration::from_secs(6));
                    last_wall = now_wall;
                    if jumped {
                        let alive = entity
                            .update(cx, |this, cx| {
                                this.probe_remote_connections_on_resume(true, cx);
                            })
                            .is_ok();
                        if !alive {
                            break;
                        }
                    }
                }
            },
        ));
    }

    pub(in crate::app) fn probe_remote_connections_on_resume(
        &mut self,
        is_system_wake: bool,
        cx: &mut Context<Self>,
    ) {
        let signal = if is_system_wake {
            vibex_remote_client::RemoteLifecycleSignal::ComputerResumed
        } else {
            vibex_remote_client::RemoteLifecycleSignal::AppResumed
        };

        // 1. Immediately wake any pooled runtimes waiting on long backoff timers.
        let waking_ids = self.runtime_pool.reconnecting_runtime_ids();
        for runtime_id in waking_ids {
            if let Some(runtime) = self
                .runtime_registry
                .remote_or_colleague(&runtime_id)
                .cloned()
                && runtime.auto_connect
            {
                self.runtime_pool.reset_reconnect_backoff(&runtime_id);
                self.connect_pooled_runtime_in_background(runtime, cx);
            }
        }

        // 2. Fast 3-second liveness probe for active + online pooled remotes.
        let mut targets: Vec<(String, DesktopRemoteClient)> = self.runtime_pool.online_clients();
        if let Some(active) = self.remote_client.as_ref()
            && !targets.iter().any(|(id, _)| id == &active.runtime_id)
        {
            targets.push((active.runtime_id.clone(), active.clone()));
        }
        for (runtime_id, client) in targets {
            let transport = client.backend.transport().clone();
            transport.apply_lifecycle_signal(signal.clone());
            let ssh_profile = self.ssh_profile_for_runtime(&runtime_id);
            let probe_rt = runtime_id.clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                transport
                    .heartbeat_with_timeout(Duration::from_secs(3))
                    .await
                    .is_ok()
            });
            cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    let healthy = runner.await.unwrap_or(false);
                    if healthy {
                        return;
                    }
                    if let Some(profile) = ssh_profile {
                        let program = profile
                            .ssh_client_path
                            .clone()
                            .unwrap_or_else(|| PathBuf::from("ssh"));
                        let destination = profile.ssh_destination();
                        let cfg = profile.ssh_config_path.clone();
                        cx.background_executor()
                            .spawn(async move {
                                crate::ssh_connection::command::cleanup_managed_control_socket(
                                    &program,
                                    &destination,
                                    cfg.as_deref(),
                                );
                            })
                            .await;
                    }
                    let _ = entity.update(cx, |this, cx| {
                        this.runtime_pool.drop_ssh_tunnel(&probe_rt);
                        this.runtime_pool.reset_reconnect_backoff(&probe_rt);
                        this.remote_port_forwards
                            .retain(|(rt, _), _| rt != &probe_rt);
                        if this
                            .remote_client
                            .as_ref()
                            .is_some_and(|c| c.runtime_id == probe_rt)
                        {
                            this.ssh_tunnel = None;
                            this.ssh_tunnel_spec = None;
                            this.ssh_tunnel_generation = this.ssh_tunnel_generation.wrapping_add(1);
                            this.ssh_tunnel_task = None;
                            if let Some(runtime) = this.runtime_registry.remote(&probe_rt).cloned()
                            {
                                if let Some(profile) = this.wsl_profile_for_runtime(&probe_rt) {
                                    this.begin_wsl_restore(
                                        runtime,
                                        profile,
                                        RuntimeConnectOrigin::Switch,
                                        cx,
                                    );
                                } else if let Some(profile) =
                                    this.ssh_profile_for_runtime(&probe_rt)
                                {
                                    this.begin_ssh_restore(
                                        runtime,
                                        profile,
                                        RuntimeConnectOrigin::Switch,
                                        cx,
                                    );
                                } else {
                                    this.begin_remote_connect(
                                        runtime,
                                        RuntimeConnectOrigin::Switch,
                                        cx,
                                    );
                                }
                            }
                        } else if let Some(runtime) = this
                            .runtime_registry
                            .remote_or_colleague(&probe_rt)
                            .cloned()
                            && runtime.auto_connect
                        {
                            this.connect_pooled_runtime_in_background(runtime, cx);
                        }
                    });
                },
            )
            .detach();
        }
    }

    /// Runs server-side `search_sessions` in parallel across the active remote
    /// runtime and every online pooled remote runtime so `Cmd+K` returns
    /// sub-second cross-instance message hits without downloading full history.
    pub(in crate::app) fn trigger_remote_session_search(
        &mut self,
        query: String,
        cx: &mut Context<Self>,
    ) {
        let mut backends: Vec<(String, String, BackendFacade)> = Vec::new();
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        if self.remote_client.is_some()
            && let Some(backend) = self.backend.clone()
        {
            backends.push((
                active_id.clone(),
                self.runtime_display_label(&active_id),
                backend,
            ));
        }
        for (rt_id, client) in self.runtime_pool.online_clients() {
            if backends.iter().any(|(existing, _, _)| existing == &rt_id) {
                continue;
            }
            backends.push((
                rt_id.clone(),
                self.runtime_display_label(&rt_id),
                client.backend.facade(),
            ));
        }
        if backends.is_empty() {
            return;
        }
        self.remote_session_search_generation =
            self.remote_session_search_generation.wrapping_add(1);
        let generation = self.remote_session_search_generation;
        let query_for_search = query.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let futs = backends.into_iter().map(|(rt_id, rt_label, facade)| {
                let q = query_for_search.clone();
                async move {
                    let res = facade.agent().search_sessions(q, 32).await;
                    (rt_id, rt_label, res)
                }
            });
            futures_util::future::join_all(futs).await
        });
        self.remote_session_search_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcomes = runner.await.unwrap_or_default();
                let _ = entity.update(cx, |this, cx| {
                    if this.remote_session_search_generation != generation {
                        return;
                    }
                    let mut results = Vec::new();
                    let active_rt = this.runtime_registry.active_runtime_id().to_string();
                    for (rt_id, rt_label, res) in outcomes {
                        let Ok(hits) = res else {
                            continue;
                        };
                        let badge = (rt_id != LOCAL_RUNTIME_ID).then(|| rt_label.clone());
                        for hit in hits {
                            let (title, project_name, agent_id, last_ms) = if rt_id == active_rt {
                                this.sessions
                                    .iter()
                                    .find(|s| s.id == hit.session_id)
                                    .map(|s| {
                                        let proj = this
                                            .workspaces
                                            .iter()
                                            .find(|(_, w)| w.id == s.workspace_id)
                                            .map(|(p, _)| this.sidebar_project_display_name(p))
                                            .unwrap_or_default();
                                        (
                                            s.title.clone(),
                                            proj,
                                            s.agent_id.clone(),
                                            s.last_message_at_ms,
                                        )
                                    })
                                    .unwrap_or_else(|| {
                                        (
                                            hit.session_id.as_str().to_string(),
                                            String::new(),
                                            AgentId::parse("codex").expect("valid agent id"),
                                            0,
                                        )
                                    })
                            } else if let Some(mirror) = this.sidebar_mirrors.get(&rt_id) {
                                mirror
                                    .sessions
                                    .iter()
                                    .find(|s| s.id == hit.session_id)
                                    .map(|s| {
                                        let proj = mirror
                                            .projects
                                            .iter()
                                            .find(|p| p.id == s.project_id)
                                            .map(|p| p.name.clone())
                                            .unwrap_or_default();
                                        let aid = AgentId::parse(s.agent_id.clone())
                                            .unwrap_or_else(|_| {
                                                AgentId::parse("codex").expect("valid agent id")
                                            });
                                        (s.title.clone(), proj, aid, s.updated_at_ms)
                                    })
                                    .unwrap_or_else(|| {
                                        (
                                            hit.session_id.as_str().to_string(),
                                            String::new(),
                                            AgentId::parse("codex").expect("valid agent id"),
                                            0,
                                        )
                                    })
                            } else {
                                (
                                    hit.session_id.as_str().to_string(),
                                    String::new(),
                                    AgentId::parse("codex").expect("valid agent id"),
                                    0,
                                )
                            };
                            results.push(SessionSearchResult {
                                session_id: hit.session_id.clone(),
                                runtime_id: Some(rt_id.clone()),
                                host_badge: badge.clone(),
                                agent_id,
                                session_title: title,
                                project_name,
                                last_message_at_ms: last_ms,
                                excerpt: (!hit.snippet.trim().is_empty()).then_some(hit.snippet),
                                target: Some(SessionSearchTarget {
                                    session_id: hit.session_id,
                                    turn_id: String::new(),
                                    item_id: None,
                                    first_sequence: hit.sequence,
                                }),
                            });
                        }
                    }
                    this.remote_session_search_hits = results;
                    this.remote_session_search_query = Some(query);
                    this.remote_session_search_task = None;
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn handle_open_remote_in_external_tool(
        &mut self,
        tool_id: String,
        relative_path: String,
        cx: &mut Context<Self>,
    ) {
        let workspace_root = self
            .view_session()
            .map(|s| s.workspace_root.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.workspaces
                    .first()
                    .map(|(_, w)| w.root_path.trim().to_string())
            })
            .unwrap_or_default();
        let full_remote_path = if relative_path.trim().is_empty() {
            workspace_root.clone()
        } else if workspace_root.is_empty() {
            relative_path.clone()
        } else {
            format!(
                "{}/{}",
                workspace_root.trim_end_matches('/'),
                relative_path.trim_start_matches('/')
            )
        };
        if tool_id == "copy-remote-path" {
            cx.write_to_clipboard(ClipboardItem::new_string(full_remote_path.clone()));
            self.runtime_note = Some(format!(
                "{}: {full_remote_path}",
                locale::text("Copied remote path", "已复制远程路径", "已複製遠端路徑")
            ));
            cx.notify();
            return;
        }
        let runtime_id = self.runtime_registry.active_runtime_id().to_string();
        let ssh_profile = self.ssh_profile_for_runtime(&runtime_id);
        let wsl_profile = self.wsl_profile_for_runtime(&runtime_id);
        if tool_id == "native-terminal" {
            if let Some(profile) = ssh_profile {
                let target = if !profile.ssh_alias.trim().is_empty() {
                    profile.ssh_alias.clone()
                } else if let Some(user) = profile.user.as_deref().filter(|u| !u.is_empty()) {
                    format!("{user}@{}", profile.host)
                } else {
                    profile.host.clone()
                };
                let cmd = if profile.port == 22 {
                    format!(
                        "ssh -t {target} \"cd '{}' && exec \\$SHELL -l\"",
                        full_remote_path.replace('\'', "'\\''")
                    )
                } else {
                    format!(
                        "ssh -t -p {} {target} \"cd '{}' && exec \\$SHELL -l\"",
                        profile.port,
                        full_remote_path.replace('\'', "'\\''")
                    )
                };
                cx.write_to_clipboard(ClipboardItem::new_string(cmd));
                self.runtime_note = Some(
                    locale::text(
                        "Copied remote SSH terminal command to clipboard",
                        "已复制远程 SSH 终端命令到剪贴板",
                        "已複製遠端 SSH 終端命令到剪貼簿",
                    )
                    .to_string(),
                );
                cx.notify();
            }
            return;
        }
        let encoded_path = if full_remote_path.starts_with('/') {
            full_remote_path.clone()
        } else {
            format!("/{full_remote_path}")
        };
        let uri = if let Some(profile) = ssh_profile {
            let authority = if !profile.ssh_alias.trim().is_empty() {
                profile.ssh_alias.clone()
            } else {
                let host_part = if profile.port == 22 {
                    profile.host.clone()
                } else {
                    format!("{}:{}", profile.host, profile.port)
                };
                match profile.user.as_deref().filter(|u| !u.is_empty()) {
                    Some(user) => format!("{user}@{host_part}"),
                    None => host_part,
                }
            };
            match tool_id.as_str() {
                "vscode" => Some(format!(
                    "vscode://vscode-remote/ssh-remote+{authority}{encoded_path}"
                )),
                "vscode-insiders" => Some(format!(
                    "vscode-insiders://vscode-remote/ssh-remote+{authority}{encoded_path}"
                )),
                "cursor" => Some(format!(
                    "cursor://vscode-remote/ssh-remote+{authority}{encoded_path}"
                )),
                "windsurf" => Some(format!(
                    "windsurf://vscode-remote/ssh-remote+{authority}{encoded_path}"
                )),
                "zed" => Some(format!("zed://ssh/{authority}{encoded_path}")),
                _ => None,
            }
        } else if let Some(profile) = wsl_profile {
            let distro = &profile.distro;
            match tool_id.as_str() {
                "vscode" => Some(format!("vscode://vscode-remote/wsl+{distro}{encoded_path}")),
                "vscode-insiders" => Some(format!(
                    "vscode-insiders://vscode-remote/wsl+{distro}{encoded_path}"
                )),
                "cursor" => Some(format!("cursor://vscode-remote/wsl+{distro}{encoded_path}")),
                "windsurf" => Some(format!(
                    "windsurf://vscode-remote/wsl+{distro}{encoded_path}"
                )),
                _ => None,
            }
        } else {
            None
        };
        if let Some(uri) = uri {
            if let Err(err) = crate::platform::open_external_url(&uri) {
                self.agent_error = Some(format!("{}: {}", err.code, err.message));
                cx.notify();
            }
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(full_remote_path));
            self.runtime_note = Some(
                locale::text(
                    "Remote IDE launch requires an SSH or WSL profile; copied remote path instead",
                    "外部 IDE 远程打开需要 SSH 或 WSL 配置，已复制远程路径",
                    "外部 IDE 遠端開啟需要 SSH 或 WSL 設定，已複製遠端路徑",
                )
                .to_string(),
            );
            cx.notify();
        }
    }

    pub(in crate::app) fn open_remote_localhost_forwarded_url(
        &mut self,
        url: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote_port) = parse_remote_localhost_port(&url) else {
            let _ = validate_external_open_url(&url)
                .and_then(|v| crate::platform::open_external_url(&v.url));
            return;
        };
        let runtime_id = self.runtime_registry.active_runtime_id().to_string();
        let Some(profile) = self.ssh_profile_for_runtime(&runtime_id) else {
            let _ = validate_external_open_url(&url)
                .and_then(|v| crate::platform::open_external_url(&v.url));
            return;
        };
        // Never double-forward Vibex's own SSH gateway loopback port or an
        // existing forwarded local port.
        if remote_port == profile.local_tunnel_port
            || self
                .remote_port_forwards
                .values()
                .any(|(lp, _)| *lp == remote_port)
        {
            let _ = validate_external_open_url(&url)
                .and_then(|v| crate::platform::open_external_url(&v.url));
            return;
        }
        let key = (runtime_id.clone(), remote_port);
        if let Some((local_port, tunnel)) = self.remote_port_forwards.get_mut(&key)
            && tunnel.try_wait().ok().flatten().is_none()
        {
            let target = rewrite_url_port(&url, *local_port).unwrap_or(url);
            let _ = validate_external_open_url(&target)
                .and_then(|v| crate::platform::open_external_url(&v.url));
            return;
        }
        self.remote_port_forwards.remove(&key);
        let program = profile
            .ssh_client_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("ssh"));
        let destination = profile.ssh_destination();
        let config_path = profile.ssh_config_path.clone();
        self.runtime_note = Some(format!(
            "{} localhost:{remote_port}…",
            locale::text(
                "Forwarding remote port",
                "正在转发远程端口",
                "正在轉發遠端連接埠"
            )
        ));
        cx.notify();
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let spawn_res = cx
                    .background_executor()
                    .spawn(async move {
                        let local_port = select_local_port(remote_port, 20)
                            .or_else(|_| select_local_port(0, 1))
                            .map_err(|e| e.to_string())?;
                        let spec = TunnelSpec::new(
                            program,
                            destination,
                            config_path,
                            local_port,
                            remote_port,
                        )
                        .map_err(|e| e.to_string())?;
                        let mut tunnel = TunnelProcess::spawn(&spec).map_err(|e| e.to_string())?;
                        let deadline = std::time::Instant::now() + Duration::from_secs(5);
                        while !crate::ssh_connection::wsl::localhost_forwarded(local_port) {
                            if std::time::Instant::now() >= deadline
                                || tunnel.try_wait().ok().flatten().is_some()
                            {
                                let _ = tunnel.stop();
                                return Err(format!(
                                    "timed out forwarding remote localhost:{remote_port}"
                                ));
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        Ok::<_, String>((local_port, tunnel))
                    })
                    .await;
                let _ = entity.update(cx, |this, cx| match spawn_res {
                    Ok((local_port, tunnel)) => {
                        this.remote_port_forwards.insert(key, (local_port, tunnel));
                        let forwarded =
                            rewrite_url_port(&url, local_port).unwrap_or_else(|| url.clone());
                        this.runtime_note = Some(format!(
                            "Forwarded remote localhost:{remote_port} → localhost:{local_port}"
                        ));
                        let _ = validate_external_open_url(&forwarded)
                            .and_then(|v| crate::platform::open_external_url(&v.url));
                        cx.notify();
                    }
                    Err(err) => {
                        this.agent_error = Some(err);
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn set_close_behavior(
        &mut self,
        behavior: CloseBehavior,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.desktop_behavior.close_behavior = behavior;
        self.queue_ui_state();
        cx.notify();
    }

    /// Apply a draft proxy configuration and keep the workbench's copy in step
    /// with the normalized result the runtime accepted.
    pub(in crate::app) fn apply_network_proxy(
        &mut self,
        next: NetworkProxyUiState,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .remote_supports_management_op(vibex_backend::BackendOperation::ManagementNetworkProxy)
            && let Some(backend) = self.backend.clone()
        {
            let normalized = match vibex_desktop_runtime::network_proxy::normalize_settings(&next) {
                Ok(normalized) => normalized,
                Err(error) => {
                    self.queue_settings_operation_notice(
                        SettingsOperationNotice::error(localize_network_proxy_error(&error)),
                        cx,
                    );
                    return false;
                }
            };
            self.remote_network_proxy = Some(normalized.clone());
            let management = backend.management().clone();
            let authority_generation = self.authority_generation;
            let wire = vibex_desktop_runtime::network_proxy::to_wire(&normalized);
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                management
                    .set_network_proxy(MutationRequest::new(wire))
                    .await
            });
            self.remote_network_proxy_task = Some(cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    let outcome = runner.await;
                    let _ = entity.update(cx, |this, cx| {
                        this.remote_network_proxy_task = None;
                        if this.authority_generation != authority_generation {
                            return;
                        }
                        match outcome {
                            Ok(Ok(saved)) => {
                                this.remote_network_proxy =
                                    Some(vibex_desktop_runtime::network_proxy::from_wire(&saved));
                            }
                            Ok(Err(error)) => {
                                this.queue_settings_operation_notice(
                                    SettingsOperationNotice::error(localize_network_proxy_error(
                                        &error.message,
                                    )),
                                    cx,
                                );
                            }
                            Err(_) => {}
                        }
                        this.settings_view.update(cx, |_, cx| cx.notify());
                        cx.notify();
                    });
                },
            ));
            return true;
        }
        match vibex_desktop_runtime::network_proxy::configure(&next) {
            Ok(normalized) => {
                self.ui_state.network_proxy = normalized;
                self.queue_ui_state();
                true
            }
            Err(error) => {
                self.queue_settings_operation_notice(
                    SettingsOperationNotice::error(localize_network_proxy_error(&error)),
                    cx,
                );
                false
            }
        }
    }

    pub(in crate::app) fn set_network_proxy_mode(
        &mut self,
        mode: NetworkProxyMode,
        cx: &mut Context<Self>,
    ) {
        let next = NetworkProxyUiState {
            mode,
            ..self.effective_network_proxy()
        };
        self.apply_network_proxy(next, cx);
        cx.notify();
    }

    pub(in crate::app) fn set_network_proxy_url(&mut self, value: String, cx: &mut Context<Self>) {
        let next = NetworkProxyUiState {
            proxy_url: (!value.trim().is_empty()).then_some(value.trim().to_string()),
            ..self.effective_network_proxy()
        };
        self.apply_network_proxy(next, cx);
        cx.notify();
    }

    pub(in crate::app) fn set_network_proxy_bypass(
        &mut self,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let next = NetworkProxyUiState {
            bypass: value,
            ..self.effective_network_proxy()
        };
        self.apply_network_proxy(next, cx);
        cx.notify();
    }

    pub(in crate::app) fn set_terminal_shell(&mut self, shell: String, cx: &mut Context<Self>) {
        self.ui_state.terminal_preferences.shell = (!shell.is_empty()).then_some(shell);
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn try_open_web_link_in_embedded_browser(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.ui_state.browser.link_open_mode.uses_embedded_browser() {
            let opened = self.code_workbench.update(cx, |workbench, cx| {
                workbench.open_web_link(url.to_string(), window, cx)
            });
            if opened {
                self.reveal_code_preview(cx);
                return true;
            }
        }
        if self.remote_client.is_some() && parse_remote_localhost_port(url).is_some() {
            self.open_remote_localhost_forwarded_url(url.to_string(), window, cx);
            return true;
        }
        false
    }

    pub(in crate::app) fn set_browser_link_open_mode(
        &mut self,
        link_open_mode: BrowserLinkOpenMode,
        cx: &mut Context<Self>,
    ) {
        let next = BrowserUiState {
            link_open_mode,
            ..self.ui_state.browser.clone()
        };
        self.apply_browser_preferences(next, cx);
    }

    pub(in crate::app) fn set_browser_start_page(
        &mut self,
        start_page: BrowserStartPage,
        cx: &mut Context<Self>,
    ) {
        let next = BrowserUiState {
            start_page,
            ..self.ui_state.browser.clone()
        };
        self.apply_browser_preferences(next, cx);
    }

    pub(in crate::app) fn set_browser_start_page_url(
        &mut self,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let next = BrowserUiState {
            start_page_url: value,
            ..self.ui_state.browser.clone()
        };
        self.apply_browser_preferences(next, cx);
    }

    pub(in crate::app) fn set_browser_search_engine(
        &mut self,
        search_engine: BrowserSearchEngine,
        cx: &mut Context<Self>,
    ) {
        let next = BrowserUiState {
            search_engine,
            ..self.ui_state.browser.clone()
        };
        self.apply_browser_preferences(next, cx);
    }

    pub(in crate::app) fn set_browser_search_engine_url(
        &mut self,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let next = BrowserUiState {
            search_engine_url: value,
            ..self.ui_state.browser.clone()
        };
        self.apply_browser_preferences(next, cx);
    }

    /// Stores whether the panel lets a page download a file.
    pub(crate) fn set_browser_downloads_enabled(
        &mut self,
        downloads_enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let next = BrowserUiState {
            downloads_enabled,
            ..self.ui_state.browser.clone()
        };
        self.apply_browser_preferences(next, cx);
    }

    /// Stores the panel's HD toggle.
    ///
    /// The panel already restarted its own encoder; going through the same
    /// apply path keeps the settings card and the panel from disagreeing about
    /// what the mode is.
    pub(crate) fn set_browser_capture_quality(
        &mut self,
        capture_quality: BrowserCaptureQuality,
        cx: &mut Context<Self>,
    ) {
        let next = BrowserUiState {
            capture_quality,
            ..self.ui_state.browser.clone()
        };
        self.apply_browser_preferences(next, cx);
    }

    /// Whether the browser panel is served by a paired remote runtime.
    ///
    /// The settings card needs this to say that a display choice has nothing to
    /// configure on the machine the page actually runs on.
    pub(crate) fn browser_panel_is_degraded(&self, cx: &App) -> bool {
        self.code_workbench
            .read_with(cx, |workbench, _| workbench.browser_panel_is_degraded())
    }

    // ------------------------------------------------------------ computer use

    /// Stores a phone preference and pushes it where it takes effect.
    ///
    /// The Relay switch is a runtime decision, so it is applied immediately
    /// rather than at the next panel: a reader who turns live preview off
    /// expects the next frame to be refused, not the next session.
    pub(in crate::app) fn set_phone_preferences(
        &mut self,
        next: PhoneUiState,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.phone = next;
        let allow_relay = self.ui_state.phone.live_preview_route.allows_relay();
        if let Some(runtime) = self.local_authority() {
            runtime.set_relay_live_preview(allow_relay);
        } else if let Some(backend) = self.backend.clone()
            && backend
                .capabilities()
                .phone
                .supports(vibex_backend::BackendOperation::PhoneControl)
        {
            let phone = backend.phone().clone();
            gpui_tokio::Tokio::handle(cx).spawn(async move {
                let _ = phone
                    .set_phone_relay_live_preview(vibex_backend::MutationRequest::new(allow_relay))
                    .await;
            });
        }
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn computer_settings(&self) -> ComputerUiState {
        self.ui_state.computer
    }

    pub(in crate::app) fn computer_status(&self) -> ComputerSettingsStatus {
        self.computer_status.clone().unwrap_or_default()
    }

    pub(in crate::app) fn computer_driver_state_from_wire(
        state: vibex_core::ComputerDriverState,
    ) -> DriverState {
        match state {
            vibex_core::ComputerDriverState::Unknown => DriverState::Unknown,
            vibex_core::ComputerDriverState::Installed {
                path,
                version,
                responsive,
            } => DriverState::Installed {
                path: PathBuf::from(path),
                version,
                responsive,
            },
            vibex_core::ComputerDriverState::Missing => DriverState::Missing,
            vibex_core::ComputerDriverState::Installing => DriverState::Installing,
            vibex_core::ComputerDriverState::InstallFailed { detail } => {
                DriverState::InstallFailed { detail }
            }
        }
    }

    pub(in crate::app) fn remote_driver_update_info(
        driver: &DriverState,
        latest_version: Option<String>,
    ) -> Option<vibex_computer::driver::DriverUpdateInfo> {
        let latest = latest_version?;
        let current_version = match driver {
            DriverState::Installed { version, .. } => version.clone(),
            _ => None,
        };
        let update_available = match (
            current_version
                .as_deref()
                .and_then(vibex_computer::parse_version_triple),
            vibex_computer::parse_version_triple(&latest),
        ) {
            (Some(cur), Some(lat)) => lat > cur,
            _ => false,
        };
        Some(vibex_computer::driver::DriverUpdateInfo {
            current_version,
            latest_version: Some(latest),
            update_available,
            release_notes_url: None,
        })
    }

    /// Pushes the stored decisions into the runtime and refreshes the page.
    ///
    /// Every settings change goes through here, which is what makes the switch
    /// a live action instead of a value that only takes effect after a restart.
    pub(in crate::app) fn apply_computer_settings(&mut self, cx: &mut Context<Self>) {
        let settings = self.computer_settings();
        let local_runtime = self.computer_runtime.clone();
        let remote_computer = if local_runtime.is_none() {
            self.backend
                .as_ref()
                .filter(|b| {
                    b.capabilities()
                        .computer
                        .supports(vibex_backend::BackendOperation::ComputerControl)
                })
                .map(|b| b.computer().clone())
        } else {
            None
        };
        if local_runtime.is_none() && remote_computer.is_none() {
            return;
        }
        let handle = self
            .computer_tokio
            .clone()
            .unwrap_or_else(|| gpui_tokio::Tokio::handle(cx));
        self.computer_status = Some(ComputerSettingsStatus {
            busy: true,
            note: Some(
                locale::text("Applying the setting…", "正在应用设置…", "正在套用設定…").to_string(),
            ),
            ..self.computer_status()
        });
        let entity = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let outcome = if let Some(runtime) = local_runtime {
                handle
                    .spawn(async move {
                        let runtime_settings = vibex_computer::service::ComputerRuntimeSettings {
                            enabled: settings.enabled,
                            approval_policy: settings.approval_policy,
                            allow_self_target: settings.allow_self_target,
                            call_timeout_ms: settings.call_timeout_ms,
                            wayland_opt_in: settings.wayland_opt_in,
                            virtual_desktop: settings.virtual_desktop,
                        };
                        let applied = runtime
                            .apply_settings(runtime_settings, settings.enabled)
                            .await;
                        // Applying resolved the Wayland decision and cached the
                        // measurement it made it from, so this is the same
                        // number the helper was started with.
                        let wayland = runtime.detect_wayland_windows().await;
                        let driver = runtime.detect_driver().await;
                        let driver_rollback = runtime.driver_rollback_target().await;
                        let driver_update = if driver.is_installed() {
                            runtime.check_driver_update(false).await
                        } else {
                            None
                        };
                        let availability = runtime.availability().await;
                        Some((
                            applied,
                            driver,
                            driver_update,
                            driver_rollback,
                            availability,
                            wayland,
                        ))
                    })
                    .await
                    .ok()
                    .flatten()
            } else if let Some(computer) = remote_computer {
                handle
                    .spawn(async move {
                        let wire = vibex_core::ComputerRuntimeSettingsWire {
                            enabled: settings.enabled,
                            approval_policy: settings.approval_policy,
                            allow_self_target: settings.allow_self_target,
                            call_timeout_ms: settings.call_timeout_ms,
                            wayland_opt_in: settings.wayland_opt_in,
                            virtual_desktop: settings.virtual_desktop,
                        };
                        let applied = computer
                            .apply_computer_settings(MutationRequest::new(wire))
                            .await
                            .map_err(|err| vibex_core::VibexError::process(err.code, err.message));
                        let driver = computer
                            .detect_computer_driver()
                            .await
                            .map(Self::computer_driver_state_from_wire)
                            .unwrap_or(DriverState::Unknown);
                        let driver_rollback = computer
                            .computer_driver_rollback_target()
                            .await
                            .ok()
                            .flatten();
                        let driver_update = if driver.is_installed() {
                            Self::remote_driver_update_info(
                                &driver,
                                computer.check_computer_driver_update().await.ok().flatten(),
                            )
                        } else {
                            None
                        };
                        let availability =
                            computer
                                .computer_availability()
                                .await
                                .unwrap_or_else(|err| {
                                    ComputerAvailability::unavailable(
                                        ComputerUnavailableReason::RemoteRuntimeUnsupported,
                                        Some(err.message),
                                    )
                                });
                        Some((
                            applied,
                            driver,
                            driver_update,
                            driver_rollback,
                            availability,
                            None,
                        ))
                    })
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };
            let (note, driver, driver_update, driver_rollback, availability, wayland) =
                match outcome {
                    Some((
                        Ok(()),
                        driver,
                        driver_update,
                        driver_rollback,
                        availability,
                        wayland,
                    )) => (
                        None,
                        driver,
                        driver_update,
                        driver_rollback,
                        Some(availability),
                        wayland,
                    ),
                    Some((
                        Err(error),
                        driver,
                        driver_update,
                        driver_rollback,
                        availability,
                        wayland,
                    )) => (
                        Some(format!("{}: {}", error.code, error.message)),
                        driver,
                        driver_update,
                        driver_rollback,
                        Some(availability),
                        wayland,
                    ),
                    None => (
                        Some(
                            locale::text(
                                "The runtime did not answer in time.",
                                "运行时没有及时响应。",
                                "執行時沒有及時回應。",
                            )
                            .to_string(),
                        ),
                        DriverState::Unknown,
                        None,
                        None,
                        None,
                        None,
                    ),
                };
            let _ = entity.update(cx, |this, cx| {
                this.computer_status = Some(ComputerSettingsStatus {
                    driver,
                    driver_update,
                    driver_rollback,
                    availability,
                    note,
                    wayland,
                    busy: false,
                });
                // The Config Center's per-Agent computer glyphs are gated on
                // this answer, so the cards have to learn it on the same frame
                // the settings page does.
                this.sync_agent_tool_state(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-probes the driver and the desktop without changing anything.
    pub(in crate::app) fn detect_computer_driver(&mut self, cx: &mut Context<Self>) {
        let local_runtime = self.computer_runtime.clone();
        let remote_computer = if local_runtime.is_none() {
            self.backend
                .as_ref()
                .filter(|b| {
                    b.capabilities()
                        .computer
                        .supports(vibex_backend::BackendOperation::ComputerRead)
                })
                .map(|b| b.computer().clone())
        } else {
            None
        };
        if local_runtime.is_none() && remote_computer.is_none() {
            return;
        }
        let handle = self
            .computer_tokio
            .clone()
            .unwrap_or_else(|| gpui_tokio::Tokio::handle(cx));
        self.computer_status = Some(ComputerSettingsStatus {
            busy: true,
            ..self.computer_status()
        });
        let entity = cx.entity().downgrade();
        self.computer_driver_task = Some(cx.spawn(async move |_, cx| {
            let (driver, driver_update, driver_rollback, availability, wayland) =
                if let Some(runtime) = local_runtime {
                    handle
                        .spawn(async move {
                            // Check again means "look at the desktop now": the cached
                            // Wayland measurement goes first, so a window opened since
                            // the last look can change the answer.
                            runtime.forget_wayland_detection().await;
                            let driver = runtime.detect_driver().await;
                            let driver_rollback = runtime.driver_rollback_target().await;
                            let driver_update = if driver.is_installed() {
                                runtime.check_driver_update(true).await
                            } else {
                                None
                            };
                            let wayland = runtime.detect_wayland_windows().await;
                            let availability = runtime.availability().await;
                            (
                                driver,
                                driver_update,
                                driver_rollback,
                                availability,
                                wayland,
                            )
                        })
                        .await
                        .unwrap_or((
                            DriverState::Unknown,
                            None,
                            None,
                            ComputerAvailability::unavailable(
                                ComputerUnavailableReason::EngineMissing,
                                Some("the runtime did not answer".to_string()),
                            ),
                            None,
                        ))
                } else if let Some(computer) = remote_computer {
                    handle
                        .spawn(async move {
                            let driver = computer
                                .detect_computer_driver()
                                .await
                                .map(Self::computer_driver_state_from_wire)
                                .unwrap_or(DriverState::Unknown);
                            let driver_rollback = computer
                                .computer_driver_rollback_target()
                                .await
                                .ok()
                                .flatten();
                            let driver_update = if driver.is_installed() {
                                Self::remote_driver_update_info(
                                    &driver,
                                    computer.check_computer_driver_update().await.ok().flatten(),
                                )
                            } else {
                                None
                            };
                            let availability = computer
                                .computer_availability()
                                .await
                                .unwrap_or_else(|err| {
                                    ComputerAvailability::unavailable(
                                        ComputerUnavailableReason::RemoteRuntimeUnsupported,
                                        Some(err.message),
                                    )
                                });
                            (driver, driver_update, driver_rollback, availability, None)
                        })
                        .await
                        .unwrap_or((
                            DriverState::Unknown,
                            None,
                            None,
                            ComputerAvailability::unavailable(
                                ComputerUnavailableReason::RemoteRuntimeUnsupported,
                                Some("the remote runtime did not answer".to_string()),
                            ),
                            None,
                        ))
                } else {
                    return;
                };
            let note = match &driver {
                DriverState::Installed { path, .. } => Some(format!(
                    "{} {}.",
                    locale::text("Driver found at", "驱动位于", "驅動位於"),
                    path.display()
                )),
                DriverState::Missing => Some(
                    locale::text(
                        "No driver was found. Press Install, then check again.",
                        "没有找到驱动。请先安装，然后重新检测。",
                        "沒有找到驅動。請先安裝，然後重新偵測。",
                    )
                    .to_string(),
                ),
                DriverState::InstallFailed { detail } => Some(format!(
                    "{} {detail}",
                    locale::text(
                        "The last install failed:",
                        "上次安装失败：",
                        "上次安裝失敗："
                    )
                )),
                _ => None,
            };
            let _ = entity.update(cx, |this, cx| {
                this.computer_status = Some(ComputerSettingsStatus {
                    driver,
                    driver_update,
                    driver_rollback,
                    availability: Some(availability),
                    note,
                    wayland,
                    busy: false,
                });
                // The Config Center's per-Agent computer glyphs are gated on
                // this answer, so the cards have to learn it on the same frame
                // the settings page does.
                this.sync_agent_tool_state(cx);
                cx.notify();
            });
        }));
    }

    /// Runs the verified pinned platform installer, because the user asked for it.
    pub(in crate::app) fn install_computer_driver(&mut self, cx: &mut Context<Self>) {
        self.run_computer_driver_action(ComputerDriverAction::InstallPinned, cx);
    }

    /// Installs or switches to Vibex's verified pinned `cua-driver` release.
    pub(in crate::app) fn install_pinned_computer_driver(&mut self, cx: &mut Context<Self>) {
        self.run_computer_driver_action(ComputerDriverAction::InstallPinned, cx);
    }

    /// Upgrades an already-installed `cua-driver` to the latest release.
    pub(in crate::app) fn upgrade_computer_driver(&mut self, cx: &mut Context<Self>) {
        self.run_computer_driver_action(ComputerDriverAction::UpgradeLatest, cx);
    }

    /// Rolls back `cua-driver` to Vibex's verified pinned release (or the
    /// recorded pre-upgrade release).
    pub(in crate::app) fn rollback_computer_driver(&mut self, cx: &mut Context<Self>) {
        self.run_computer_driver_action(ComputerDriverAction::Rollback, cx);
    }

    pub(in crate::app) fn run_computer_driver_action(
        &mut self,
        action: ComputerDriverAction,
        cx: &mut Context<Self>,
    ) {
        let local_runtime = self.computer_runtime.clone();
        let remote_computer = if local_runtime.is_none() {
            self.backend
                .as_ref()
                .filter(|b| {
                    b.capabilities()
                        .computer
                        .supports(vibex_backend::BackendOperation::ComputerControl)
                })
                .map(|b| b.computer().clone())
        } else {
            None
        };
        if local_runtime.is_none() && remote_computer.is_none() {
            return;
        }
        let handle = self
            .computer_tokio
            .clone()
            .unwrap_or_else(|| gpui_tokio::Tokio::handle(cx));
        self.computer_status = Some(ComputerSettingsStatus {
            busy: true,
            note: Some(
                match action {
                    ComputerDriverAction::UpgradeLatest => locale::text(
                        "Updating the desktop driver. This can take a few minutes.",
                        "正在更新桌面驱动，可能需要几分钟。",
                        "正在更新桌面驅動，可能需要幾分鐘。",
                    ),
                    ComputerDriverAction::Rollback => locale::text(
                        "Rolling back the desktop driver. This can take a few minutes.",
                        "正在回滚桌面驱动，可能需要几分钟。",
                        "正在回滾桌面驅動，可能需要幾分鐘。",
                    ),
                    ComputerDriverAction::InstallPinned => locale::text(
                        "Installing the pinned desktop driver. This can take a few minutes.",
                        "正在安装锁定版本的桌面驱动，可能需要几分钟。",
                        "正在安裝鎖定版本的桌面驅動，可能需要幾分鐘。",
                    ),
                }
                .to_string(),
            ),
            ..self.computer_status()
        });
        let entity = cx.entity().downgrade();
        self.computer_driver_task = Some(cx.spawn(async move |_, cx| {
            let (driver, driver_update, driver_rollback, availability, wayland) =
                if let Some(runtime) = local_runtime {
                    handle
                        .spawn(async move {
                            let driver = match action {
                                ComputerDriverAction::InstallPinned => {
                                    runtime.install_driver().await
                                }
                                ComputerDriverAction::UpgradeLatest => {
                                    runtime.upgrade_driver().await
                                }
                                ComputerDriverAction::Rollback => runtime.rollback_driver().await,
                            };
                            // A fresh driver is a fresh look at the desktop.
                            runtime.forget_wayland_detection().await;
                            let driver_rollback = runtime.driver_rollback_target().await;
                            let driver_update = if driver.is_installed() {
                                runtime.check_driver_update(true).await
                            } else {
                                None
                            };
                            let wayland = runtime.detect_wayland_windows().await;
                            let availability = runtime.availability().await;
                            (
                                driver,
                                driver_update,
                                driver_rollback,
                                availability,
                                wayland,
                            )
                        })
                        .await
                        .unwrap_or((
                            DriverState::Unknown,
                            None,
                            None,
                            ComputerAvailability::unavailable(
                                ComputerUnavailableReason::EngineMissing,
                                Some("the runtime did not answer".to_string()),
                            ),
                            None,
                        ))
                } else if let Some(computer) = remote_computer {
                    handle
                        .spawn(async move {
                            let driver = match action {
                                ComputerDriverAction::InstallPinned => {
                                    computer
                                        .install_computer_driver(MutationRequest::new(()))
                                        .await
                                }
                                ComputerDriverAction::UpgradeLatest => {
                                    computer
                                        .upgrade_computer_driver(MutationRequest::new(()))
                                        .await
                                }
                                ComputerDriverAction::Rollback => {
                                    computer
                                        .rollback_computer_driver(MutationRequest::new(()))
                                        .await
                                }
                            }
                            .map(Self::computer_driver_state_from_wire)
                            .unwrap_or_else(|err| {
                                DriverState::InstallFailed {
                                    detail: err.message,
                                }
                            });
                            let driver_rollback = computer
                                .computer_driver_rollback_target()
                                .await
                                .ok()
                                .flatten();
                            let driver_update = if driver.is_installed() {
                                Self::remote_driver_update_info(
                                    &driver,
                                    computer.check_computer_driver_update().await.ok().flatten(),
                                )
                            } else {
                                None
                            };
                            let availability = computer
                                .computer_availability()
                                .await
                                .unwrap_or_else(|err| {
                                    ComputerAvailability::unavailable(
                                        ComputerUnavailableReason::RemoteRuntimeUnsupported,
                                        Some(err.message),
                                    )
                                });
                            (driver, driver_update, driver_rollback, availability, None)
                        })
                        .await
                        .unwrap_or((
                            DriverState::Unknown,
                            None,
                            None,
                            ComputerAvailability::unavailable(
                                ComputerUnavailableReason::RemoteRuntimeUnsupported,
                                Some("the remote runtime did not answer".to_string()),
                            ),
                            None,
                        ))
                } else {
                    return;
                };
            let note = match &driver {
                DriverState::Installed {
                    path,
                    version,
                    responsive: true,
                } => Some(match version {
                    Some(version) => format!(
                        "{} {version} — {}",
                        match action {
                            ComputerDriverAction::UpgradeLatest => {
                                locale::text("Updated to", "已更新到", "已更新至")
                            }
                            ComputerDriverAction::Rollback => {
                                locale::text("Rolled back to", "已回滚到", "已回滾至")
                            }
                            ComputerDriverAction::InstallPinned => {
                                locale::text("Installed", "已安装", "已安裝")
                            }
                        },
                        path.display()
                    ),
                    None => format!(
                        "{} — {}",
                        match action {
                            ComputerDriverAction::UpgradeLatest => {
                                locale::text("Updated", "已更新", "已更新")
                            }
                            ComputerDriverAction::Rollback => {
                                locale::text("Rolled back", "已回滚", "已回滾")
                            }
                            ComputerDriverAction::InstallPinned => {
                                locale::text("Installed", "已安装", "已安裝")
                            }
                        },
                        path.display()
                    ),
                }),
                DriverState::InstallFailed { detail } => Some(format!(
                    "{} {detail}",
                    match action {
                        ComputerDriverAction::UpgradeLatest => {
                            locale::text("The update failed:", "更新失败：", "更新失敗：")
                        }
                        ComputerDriverAction::Rollback => {
                            locale::text("The rollback failed:", "回滚失败：", "回滾失敗：")
                        }
                        ComputerDriverAction::InstallPinned => {
                            locale::text("The install failed:", "安装失败：", "安裝失敗：")
                        }
                    }
                )),
                DriverState::Installing => Some(
                    match action {
                        ComputerDriverAction::UpgradeLatest => locale::text(
                            "The update is still running.",
                            "更新仍在进行。",
                            "更新仍在進行。",
                        ),
                        ComputerDriverAction::Rollback => locale::text(
                            "The rollback is still running.",
                            "回滚仍在进行。",
                            "回滾仍在進行。",
                        ),
                        ComputerDriverAction::InstallPinned => locale::text(
                            "The install is still running.",
                            "安装仍在进行。",
                            "安裝仍在進行。",
                        ),
                    }
                    .to_string(),
                ),
                _ => Some(
                    locale::text(
                        "The installer finished but no driver was found.",
                        "安装脚本结束了，但没有找到驱动。",
                        "安裝腳本結束了，但沒有找到驅動。",
                    )
                    .to_string(),
                ),
            };
            let _ = entity.update(cx, |this, cx| {
                this.computer_status = Some(ComputerSettingsStatus {
                    driver,
                    driver_update,
                    driver_rollback,
                    availability: Some(availability),
                    note,
                    wayland,
                    busy: false,
                });
                // The Config Center's per-Agent computer glyphs are gated on
                // this answer, so the cards have to learn it on the same frame
                // the settings page does.
                this.sync_agent_tool_state(cx);
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn set_computer_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.ui_state.computer.enabled = enabled;
        self.queue_ui_state();
        self.apply_computer_settings(cx);
    }

    pub(in crate::app) fn set_computer_approval_policy(
        &mut self,
        policy: vibex_core::ComputerApprovalPolicy,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.computer.approval_policy = policy;
        self.queue_ui_state();
        self.apply_computer_settings(cx);
    }

    /// Stores whether the panel may open by itself when an Agent starts.
    ///
    /// The preference is read at the moment of the event, so this needs no
    /// round trip to the runtime: it decides whether this shell opens a
    /// window, and the runtime has no say in that.
    pub(in crate::app) fn set_computer_auto_open_panel(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.computer.auto_open_panel = enabled;
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_computer_auto_open_panel_in_saygo(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.computer.auto_open_panel_in_saygo = enabled;
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_computer_allow_self_target(
        &mut self,
        allowed: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.computer.allow_self_target = allowed;
        self.queue_ui_state();
        self.apply_computer_settings(cx);
    }

    pub(in crate::app) fn set_computer_call_timeout(
        &mut self,
        timeout_ms: u64,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.computer.call_timeout_ms = timeout_ms;
        self.ui_state.computer.normalize();
        self.queue_ui_state();
        self.apply_computer_settings(cx);
    }

    /// Stores the Wayland backend decision.
    ///
    /// `None` is the automatic answer: the runtime measures the session and
    /// turns the experimental backend on exactly when it reveals native
    /// Wayland windows the driver cannot otherwise see.
    pub(in crate::app) fn set_computer_wayland_opt_in(
        &mut self,
        value: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.computer.wayland_opt_in = value;
        self.queue_ui_state();
        self.apply_computer_settings(cx);
    }

    pub(in crate::app) fn set_computer_virtual_desktop(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.computer.virtual_desktop = enabled;
        self.queue_ui_state();
        self.apply_computer_settings(cx);
    }

    pub(in crate::app) fn set_computer_driver_pinned(
        &mut self,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.computer.driver_pinned = pinned;
        self.queue_ui_state();
        cx.notify();
    }

    // ------------------------------------------------- Agent tool panels

    /// Whether computer use is running well enough for a per-Agent switch to
    /// mean anything.
    ///
    /// The Config Center's computer glyph is off until this is true, and its
    /// click opens Settings rather than flipping: the runtime-wide switch and
    /// the installed driver are what gate the feature, so a per-Agent "on"
    /// before them would promise a capability that cannot arrive.
    pub(in crate::app) fn computer_tools_ready(&self) -> bool {
        matches!(
            computer_readiness(
                self.computer_runtime.is_some(),
                &self.computer_status().driver,
                self.computer_status().availability.as_ref(),
                self.computer_settings().enabled,
            ),
            ComputerReadiness::Ready { .. }
        )
    }

    /// Pushes the persisted per-Agent tool answers into the Config Center.
    pub(in crate::app) fn sync_agent_tool_state(&mut self, cx: &mut Context<Self>) {
        let tools = self.ui_state.agent_tools.clone();
        let ready = self.computer_tools_ready();
        self.management_view.update(cx, |management, cx| {
            management.set_agent_tools(tools, ready, cx)
        });
    }

    /// Stores one Agent's answer for one built-in tool panel.
    ///
    /// The local runtime learns the answer immediately; a session that is
    /// already running keeps the tools it started with, which is the same rule
    /// every other launch input follows.
    pub(in crate::app) fn set_agent_tool_enabled(
        &mut self,
        agent_id: String,
        tool: AgentBuiltinTool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state
            .agent_tools
            .set_enabled(&agent_id, tool, enabled);
        if let Some(runtime) = self.local_authority() {
            self.queue_ui_state();
            runtime
                .agent()
                .manager()
                .set_agent_tool_enabled(&agent_id, tool, enabled);
        } else if let Some(backend) = self.backend.clone()
            && let Ok(parsed_agent) = AgentId::parse(agent_id.clone())
        {
            let authority_generation = self.authority_generation;
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend
                    .agent()
                    .set_agent_tool_enabled(vibex_backend::MutationRequest::new(
                        vibex_core::AgentToolPreferenceUpdateRequest {
                            agent_id: parsed_agent,
                            tool,
                            enabled,
                        },
                    ))
                    .await
            });
            cx.spawn(async move |entity, cx| {
                if let Ok(Ok(preferences)) = runner.await {
                    let _ = entity.update(cx, |this, cx| {
                        if this.authority_generation != authority_generation {
                            return;
                        }
                        this.ui_state.agent_tools = preferences;
                        this.sync_agent_tool_state(cx);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        self.sync_agent_tool_state(cx);
        cx.notify();
    }

    // ------------------------------------------------- session tool draft

    /// What one built-in panel resolves to for the draft's Agent right now.
    ///
    /// The switches always show the resolved answer rather than "unset", so
    /// the state on screen is the state the session will be created with. The
    /// header text — not the switch — is what says whether the answer is
    /// inherited or overridden.
    pub(in crate::app) fn new_session_tool_enabled(&self, tool: AgentBuiltinTool) -> bool {
        let agent_id = self
            .new_session_agent_id
            .as_ref()
            .map(|agent_id| agent_id.as_str().to_string())
            .unwrap_or_default();
        self.new_session_tools
            .resolve(&self.ui_state.agent_tools, &agent_id)
            .contains(&tool)
    }

    /// Records one panel's answer for this draft.
    ///
    /// A switch turned back to the Agent's current value is still an explicit
    /// answer: the reader said "on", and a later edit to the card must not
    /// silently flip it. Only [`Self::reset_new_session_tools`] returns to
    /// following the card.
    pub(in crate::app) fn set_new_session_tool(
        &mut self,
        tool: AgentBuiltinTool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        self.new_session_tools.set(
            tool,
            if enabled {
                SessionToolChoice::On
            } else {
                SessionToolChoice::Off
            },
        );
        cx.notify();
    }

    /// Returns both panels to following the Agent again.
    pub(in crate::app) fn reset_new_session_tools(&mut self, cx: &mut Context<Self>) {
        if self.agent_action_pending || self.new_session_tools.is_inherit() {
            return;
        }
        self.new_session_tools = SessionToolSettings::default();
        cx.notify();
    }

    /// What a panel's switch can do for the selected Agent, and why not.
    ///
    /// The delivery tables answer "can this Agent receive the panel at all";
    /// computer use additionally needs the runtime-side driver, exactly as the
    /// Config Center's glyph does. An Agent that carries its own feature is
    /// reported as unavailable here because Vibex will not write its key.
    pub(in crate::app) fn new_session_tool_availability(
        &self,
        tool: AgentBuiltinTool,
    ) -> SessionToolAvailability {
        let Some(agent_id) = self.new_session_agent_id.as_ref() else {
            return SessionToolAvailability::Unavailable(locale::text(
                "Choose an Agent first",
                "请先选择 Agent",
                "請先選擇 Agent",
            ));
        };
        // The panel follows the transport the draft will be created with: a
        // native terminal receives its servers through its CLI's own MCP input,
        // which not every Agent has, so the switch must not offer a panel the
        // terminal session could never run with.
        let terminal = effective_new_session_transport(
            self.ui_state
                .session
                .remembered_new_session_transport(Some(agent_id)),
            Some(agent_id),
        )
        .is_terminal();
        self.tool_availability_for(agent_id.as_str(), tool, terminal)
    }

    /// Whether one panel can reach one Agent at all, and the reason when it
    /// cannot.
    ///
    /// The new-session toggles and a session's read-only surfaces both ask
    /// here, so the two can never disagree about an Agent that carries its own
    /// computer use or cannot receive MCP servers. `terminal` selects the
    /// native-terminal delivery table instead of the ACP one: the same Agent
    /// can take a panel over ACP and still have no input for it in its own CLI.
    pub(in crate::app) fn tool_availability_for(
        &self,
        agent_id: &str,
        tool: AgentBuiltinTool,
        terminal: bool,
    ) -> SessionToolAvailability {
        if terminal && let Some(reason) = terminal_tool_unavailable_reason(agent_id, tool) {
            return SessionToolAvailability::Unavailable(reason);
        }
        match tool {
            AgentBuiltinTool::Browser => {
                if vibex_desktop_runtime::BrowserRuntime::delivery_for(agent_id)
                    == vibex_core::BrowserToolDelivery::Unavailable
                {
                    SessionToolAvailability::Unavailable(locale::text(
                        "This Agent cannot receive browser tools",
                        "该 Agent 无法接收浏览器工具",
                        "該 Agent 無法接收瀏覽器工具",
                    ))
                } else {
                    SessionToolAvailability::Available
                }
            }
            AgentBuiltinTool::Computer => {
                match vibex_desktop_runtime::ComputerRuntime::use_delivery_for(agent_id) {
                    vibex_core::ComputerUseDelivery::NativeAgentFeature => {
                        SessionToolAvailability::Unavailable(locale::text(
                            "This Agent has its own computer use; Vibex does not control it",
                            "该 Agent 自带电脑操作，Vibex 不会改写它的配置",
                            "該 Agent 自帶電腦操作，Vibex 不會改寫它的設定",
                        ))
                    }
                    vibex_core::ComputerUseDelivery::Unavailable => {
                        SessionToolAvailability::Unavailable(locale::text(
                            "This Agent cannot receive computer use",
                            "该 Agent 无法接收电脑操作",
                            "該 Agent 無法接收電腦操作",
                        ))
                    }
                    vibex_core::ComputerUseDelivery::McpTool
                    | vibex_core::ComputerUseDelivery::CliSkill => {
                        if self.computer_tools_ready() {
                            SessionToolAvailability::Available
                        } else {
                            SessionToolAvailability::Unavailable(locale::text(
                                "Computer use is not set up. Enable it in Settings first",
                                "电脑操作尚未启用，请先在设置中启用",
                                "電腦操作尚未啟用，請先在設定中啟用",
                            ))
                        }
                    }
                }
            }
            AgentBuiltinTool::Phone => {
                if vibex_desktop_runtime::BrowserRuntime::delivery_for(agent_id)
                    == vibex_core::BrowserToolDelivery::Unavailable
                {
                    SessionToolAvailability::Unavailable(locale::text(
                        "This Agent cannot receive phone control tools",
                        "该 Agent 无法接收手机控制工具",
                        "該 Agent 無法接收手機控制工具",
                    ))
                } else {
                    SessionToolAvailability::Available
                }
            }
        }
    }

    /// One capability toggle: just its icon, lit while the panel is on.
    ///
    /// Icon-only keeps the row as quiet as the workspace pickers beside it,
    /// and "lit means on" is the whole state model: the resolved answer is
    /// what the icon paints, so the draft can never show a panel the created
    /// session would not run with.
    pub(in crate::app) fn render_session_tool_toggle(
        &self,
        tool: AgentBuiltinTool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let unavailable = self.new_session_tool_availability(tool);
        let enabled = self.new_session_tool_enabled(tool);
        let overridden = !matches!(
            self.new_session_tools.choice(tool),
            SessionToolChoice::Inherit
        );
        let (icon, label) = match tool {
            AgentBuiltinTool::Browser => (
                "icons/vibex/globe.svg",
                locale::text("Browser tools", "浏览器工具", "瀏覽器工具"),
            ),
            AgentBuiltinTool::Computer => (
                "icons/vibex/monitor.svg",
                locale::text("Computer use", "电脑操作", "電腦操作"),
            ),
            AgentBuiltinTool::Phone => (
                "icons/vibex/smartphone.svg",
                locale::text("Phone control", "手机控制", "手機控制"),
            ),
        };
        let disabled = self.agent_action_pending
            || matches!(unavailable, SessionToolAvailability::Unavailable(_));
        let tooltip = match &unavailable {
            SessionToolAvailability::Unavailable(reason) => (*reason).to_string(),
            SessionToolAvailability::Available => {
                let state = if enabled {
                    locale::text("on", "已开启", "已開啟")
                } else {
                    locale::text("off", "未开启", "未開啟")
                };
                let source = if overridden {
                    locale::text("this session", "本会话", "本次會話")
                } else {
                    locale::text("Agent default", "跟随 Agent", "跟隨 Agent")
                };
                format!("{label} · {state} · {source}")
            }
        };
        let glyph = if matches!(unavailable, SessionToolAvailability::Unavailable(_)) {
            cx.theme().muted_foreground.opacity(0.40)
        } else if enabled {
            cx.theme().success
        } else {
            cx.theme().muted_foreground
        };
        let button = Button::new(SharedString::from(format!(
            "new-session-tool-{}",
            tool.as_str()
        )))
        .xsmall()
        .ghost()
        .compact()
        .size(px(28.0))
        .rounded(px(6.0))
        .disabled(disabled)
        .tooltip(SharedString::from(tooltip))
        .child(Icon::default().path(icon).size(px(16.0)).text_color(glyph))
        .when(enabled && !disabled, |this| {
            this.bg(cx.theme().success.opacity(0.10))
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            let next = !this.new_session_tool_enabled(tool);
            this.set_new_session_tool(tool, next, cx);
        }));
        div()
            .relative()
            .flex_none()
            .child(button)
            // A dot marks the draft as departing from the Agent card; the
            // icon alone cannot say "this is an override" versus "this is the
            // default that happens to be on".
            .when(overridden, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(1.0))
                        .right(px(1.0))
                        .size(px(4.0))
                        .rounded_full()
                        .bg(cx.theme().success),
                )
            })
            .into_any_element()
    }

    /// Both capability toggles, and a way back to the Agent's defaults.
    ///
    /// This rides the new-session page's bottom row beside the workspace and
    /// location menus: they are all "where and how this session runs", and the
    /// prompt area stays reserved for what the reader is asking for.
    pub(in crate::app) fn render_new_session_tool_toggles(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let overridden = !self.new_session_tools.is_inherit();
        h_flex()
            .id("new-session-tool-toggles")
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .child(self.render_session_tool_toggle(AgentBuiltinTool::Browser, cx))
            .child(self.render_session_tool_toggle(AgentBuiltinTool::Computer, cx))
            .child(self.render_session_tool_toggle(AgentBuiltinTool::Phone, cx))
            .when(overridden, |this| {
                this.child(
                    Button::new("new-session-tools-reset")
                        .xsmall()
                        .ghost()
                        .compact()
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .icon(
                            Icon::default()
                                .path("icons/vibex/rotate-ccw.svg")
                                .size(px(13.0))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .tooltip(locale::text(
                            "Follow the Agent settings again",
                            "两项都恢复为跟随 Agent 配置",
                            "兩項都還原為跟隨 Agent 設定",
                        ))
                        .disabled(self.agent_action_pending)
                        .on_click(cx.listener(|this, _, _, cx| this.reset_new_session_tools(cx))),
                )
            })
            .into_any_element()
    }

    /// Applies every persisted per-Agent tool answer to the local runtime.
    ///
    /// Called when an authority is installed, so a restart keeps the answers
    /// the Config Center is rendering rather than starting from "everything
    /// on". A remote seat has no local manager to tell; its cards still render
    /// and persist the answers.
    pub(in crate::app) fn apply_agent_tool_preferences(&mut self, cx: &mut Context<Self>) {
        let preferences: AgentToolPreferences = self.ui_state.agent_tools.clone();
        if let Some(runtime) = self.local_authority() {
            runtime
                .agent()
                .manager()
                .replace_agent_tool_preferences(preferences);
        }
        self.sync_agent_tool_state(cx);
    }

    /// Opens Settings on the computer-use page.
    ///
    /// This is what an Agent card's computer glyph does while the feature is
    /// not set up: the switch and the driver install live on that page, and
    /// sending the reader there is the only click that can change the answer.
    pub(in crate::app) fn open_computer_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Opening is a no-op when the dialog is already up; switching the
        // section below still moves an already-open dialog to the right page.
        self.open_settings(window, cx);
        self.settings_view.update(cx, |settings, cx| {
            settings.activate_settings_section(SettingsSection::Computer, cx);
            settings.shortcut_note = None;
            cx.notify();
        });
        cx.notify();
    }

    /// Opens Settings on the archived-sessions page.
    ///
    /// Archiving is only useful when the reader can find what they archived, so
    /// the sidebar's own More menu carries the shortcut to the one page that
    /// lists them.
    pub(in crate::app) fn open_archived_sessions_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(window, cx);
        self.settings_view.update(cx, |settings, cx| {
            settings.activate_settings_section(SettingsSection::Archived, cx);
            settings.shortcut_note = None;
            cx.notify();
        });
        cx.notify();
    }

    /// Stores browser preferences and applies them to the panel that is open.
    ///
    /// Resolved here rather than in the panel: the workbench owns the settings,
    /// and a custom value that cannot be used has to fall back to the preset
    /// the panel is actually using instead of reaching a tab as an empty
    /// address.
    pub(in crate::app) fn apply_browser_preferences(
        &mut self,
        mut preferences: BrowserUiState,
        cx: &mut Context<Self>,
    ) {
        preferences.normalize();
        self.ui_state.browser = preferences;
        let browser = self.ui_state.browser.clone();
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_browser_preferences(browser, cx)
        });
        self.queue_ui_state();
        cx.notify();
    }

    /// Stores the Utility / Helper AI preferences for the active authority
    /// (local runtime or currently connected remote instance).
    pub(in crate::app) fn set_helper_ai(
        &mut self,
        mut preferences: HelperAiUiState,
        cx: &mut Context<Self>,
    ) {
        preferences.normalize();
        if let Some(client) = self.remote_client.as_ref() {
            self.ui_state
                .helper_ai_by_authority
                .insert(client.runtime_id.clone(), preferences);
        } else {
            self.ui_state.helper_ai = preferences;
        }
        self.queue_ui_state();
        cx.notify();
    }

    /// Whether the active runtime (local or remote) supports Helper AI calls.
    pub(crate) fn helper_ai_supported(&self) -> bool {
        self.remote_client.is_none()
            || self.backend.as_ref().is_some_and(|backend| {
                backend
                    .capabilities()
                    .management
                    .supports(vibex_backend::BackendOperation::ManagementHelperAi)
            })
    }

    /// The Utility / Helper AI preferences for the active runtime authority.
    pub(crate) fn helper_ai_preferences(&self) -> &HelperAiUiState {
        static DEFAULT_HELPER_AI: std::sync::OnceLock<HelperAiUiState> = std::sync::OnceLock::new();
        if let Some(client) = self.remote_client.as_ref() {
            self.ui_state
                .helper_ai_by_authority
                .get(&client.runtime_id)
                .unwrap_or_else(|| DEFAULT_HELPER_AI.get_or_init(HelperAiUiState::default))
        } else {
            &self.ui_state.helper_ai
        }
    }

    /// Opens Settings on the Helper AI page.
    pub(crate) fn open_helper_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_section(SettingsSection::HelperAi, window, cx);
    }

    pub(in crate::app) fn set_reduced_motion(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.ui_state.appearance.reduced_motion = enabled;
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_show_home_arena(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if !enabled {
            self.home_arena.update(cx, |arena, cx| arena.close(cx));
        }
        self.ui_state.appearance.show_home_arena = enabled;
        self.queue_ui_state();
        cx.notify();
    }

    /// Where the user's background image lives, when one is configured and the
    /// stored file is still on disk.
    ///
    /// The stored name is validated before the path is built, so a hand-edited
    /// state file cannot point the renderer outside the managed directory, and a
    /// file the reader deleted resolves to no image rather than to a broken one.
    pub(crate) fn background_image_path(&self) -> Option<std::path::PathBuf> {
        appearance_background::resolve(
            self.config.as_ref().map(|config| config.home_dir.as_path()),
            &self.ui_state.appearance.background_image,
        )
    }

    /// Resolves the effective wallpaper path and settings for the current
    /// appearance mode: a user-chosen personal wallpaper always takes
    /// precedence, otherwise falls back to the active Theme Pack v2 wallpaper.
    pub(in crate::app) fn effective_wallpaper(
        &self,
        is_dark: bool,
    ) -> Option<(
        std::path::PathBuf,
        vibex_desktop_model::BackgroundImageUiState,
    )> {
        if let Some(user_path) = appearance_background::resolve(
            self.config.as_ref().map(|config| config.home_dir.as_path()),
            &self.ui_state.appearance.background_image,
        ) {
            return Some((user_path, self.ui_state.appearance.background_image.clone()));
        }
        crate::plugin_theme_visuals::active_wallpaper(is_dark)
    }

    /// Returns `true` when either a personal background image or the active
    /// theme pack provides a wallpaper for the current light/dark appearance.
    pub(crate) fn has_effective_wallpaper(&self, cx: &App) -> bool {
        self.effective_wallpaper(cx.theme().is_dark()).is_some()
    }

    /// Synchronizes the OS window backdrop (`Blurred` vs opaque/transparent)
    /// against both the personal wallpaper and any active Theme Pack v2
    /// wallpaper.
    pub(crate) fn sync_workbench_window_backdrop(&self, window: &mut Window, cx: &App) {
        theme::apply_workbench_window_backdrop(
            &self.ui_state.appearance,
            self.has_effective_wallpaper(cx),
            window,
        );
    }

    pub(crate) fn sync_workbench_window_backdrop_from_handle(&self, cx: &mut Context<Self>) {
        if let Some(window_handle) = self.window_handle {
            let wb = cx.weak_entity();
            // Deferred so the active `VibexWorkbench` lease (and any enclosing
            // window update) is released before re-entering the window.
            cx.defer(move |cx| {
                let _ = window_handle.update(cx, |_, window, cx| {
                    let _ = wb.read_with(cx, |this, cx| {
                        this.sync_workbench_window_backdrop(window, cx);
                    });
                });
            });
        }
    }

    pub(crate) fn reload_settings_theme_palette_cards(&self, cx: &mut App) {
        self.settings_view.update(cx, |settings, cx| {
            settings.reload_theme_palette_cards(cx);
        });
    }

    /// What the appearance pass paints behind the workbench's surfaces.
    pub(in crate::app) fn backdrop(&self) -> theme::Backdrop {
        theme::Backdrop::for_wallpaper(self.background_image_path().is_some())
    }

    /// Re-runs the appearance pass after a background-image change.
    ///
    /// A full pass rather than a repaint: whether an image is behind them is
    /// what decides if the theme's containers fade, so adding, replacing, or
    /// clearing one changes the palette itself.
    pub(in crate::app) fn apply_background_image_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.sync_workbench_window_backdrop(window, cx);
        self.queue_ui_state();
        cx.notify();
    }

    /// Resolves a pre-blurred static wallpaper variant if cached, or kicks off
    /// background generation once and repaints when ready.
    pub(in crate::app) fn resolve_blurred_wallpaper_path(
        &self,
        blur_percent: u16,
        is_dark: bool,
        cx: &mut Context<Self>,
    ) -> Option<std::path::PathBuf> {
        if blur_percent == 0 {
            return None;
        }
        let home = self.config.as_ref()?.home_dir.as_path();
        let file_name = self.ui_state.appearance.background_image.file.as_deref()?;
        if let Some(ready) =
            appearance_background::resolve_blurred_cached(home, file_name, blur_percent, is_dark)
        {
            return Some(ready);
        }
        if appearance_background::claim_blur_generation(home, file_name, blur_percent, is_dark) {
            let home = home.to_path_buf();
            let file_name = file_name.to_string();
            cx.spawn(async move |entity, cx| {
                let generated = cx
                    .background_executor()
                    .spawn(async move {
                        appearance_background::generate_blurred(
                            &home,
                            &file_name,
                            blur_percent,
                            is_dark,
                        )
                    })
                    .await;
                if generated.is_some() {
                    let _ = entity.update(cx, |_, cx| cx.notify());
                }
            })
            .detach();
        }
        None
    }

    /// Import a picked image and paint it as the workbench's background.
    ///
    /// The picker and the copy run on the tokio runtime, because a large image
    /// is read and hashed before it can be named, and the window must not stall
    /// while that happens.
    pub(in crate::app) fn choose_background_image(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.background_image_upload_task.is_some() {
            return;
        }
        let Some(home) = self.config.as_ref().map(|config| config.home_dir.clone()) else {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Error,
                    locale::text(
                        "Background image storage is unavailable",
                        "背景图片存储不可用",
                        "背景圖片儲存空間無法使用",
                    ),
                ),
                cx,
            );
            return;
        };
        let picker = gpui_tokio::Tokio::spawn(cx, async move {
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title(locale::text(
                    "Choose a background image",
                    "选择背景图片",
                    "選擇背景圖片",
                ))
                .add_filter("Images", &BACKGROUND_IMAGE_EXTENSIONS)
                .pick_file()
                .await
            else {
                return Ok(None);
            };
            appearance_background::import(file.path(), &home).map(Some)
        });
        self.background_image_upload_task = Some(cx.spawn_in(window, async move |entity, cx| {
            let outcome = picker.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.background_image_upload_task = None;
                match outcome {
                    Ok(Ok(Some(file_name))) => {
                        this.ui_state.appearance.background_image.file = Some(file_name);
                        this.apply_background_image_change(window, cx);
                    }
                    // A cancelled picker is not a failure and not a change.
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        hint_layer::push(
                            window,
                            hint_notification(
                                NotificationType::Error,
                                format!(
                                    "{}: {error}",
                                    locale::text(
                                        "Background image was not changed",
                                        "背景图片未更改",
                                        "背景圖片未變更",
                                    )
                                ),
                            ),
                            cx,
                        );
                    }
                    Err(error) => {
                        hint_layer::push(
                            window,
                            hint_notification(
                                NotificationType::Error,
                                format!(
                                    "{}: {error}",
                                    locale::text(
                                        "Background image was not changed",
                                        "背景图片未更改",
                                        "背景圖片未變更",
                                    )
                                ),
                            ),
                            cx,
                        );
                    }
                }
            });
        }));
    }

    /// Go back to the theme's own page color.
    ///
    /// The managed file is left in the background directory: names are
    /// content-addressed, so selecting the same image again costs no copy, and a
    /// stale state write that still names it keeps resolving.
    pub(in crate::app) fn clear_background_image(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .ui_state
            .appearance
            .background_image
            .file
            .take()
            .is_none()
        {
            return;
        }
        self.apply_background_image_change(window, cx);
    }

    pub(in crate::app) fn set_background_image_fit(
        &mut self,
        fit: BackgroundImageFit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.appearance.background_image.fit == fit {
            return;
        }
        self.ui_state.appearance.background_image.fit = fit;
        self.apply_background_image_change(window, cx);
    }

    /// Set the veil over the image. Higher values leave more of the theme's
    /// page color on top of it, which is what buys contrast for the text above.
    pub(in crate::app) fn set_background_image_dim(
        &mut self,
        percent: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dim_percent = &mut self.ui_state.appearance.background_image.dim_percent;
        let clamped = percent.clamp(
            BACKGROUND_IMAGE_MIN_DIM_PERCENT,
            BACKGROUND_IMAGE_MAX_DIM_PERCENT,
        );
        if clamped == *dim_percent {
            return;
        }
        *dim_percent = clamped;
        self.apply_background_image_change(window, cx);
    }

    /// Set Gaussian blur strength (`0..=100`) for a static custom wallpaper.
    pub(in crate::app) fn set_background_image_blur(
        &mut self,
        percent: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blur_percent = &mut self.ui_state.appearance.background_image.blur_percent;
        let clamped = percent.clamp(
            BACKGROUND_IMAGE_MIN_BLUR_PERCENT,
            BACKGROUND_IMAGE_MAX_BLUR_PERCENT,
        );
        if clamped == *blur_percent {
            return;
        }
        *blur_percent = clamped;
        let is_dark = cx.theme().is_dark();
        let _ = self.resolve_blurred_wallpaper_path(clamped, is_dark, cx);
        self.apply_background_image_change(window, cx);
    }

    /// Toggle the frosted-glass / acrylic surface for the docked left sidebar.
    pub(in crate::app) fn set_sidebar_frosted_glass(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.appearance.sidebar_frosted_glass == enabled {
            return;
        }
        self.ui_state.appearance.sidebar_frosted_glass = enabled;
        if enabled && self.background_image_path().is_some() {
            let sidebar_blur = appearance_background::effective_sidebar_blur_percent(
                &self.ui_state.appearance.background_image,
                true,
            );
            let is_dark = cx.theme().is_dark();
            let _ = self.resolve_blurred_wallpaper_path(sidebar_blur, is_dark, cx);
        }
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.sync_workbench_window_backdrop(window, cx);
        self.queue_ui_state();
        cx.notify();
    }

    /// Update the frosted-glass tint opacity for the docked left sidebar.
    pub(in crate::app) fn set_sidebar_frosted_glass_opacity_percent(
        &mut self,
        percent: u16,
        cx: &mut Context<Self>,
    ) {
        let clamped = percent.clamp(
            SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT,
            SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT,
        );
        if self
            .ui_state
            .appearance
            .sidebar_frosted_glass_opacity_percent
            == clamped
        {
            return;
        }
        self.ui_state
            .appearance
            .sidebar_frosted_glass_opacity_percent = clamped;
        self.queue_ui_state();
        cx.notify();
    }

    /// Records a won AI Souls encounter.
    ///
    /// The unlock is permanent: it is written once and never removed, so a
    /// replayed duel only ever re-states a fact the state already holds.
    pub(in crate::app) fn unlock_companion(
        &mut self,
        guardian: &str,
        clear_ms: u64,
        cx: &mut Context<Self>,
    ) {
        // A victory always unlocks; a faster one also replaces the record. Both
        // return whether anything actually changed, so a slower replay never
        // rewrites the state file.
        let unlocked = self.ui_state.arena.unlock(guardian);
        let recorded = self.ui_state.arena.record_best(guardian, clear_ms);
        if !unlocked && !recorded {
            return;
        }
        self.queue_ui_state();
        cx.notify();
    }

    /// Toggle the power optimization that freezes a backgrounded workbench.
    ///
    /// The gate lives in `motion`, and it is applied directly rather than
    /// through a full appearance reload: nothing about the theme changes here,
    /// only whether an inactive window keeps asking for frames.
    pub(in crate::app) fn set_pause_inactive_animation(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.appearance.pause_inactive_animation = enabled;
        motion::set_pause_inactive_animation(enabled, cx);
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_high_contrast(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.appearance.high_contrast = enabled;
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_sidebar_hierarchy_mode(
        &mut self,
        mode: SidebarHierarchyMode,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.sidebar.hierarchy_mode = mode;
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn clear_auto_continue_preference_state(&mut self) {
        self.auto_continue_enabled_by_default = false;
        self.ui_state.session.auto_continue_enabled_by_default = false;
        self.auto_continue_default_project_ids.clear();
        self.auto_continue_disabled_project_ids.clear();
        self.ui_state
            .session
            .auto_continue_disabled_project_ids
            .clear();
        self.auto_continue_session_ids.clear();
        self.auto_continue_paused_session_ids.clear();
        self.auto_continue_stopped_session_ids.clear();
        self.auto_continue_paused_turn_session_ids.clear();
        self.auto_continue_handled_turns.clear();
        self.auto_continue_probe_attempts.clear();
        self.auto_continue_turn_statuses.clear();
        self.auto_continue_probe_tasks.clear();
        self.auto_continue_countdowns.clear();
        self.auto_continue_countdown_tasks.clear();
        self.ui_state.session.auto_continue_project_ids.clear();
        self.ui_state
            .session
            .auto_continue_session_overrides
            .clear();
        self.ui_state
            .session
            .auto_continue_paused_session_ids
            .clear();
        self.ui_state
            .session
            .auto_continue_stopped_session_ids
            .clear();
    }

    pub(in crate::app) fn clear_runtime_selection_preferences(&mut self, cx: &mut Context<Self>) {
        let mut agent_ids = self
            .ui_state
            .composer
            .runtime_selections_by_agent
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        agent_ids.extend(
            self.ui_state
                .composer
                .runtime_selections_by_model
                .iter()
                .map(|selection| selection.agent_id.clone()),
        );
        if let Some(selection) = &self.ui_state.composer.default_runtime_selection {
            agent_ids.insert(selection.agent_id.clone());
        }
        for agent_id in agent_ids {
            self.runtime_preference_write_fence.begin(&agent_id);
        }
        self.ui_state.composer.default_runtime_selection = None;
        self.ui_state.composer.last_used_runtime_selection = None;
        self.ui_state.composer.runtime_selections_by_agent.clear();
        self.ui_state.composer.runtime_selections_by_model.clear();
        if self.reconcile_new_session_runtime_selection() && self.new_session_open {
            self.refresh_active_suggestions(ComposerTarget::NewSession, cx);
        }
    }

    pub(in crate::app) fn restore_settings_changes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.settings_snapshot.clone() else {
            return;
        };
        let application_id = self
            .config
            .as_ref()
            .map(|config| config.application_id.as_str())
            .unwrap_or("com.vibex.desktop");
        let launch_at_login = snapshot.desktop_behavior.launch_at_login;
        if let Err(error) = set_launch_at_login(launch_at_login, application_id) {
            self.queue_settings_operation_notice(
                SettingsOperationNotice::error(format!("{}: {}", error.code, error.message)),
                cx,
            );
        }

        let auto_continue_enabled_by_default = snapshot.session.auto_continue_enabled_by_default;
        let auto_continue_default_project_ids = snapshot.session.auto_continue_project_ids.clone();
        let auto_continue_disabled_project_ids =
            snapshot.session.auto_continue_disabled_project_ids.clone();
        let auto_continue_session_ids = restored_auto_continue_session_ids(&snapshot.session);
        let auto_continue_paused_session_ids =
            snapshot.session.auto_continue_paused_session_ids.clone();
        let auto_continue_stopped_session_ids =
            snapshot.session.auto_continue_stopped_session_ids.clone();
        let selected_session_id = snapshot
            .workbench
            .selected_session_id
            .as_deref()
            .and_then(|id| VibexSessionId::parse(id).ok());
        let code_font_family = snapshot
            .appearance
            .code_font
            .family
            .clone()
            .unwrap_or_else(|| crate::theme::default_mono_font_family().to_string());
        let code_font_size = snapshot.appearance.code_font.size;
        let preview = snapshot.preview.layout.clone();
        let parked_previews = snapshot.preview.layout_scopes.clone();
        let preview_owner = if snapshot.workbench.workspace_state_scope.is_session() {
            selected_session_id
                .as_ref()
                .map(|session_id| session_id.as_str().to_string())
        } else {
            snapshot.workbench.selected_workspace_id.clone()
        };
        self.workspace_layout_owner = preview_owner.clone();
        let recovery = snapshot.preview.editor_recovery.clone();
        let editor_soft_wrap = snapshot.preview.editor_soft_wrap;
        let editor_show_whitespaces = snapshot.preview.editor_show_whitespaces;
        let editor_autosave = snapshot.preview.editor_autosave;
        let editor_autosave_delay_ms = snapshot.preview.editor_autosave_delay_ms;
        let workspace_id = snapshot.workbench.selected_workspace_id.clone();
        let right_rail_mode =
            right_rail_mode_from_activity_id(snapshot.right_rail.selected_activity_id.as_deref());

        let restored_proxy =
            match vibex_desktop_runtime::network_proxy::configure(&snapshot.network_proxy) {
                Ok(settings) => settings,
                Err(error) => {
                    self.queue_settings_operation_notice(
                        SettingsOperationNotice::error(locale::localize_ui_message(&error)),
                        cx,
                    );
                    NetworkProxyUiState::default()
                }
            };

        self.ui_state = snapshot;
        self.ui_state.network_proxy = restored_proxy;
        self.auto_continue_enabled_by_default = auto_continue_enabled_by_default;
        self.auto_continue_default_project_ids = auto_continue_default_project_ids;
        self.auto_continue_disabled_project_ids = auto_continue_disabled_project_ids;
        self.auto_continue_session_ids = auto_continue_session_ids;
        self.auto_continue_paused_session_ids = auto_continue_paused_session_ids;
        self.auto_continue_stopped_session_ids = auto_continue_stopped_session_ids.clone();
        self.auto_continue_paused_turn_session_ids
            .extend(auto_continue_stopped_session_ids);
        self.sidebar_state.row_order = self.ui_state.sidebar.session_order.clone();
        self.sidebar_state.pinned_ids = self.ui_state.sidebar.pinned_session_ids.clone();
        self.sidebar_state.collapsed_ids = self.ui_state.sidebar.collapsed_project_ids.clone();
        self.sidebar_state.selected_ids.clear();
        self.invalidate_sidebar_projection_cache();
        self.selected_session_id = selected_session_id;
        self.right_rail_mode = right_rail_mode;
        self.appearance_reload_pending = true;
        self.preview_overlay_open = false;
        self.right_rail_overlay_open = false;
        self.close_sidebar_hover_preview();
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.restore_settings_state(
                preview,
                preview_owner,
                parked_previews,
                recovery,
                workspace_id,
                code_font_family.clone(),
                code_font_size,
                editor_soft_wrap,
                editor_show_whitespaces,
                editor_autosave,
                editor_autosave_delay_ms,
                cx,
            );
            workbench.set_browser_preferences(self.ui_state.browser.clone(), cx);
            workbench
                .set_editor_tab_display_mode(self.ui_state.workbench.editor_tab_display_mode, cx);
            workbench.right_rail_mode = right_rail_mode;
            workbench.set_code_font(code_font_family, code_font_size, cx);
        });
        self.code_right_rail.update(cx, |right_rail, cx| {
            right_rail.set_mode(right_rail_mode, cx)
        });
        let agent_tools = self.ui_state.agent_tools.clone();
        let agent_update_settings = self.ui_state.desktop_behavior.agent_updates.clone();
        let route_group_order = self.ui_state.composer.route_group_order.clone();
        let recommendations_dismissed = self.ui_state.route_group_recommendations_dismissed;
        let local_ready = self.local_authority().is_some();
        self.management_view.update(cx, |management, cx| {
            management.set_agent_tools(agent_tools, local_ready, cx);
            management.set_agent_update_settings(agent_update_settings, cx);
            management.set_route_group_order(route_group_order, cx);
            management.set_route_group_recommendations_dismissed(recommendations_dismissed, cx);
        });
        let backdrop = self.backdrop();
        theme::apply_appearance(&self.ui_state.appearance, backdrop, Some(window), cx);
        self.sync_workbench_window_backdrop(window, cx);
        locale::apply_locale(self.ui_state.appearance.locale);
        self.sync_locale_dependents(window, cx);
        crate::system_tray::update_locale(self.resolved_locale(), cx);
        self.rebuild_timeline_sizes();
        self.sync_agent_update_settings(cx);
        if let Some(runtime) = self.local_authority() {
            let agent_monitor = runtime.agent_updates();
            gpui_tokio::Tokio::handle(cx).spawn_blocking(move || {
                agent_monitor.reconcile_all_from_db();
            });
        }
        self.sync_update_panel(cx);
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn finish_settings_close(&mut self, cx: &mut Context<Self>) {
        if !self.settings_open && self.settings_snapshot.is_none() {
            return;
        }
        self.settings_open = false;
        self.settings_snapshot = None;
        self.plugin_slots.active_settings_page = None;
        self.settings_view.update(cx, |settings, _cx| {
            // Freeze NSH snapshot pushes while the dialog's exit animation
            // finishes so clearing undo/notes never flashes the fading surface.
            settings.closing_dialog = true;
            settings.shortcut_note = None;
            settings.phone_devices.stop_polling();
        });
        cx.notify();
    }

    pub(in crate::app) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open && !window.has_active_dialog(cx) {
            self.finish_settings_close(cx);
        }
        if self.settings_open {
            if window.has_active_dialog(cx) {
                window.close_dialog(cx);
            }
            if !window.has_active_dialog(cx) {
                self.finish_settings_close(cx);
            }
        } else {
            self.open_settings(window, cx);
        }
    }

    /// Opens settings on one section rather than General, for actions that
    /// point at a specific page (a desktop update lives on About).
    pub(in crate::app) fn open_settings_section(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(window, cx);
        if self.settings_open {
            self.settings_view.update(cx, |settings, cx| {
                settings.activate_settings_section(section, cx);
                cx.notify();
            });
        }
    }

    pub(in crate::app) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open && !window.has_active_dialog(cx) {
            self.finish_settings_close(cx);
        }
        if self.settings_open || window.has_active_dialog(cx) || window.has_active_sheet(cx) {
            return;
        }
        self.settings_snapshot = Some(self.ui_state.clone());
        self.settings_view.update(cx, |settings, cx| {
            // The section activation is what re-reads the runtime facts a page
            // depends on, so opening on General goes through it rather than
            // assigning the field and leaving the page showing stale state.
            settings.prepare_for_open(cx);
        });
        self.settings_open = true;
        let settings = self.settings_view.clone();
        let settings_focus_handle = settings.read(cx).focus_handle.clone();
        let initial_focus = std::cell::Cell::new(true);
        let workbench = cx.weak_entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            // Claim initial focus on the settings surface once per opening so
            // the dialog shell does not jump into the top-left search input
            // and start blinking its caret before the user focuses it.
            if initial_focus.replace(false) {
                settings_focus_handle.focus(window, cx);
            }
            let on_close = workbench.clone();
            let workbench_for_content = workbench.clone();
            let is_dark = cx.theme().is_dark();
            let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
            let settings_for_content = settings.clone();
            let window_paddings = gpui_component::window_paddings(window);
            let viewport = window.viewport_size()
                - gpui::size(
                    window_paddings.left + window_paddings.right,
                    window_paddings.top + window_paddings.bottom,
                );
            let viewport_width = f32::from(viewport.width);
            let viewport_height = f32::from(viewport.height);
            let dialog_width = (viewport_width - 32.0).clamp(1.0, SETTINGS_DIALOG_MAX_WIDTH);
            let dialog_height = (viewport_height - 32.0).clamp(1.0, SETTINGS_DIALOG_MAX_HEIGHT);
            dialog
                .w(px(dialog_width))
                .max_w(px(dialog_width))
                .h(px(dialog_height))
                .centered()
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .p_0()
                .rounded(px(SETTINGS_DIALOG_RADIUS))
                .bg(gpui::transparent_black())
                .text_color(popover_foreground)
                .border_0()
                .border_color(gpui::transparent_black())
                .close_button(false)
                .overlay(true)
                .overlay_closable(true)
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |this, cx| {
                        this.finish_settings_close(cx);
                    });
                })
                .content(move |content, _, cx| {
                    let plugin_page = workbench_for_content.upgrade().and_then(|wb| {
                        wb.read(cx)
                            .plugin_slots
                            .render_settings_plugin_page(workbench_for_content.clone(), cx)
                    });
                    if let Some(page) = plugin_page {
                        return content.min_h_0().child(page);
                    }
                    let plugin_bar = workbench_for_content.upgrade().and_then(|wb| {
                        wb.read(cx)
                            .plugin_slots
                            .render_settings_plugin_pages_bar(workbench_for_content.clone(), cx)
                    });
                    if let Some(bar) = plugin_bar {
                        content.min_h_0().child(
                            v_flex()
                                .size_full()
                                .child(div().flex_1().min_h_0().child(settings_for_content.clone()))
                                .child(bar),
                        )
                    } else {
                        content.min_h_0().child(settings_for_content.clone())
                    }
                })
        });
        cx.notify();
    }

    pub(in crate::app) fn open_agent_update_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_open {
            self.open_settings(window, cx);
        }
        let title = locale::text("Agent updates", "Agent 更新", "Agent 更新");
        self.settings_view.update(cx, |settings, cx| {
            settings.activate_settings_section(SettingsSection::About, cx);
            settings.shortcut_note = None;
            settings.set_scroll_to_target(title.to_string(), cx);
        });
        cx.notify();
    }

    /// Open About and scroll to the update card, which carries the full
    /// release notes for the release the title-bar panel describes.
    pub(in crate::app) fn open_update_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_open {
            self.open_settings(window, cx);
        }
        let title = locale::text("Software update", "软件更新", "軟體更新");
        self.settings_view.update(cx, |settings, cx| {
            settings.activate_settings_section(SettingsSection::About, cx);
            settings.shortcut_note = None;
            settings.set_scroll_to_target(title.to_string(), cx);
        });
        cx.notify();
    }

    /// The title-bar update entry: an arrow that toggles the update panel.
    ///
    /// The panel is not a `Popover`: a popover paints at `POPUP_PRIORITY`,
    /// above the dialog layer, and an update check that lands while Settings is
    /// up must not cover the modal. It cannot be a plain in-tree child either.
    /// The strip hides its horizontal overflow to keep long titles inside the
    /// band, and that content mask clips everything painted below the band —
    /// the panel's own paint and, because a hitbox is intersected with its
    /// content mask, every click on it. So the panel is deferred at
    /// [`UPDATE_PANEL_PRIORITY`]: out of the strip's mask, still below the
    /// dialog band.
    ///
    /// The trigger owns the toggle because the panel is not a `Popover` child,
    /// and it is built only while open so a closed panel costs nothing.
    pub(in crate::app) fn render_update_entry(
        &mut self,
        version: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.update_panel_open;
        let panel = open.then(|| self.render_update_panel(cx));
        let app_visible =
            self.update_surfaces_enabled() && self.update_snapshot.state.should_show_update_entry();
        let agent_actionable = if self.agent_update_surfaces_enabled() {
            self.agent_update.snapshot.actionable_count()
        } else {
            0
        };
        let tooltip = agent_updates::update_trigger_tooltip(version, app_visible, agent_actionable);
        // Blue marks a waiting Vibex desktop upgrade; green marks agent-only updates.
        let entry_color = if app_visible {
            cx.theme().info
        } else {
            cx.theme().success
        };
        let button_variant =
            if self.is_floating_sheets_style() && self.ui_state.appearance.sidebar_frosted_glass {
                sidebar_ghost_variant(cx)
            } else {
                gpui_component::button::ButtonVariant::Ghost
            };
        const UPDATE_HOVER_KEY: &str = "titlebar-icon:update";
        let update_arrow = |icon_size: f32| {
            crate::animated_icon::AnimatedIcon::for_hover_key(
                crate::animated_icon::AnimatedIconKind::ArrowDown,
                UPDATE_HOVER_KEY,
            )
            .size(px(icon_size))
            .text_color(entry_color)
        };
        let mut trigger = Button::new("open-update")
            .small()
            .with_variant(button_variant)
            .compact()
            .h(px(32.0))
            .selected(open)
            .tooltip(tooltip);
        if agent_actionable > 0 {
            let count_label = if agent_actionable > 99 {
                "99+".to_string()
            } else {
                agent_actionable.to_string()
            };
            trigger = trigger.px_1p5().child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(update_arrow(16.0))
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(entry_color)
                            .child(count_label),
                    ),
            );
        } else {
            trigger = trigger.size(px(32.0)).px_0().child(update_arrow(18.0));
        }
        let trigger = crate::animated_icon::hover_icon_wrapper(
            UPDATE_HOVER_KEY,
            cx.entity_id(),
            trigger
                .on_click(cx.listener(|this, _, _, cx| {
                    if this
                        .update_panel_dismissed_by_mouse_down_out_at
                        .take()
                        .is_some_and(|at| at.elapsed() < Duration::from_millis(250))
                    {
                        return;
                    }
                    let open = this.update_panel_open;
                    this.set_update_panel_open(!open, cx);
                }))
                .debug_selector(|| "title-bar-update-entry".to_string()),
        );
        div()
            .relative()
            .flex_none()
            // The panel hangs below the band; keep those clicks from starting
            // a window drag as they pass through the title-bar handler.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(trigger)
            .when_some(panel, |this, panel| {
                // `deferred` is what lifts the panel out of the strip's content
                // mask: the draw carries the strip's `element_offset` but no
                // mask of its own, so the panel both paints and hit-tests
                // below the band instead of being clipped away with it.
                this.child(
                    deferred(
                        div()
                            .absolute()
                            .top(px(TITLE_BAR_HEIGHT))
                            .right_0()
                            .child(panel),
                    )
                    .with_priority(UPDATE_PANEL_PRIORITY),
                )
            })
            .into_any_element()
    }

    pub(in crate::app) fn strings(&self) -> &'static Strings {
        locale::strings(self.resolved_locale())
    }

    /// The locale this workbench renders in.
    ///
    /// `System` reads the value `apply_locale` resolved once at startup;
    /// re-parsing the system tag here allocated twice per call and this runs
    /// per rendered row.
    pub(in crate::app) fn resolved_locale(&self) -> locale::ResolvedLocale {
        match self.ui_state.appearance.locale {
            LocaleMode::System => locale::current_locale(),
            mode => locale::resolve_locale(mode, None),
        }
    }

    pub(in crate::app) fn open_pairing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(facade) = self.backend_facade() else {
            return;
        };
        let caps = facade.capabilities();
        let can_open = caps
            .device
            .supports(vibex_backend::BackendOperation::DeviceConnectivity)
            || caps
                .device
                .supports(vibex_backend::BackendOperation::DevicePairing)
            || caps
                .device
                .supports(vibex_backend::BackendOperation::DeviceList);
        if !can_open {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Info,
                    locale::text(
                        "Device pairing requires Full Control permission on this remote runtime.",
                        "此远程运行时需要完整控制权限才能管理设备配对。",
                        "此遠端執行階段需要完整控制權限才能管理裝置配對。",
                    ),
                ),
                cx,
            );
            return;
        }
        let phone = facade
            .capabilities()
            .phone
            .supports(vibex_backend::BackendOperation::PhoneRead)
            .then(|| facade.phone().clone());
        let (remote_target_label, active_transport_entries) =
            if let Some(client) = self.remote_client.as_ref() {
                let label = self
                    .runtime_registry
                    .remote(&client.runtime_id)
                    .and_then(|entry| entry.display_name.clone())
                    .filter(|name| !name.trim().is_empty())
                    .or_else(|| {
                        client
                            .backend
                            .transport()
                            .server_info()
                            .map(|info| info.server_display_name)
                    })
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| client.runtime_id.clone());
                let entries = if client.backend.transport().is_relay_route() {
                    vec![
                        vibex_topbar_ui::MobileConnectionEntryKind::OfficialRelay,
                        vibex_topbar_ui::MobileConnectionEntryKind::SelfHostedRelay,
                    ]
                } else {
                    vec![
                        vibex_topbar_ui::MobileConnectionEntryKind::Direct,
                        vibex_topbar_ui::MobileConnectionEntryKind::TailscaleServe,
                    ]
                };
                (Some(label), entries)
            } else {
                (None, Vec::new())
            };
        open_remote_access_pairing(
            facade.device().clone(),
            phone,
            remote_target_label,
            active_transport_entries,
            window,
            cx,
        );
    }

    /// The rounded panel below the title-bar arrow.
    ///
    /// It reports what the updater is doing and offers the one valid next
    /// action for the current state. With automatic updates on the download
    /// already runs, so the panel only reports progress; otherwise it asks
    /// before downloading. Release notes stay on About, which the footer
    /// opens.
    pub(in crate::app) fn render_update_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.update_snapshot.state.clone();
        let release = state.release().cloned();
        let auto_update = self.ui_state.desktop_behavior.auto_update;
        let muted_foreground = cx.theme().muted_foreground;
        // Match the blue title-bar indicator across the Vibex upgrade section.
        let info_color = cx.theme().info;

        let (description, control): (SharedString, AnyElement) = match &state {
            UpdateState::Idle | UpdateState::Checking => (
                locale::text(
                    "Checking for a signed release…",
                    "正在检查已签名版本…",
                    "正在檢查已簽署版本…",
                )
                .into(),
                div().into_any_element(),
            ),
            UpdateState::Available { .. } => {
                if auto_update {
                    (
                        locale::text("Starting the download…", "正在开始下载…", "正在開始下載…")
                            .into(),
                        Progress::new("update-panel-progress")
                            .small()
                            .color(info_color)
                            .loading(true)
                            .into_any_element(),
                    )
                } else {
                    (
                        locale::text(
                            "A newer signed release is available.",
                            "发现新的已签名版本。",
                            "發現新的已簽署版本。",
                        )
                        .into(),
                        Button::new("update-panel-download")
                            .small()
                            .info()
                            .icon(IconName::ArrowDown)
                            .label(locale::text("Update", "更新", "更新"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.request_update_download(cx)),
                            )
                            .into_any_element(),
                    )
                }
            }
            UpdateState::Downloading {
                downloaded_bytes,
                total_bytes,
                ..
            } => {
                let percent = downloaded_bytes
                    .saturating_mul(100)
                    .checked_div(*total_bytes)
                    .unwrap_or(0);
                let progress = v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .child(
                        Progress::new("update-panel-progress")
                            .small()
                            .color(info_color)
                            .value(percent as f32),
                    )
                    .child(div().text_xs().text_color(muted_foreground).child(format!(
                        "{} / {} ({percent}%)",
                        format_bytes(*downloaded_bytes),
                        format_bytes(*total_bytes)
                    )));
                (
                    locale::text(
                        "Downloading the signed update…",
                        "正在下载已签名的更新…",
                        "正在下載已簽署的更新…",
                    )
                    .into(),
                    progress.into_any_element(),
                )
            }
            UpdateState::Verifying { .. } => (
                locale::text(
                    "Verifying the download…",
                    "正在验证下载内容…",
                    "正在驗證下載內容…",
                )
                .into(),
                Progress::new("update-panel-progress")
                    .small()
                    .color(info_color)
                    .loading(true)
                    .into_any_element(),
            ),
            UpdateState::Staged { .. } => (
                locale::text(
                    "Downloaded and verified. Installing restarts Vibex.",
                    "已下载并通过验证，安装后将重启 Vibex。",
                    "已下載並通過驗證，安裝後將重新啟動 Vibex。",
                )
                .into(),
                Button::new("update-panel-install")
                    .small()
                    .info()
                    .label(locale::text(
                        "Install and restart",
                        "安装并重启",
                        "安裝並重新啟動",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.install_update_and_restart(cx)))
                    .into_any_element(),
            ),
            UpdateState::Installing { .. } => (
                locale::text(
                    "The system installer is open. Complete its confirmation steps.",
                    "系统安装器已打开，请完成确认步骤。",
                    "系統安裝器已開啟，請完成確認步驟。",
                )
                .into(),
                Button::new("update-panel-installer")
                    .small()
                    .secondary()
                    .disabled(true)
                    .label(locale::text(
                        "Installer open",
                        "安装器已打开",
                        "安裝器已開啟",
                    ))
                    .into_any_element(),
            ),
            UpdateState::RestartRequired { .. } => (
                locale::text(
                    "Installed. Restart to run the new version.",
                    "已安装，重启后运行新版本。",
                    "已安裝，重新啟動後執行新版本。",
                )
                .into(),
                Button::new("update-panel-restart")
                    .small()
                    .info()
                    .label(locale::text("Restart now", "立即重启", "立即重新啟動"))
                    .on_click(cx.listener(|this, _, _, cx| this.restart_after_update(cx)))
                    .into_any_element(),
            ),
            UpdateState::Unsupported { release, reason } => {
                let notes_url = release.notes_url.to_string();
                (
                    reason.clone().into(),
                    Button::new("update-panel-release")
                        .small()
                        .secondary()
                        .label(locale::text("Open release", "打开发行版", "開啟發行版"))
                        .on_click(move |_, _, _| {
                            let _ = open_external_url(&notes_url);
                        })
                        .into_any_element(),
                )
            }
            UpdateState::Error { failure, release } => {
                let verification_unavailable =
                    failure.code == "app_update_verification_key_unavailable";
                let retry_download = release.is_some();
                let description: SharedString = if verification_unavailable {
                    locale::text(
                        "This build does not include the release verification key, so update checks are unavailable.",
                        "当前构建未包含发行验签密钥，因此无法检查更新。",
                        "目前建置未包含發行驗簽金鑰，因此無法檢查更新。",
                    )
                    .into()
                } else {
                    format!("{}: {}", failure.code, failure.message).into()
                };
                let control = if verification_unavailable {
                    Button::new("update-panel-unavailable")
                        .small()
                        .secondary()
                        .disabled(true)
                        .label(locale::text("Unavailable", "不可用", "不可用"))
                        .into_any_element()
                } else {
                    Button::new("update-panel-retry")
                        .small()
                        .secondary()
                        .label(locale::text("Retry", "重试", "重試"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if retry_download {
                                this.request_update_download(cx);
                            } else {
                                this.request_update_check(cx);
                            }
                        }))
                        .into_any_element()
                };
                (description, control)
            }
        };

        let app_visible =
            self.update_surfaces_enabled() && self.update_snapshot.state.should_show_update_entry();
        let agent_visible =
            self.agent_update_surfaces_enabled() && self.agent_update.snapshot.should_show_entry();

        let mut body = v_flex().w_full().min_w_0().gap_3();
        if app_visible && let Some(release) = release.as_ref() {
            body = body.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(IconName::ArrowDown)
                                    .size(px(14.0))
                                    .text_color(info_color),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(info_color)
                                    .child(format!("Vibex {}", release.version)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .whitespace_normal()
                            .text_color(muted_foreground)
                            .child(description),
                    )
                    .child(control),
            );
        }

        if app_visible && release.is_some() && agent_visible {
            body = body.child(
                div()
                    .w_full()
                    .h(px(1.0))
                    .bg(cx.theme().border.opacity(0.60)),
            );
        }

        if agent_visible {
            let weak_workbench = cx.weak_entity();
            body = body.child(agent_updates::render_managed_agent_updates_section(
                &self.agent_update.snapshot,
                move |action, _window, cx| {
                    let _ = weak_workbench.update(cx, |this, cx| {
                        this.handle_agent_update_panel_action(action, cx);
                    });
                },
                cx,
            ));
        }

        let panel_title = match (app_visible && release.is_some(), agent_visible) {
            (true, true) => locale::text("Updates", "更新", "更新"),
            (false, true) => locale::text("Agent updates", "Agent 更新", "Agent 更新"),
            _ => locale::text("Software update", "软件更新", "軟體更新"),
        };

        let mut footer = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_2();

        if agent_visible {
            footer = footer.child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("open-agent-management-from-update")
                            .xsmall()
                            .ghost()
                            .label(locale::text("Manage Agents", "管理 Agent", "管理 Agent"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_update_panel_open(false, cx);
                                this.open_management(cx);
                            })),
                    )
                    .child(
                        Button::new("open-agent-update-settings")
                            .xsmall()
                            .ghost()
                            .label(locale::text("Update settings", "更新设置", "更新設定"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_update_panel_open(false, cx);
                                this.open_agent_update_settings(window, cx);
                            })),
                    ),
            );
        } else {
            footer = footer.child(div().flex_1());
        }

        if app_visible || !agent_visible {
            footer = footer.child(
                Button::new("open-update-notes")
                    .small()
                    .ghost()
                    .icon(IconName::BookOpen)
                    .label(locale::text("Release notes", "更新日志", "更新日誌"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_update_panel_open(false, cx);
                        this.open_update_settings(window, cx);
                    })),
            );
        }

        let refresh_busy =
            matches!(state, UpdateState::Checking) || self.agent_update.snapshot.checking;
        let can_refresh = self.local_authority().is_some()
            || (self.runtime.is_some()
                && matches!(
                    state,
                    UpdateState::Idle
                        | UpdateState::Available { .. }
                        | UpdateState::Unsupported { .. }
                        | UpdateState::Error { .. }
                ));

        let mut panel_shell = v_flex()
            .id("update-panel")
            .debug_selector(|| "update-panel".to_string());
        panel_shell = if agent_visible {
            panel_shell.w_96()
        } else {
            panel_shell.w_80()
        };

        panel_shell
            .min_w_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.update_panel_open {
                    this.update_panel_dismissed_by_mouse_down_out_at = Some(Instant::now());
                    this.set_update_panel_open(false, cx);
                }
            }))
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(theme::popover_border_color(cx.theme()))
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_lg()
            .p_3()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_sm().font_medium().child(panel_title))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("refresh-update-panel")
                                    .xsmall()
                                    .ghost()
                                    .loading(refresh_busy)
                                    .disabled(refresh_busy || !can_refresh)
                                    .icon(Icon::default().path("icons/vibex/rotate-ccw.svg"))
                                    .label(locale::text("Check updates", "检查更新", "檢查更新"))
                                    .debug_selector(|| "update-panel-refresh".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_update_panel_checks(cx);
                                    })),
                            )
                            .child(
                                Button::new("close-update-panel")
                                    .small()
                                    .ghost()
                                    .compact()
                                    .size(px(24.0))
                                    .px_0()
                                    .tooltip(locale::text("Close", "关闭", "關閉"))
                                    .icon(IconName::Close)
                                    .debug_selector(|| "update-panel-close".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_update_panel_open(false, cx)
                                    })),
                            ),
                    ),
            )
            .child(body)
            .child(footer)
            .into_any_element()
    }

    /// The panels one existing session runs with, as the title bar shows them.
    ///
    /// The session's own answer wins over the Agent card, which is the same
    /// resolution the runtime performed when it assembled this session. The
    /// card is only consulted for panels the session left alone, so editing a
    /// default is visible here exactly when it also reaches the session.
    pub(in crate::app) fn session_tool_states(
        &self,
        session: &AgentSession,
    ) -> Vec<SessionToolState> {
        let enabled = session
            .tools
            .resolve(&self.ui_state.agent_tools, session.agent_id.as_str());
        AgentBuiltinTool::ALL
            .into_iter()
            .map(|tool| SessionToolState {
                tool,
                enabled: enabled.contains(&tool),
                // Read the same delivery tables the new-session toggles use:
                // an Agent that carries its own computer use, or one no MCP
                // server can reach, is not "off" and must not be painted as
                // though the session could have turned it on.
                availability: self.tool_availability_for(
                    session.agent_id.as_str(),
                    tool,
                    session.transport.is_terminal(),
                ),
            })
            .collect()
    }

    /// The pill beside a session title: both panels, then a chevron.
    ///
    /// It is an entry point, not a switch. A session's tools are fixed when
    /// its runtime resources are assembled, so the panel behind it reports
    /// state and says where a change can be made.
    pub(in crate::app) fn render_session_capability_pill(
        &mut self,
        session: &AgentSession,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let states = self.session_tool_states(session);
        let active_states: Vec<&SessionToolState> =
            states.iter().filter(|state| state.is_active()).collect();
        if active_states.is_empty() {
            return None;
        }
        let open = self.session_capabilities_open
            && self.session_capabilities_session.as_ref() == Some(&session.id);
        let session_id = session.id.clone();
        let trigger_session_id = session_id.clone();
        let enabled_names: Vec<&'static str> = active_states
            .iter()
            .map(|state| match state.tool {
                AgentBuiltinTool::Browser => {
                    locale::text("Browser tools", "浏览器工具", "瀏覽器工具")
                }
                AgentBuiltinTool::Computer => locale::text("Computer use", "电脑操作", "電腦操作"),
                AgentBuiltinTool::Phone => locale::text("Phone control", "手机控制", "手機控制"),
            })
            .collect();
        let summary = format!(
            "{}: {}",
            locale::text("Session tools", "会话能力", "會話能力"),
            enabled_names.join(" · ")
        );
        let glyphs = active_states
            .iter()
            .map(|state| {
                let icon = match state.tool {
                    AgentBuiltinTool::Browser => "icons/vibex/globe.svg",
                    AgentBuiltinTool::Computer => "icons/vibex/monitor.svg",
                    AgentBuiltinTool::Phone => "icons/vibex/smartphone.svg",
                };
                Icon::default()
                    .path(icon)
                    .size(px(14.0))
                    .text_color(cx.theme().success)
            })
            .collect::<Vec<_>>();
        // No `on_click`: `Popover` owns the toggle and applies its own pressed
        // state, so a second handler would close the panel on mouse-up.
        let trigger = Button::new("session-capabilities")
            .small()
            .ghost()
            .compact()
            .h(px(24.0))
            .px(px(6.0))
            .rounded(px(6.0))
            .selected(open)
            .tooltip(summary.clone())
            .child(
                h_flex().items_center().gap(px(5.0)).children(glyphs).child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(12.0))
                        .text_color(cx.theme().muted_foreground),
                ),
            );
        Some(
            div()
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Popover::new("session-capabilities-popover")
                        .appearance(false)
                        .anchor(Anchor::TopLeft)
                        .open(self.session_capabilities_open)
                        .on_open_change({
                            let open_session_id = trigger_session_id.clone();
                            cx.listener(move |this, open: &bool, _window, cx| {
                                if *open {
                                    this.open_session_capabilities(open_session_id.clone(), cx);
                                } else {
                                    this.close_session_capabilities(cx);
                                }
                            })
                        })
                        .trigger(trigger)
                        .child(
                            self.render_session_capabilities_panel(
                                self.session_capabilities_session
                                    .clone()
                                    .unwrap_or_else(|| session_id.clone()),
                                cx,
                            ),
                        )
                        .offset(px(6.0)),
                )
                .into_any_element(),
        )
    }

    /// The read-only panel behind a session's capability pill.
    ///
    /// Every row answers three questions in order: is it on, where did that
    /// answer come from, and what would the reader do to change it. There is no
    /// switch here on purpose — see [`Self::session_tool_states`].
    pub(in crate::app) fn render_session_capabilities_panel(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = self.registered_session(session_id.as_str()).cloned() else {
            return div().into_any_element();
        };
        let success = cx.theme().success;
        let states = self.session_tool_states(&session);
        let rows = states
            .into_iter()
            .map(|state| {
                let SessionToolState {
                    tool,
                    enabled,
                    availability,
                } = state;
                let (icon, label, description) = match tool {
                    AgentBuiltinTool::Browser => (
                        "icons/vibex/globe.svg",
                        locale::text("Browser tools", "浏览器工具", "瀏覽器工具"),
                        locale::text(
                            "Page actions, screenshots and origin approvals.",
                            "页面操作、截图与来源授权。",
                            "頁面操作、截圖與來源授權。",
                        ),
                    ),
                    AgentBuiltinTool::Computer => (
                        "icons/vibex/monitor.svg",
                        locale::text("Computer use", "电脑操作", "電腦操作"),
                        locale::text(
                            "Screen and input control, approved each time.",
                            "屏幕与输入控制，逐次审批。",
                            "螢幕與輸入控制，逐次審批。",
                        ),
                    ),
                    AgentBuiltinTool::Phone => (
                        "icons/vibex/smartphone.svg",
                        locale::text("Phone control", "手机控制", "手機控制"),
                        locale::text(
                            "Virtual-screen control on paired Android phones.",
                            "通过虚拟副屏控制已配对的安卓手机。",
                            "透過虛擬副屏控制已配對的安卓手機。",
                        ),
                    ),
                };
                let inherited = matches!(session.tools.choice(tool), SessionToolChoice::Inherit);
                // An unavailable panel never had a choice to record: say why
                // it cannot run instead of claiming the session turned it off.
                let source = match &availability {
                    SessionToolAvailability::Unavailable(reason) => (*reason).to_string(),
                    SessionToolAvailability::Available => {
                        if inherited {
                            locale::text("Agent default", "跟随 Agent 默认", "跟隨 Agent 預設")
                                .to_string()
                        } else {
                            locale::text("This session", "本会话设置", "本次會話設定").to_string()
                        }
                    }
                };
                let source = format!("{}: {source}", locale::text("Source", "来源", "來源"));
                // One colour answers both "can this run" and "is it on": an
                // unavailable panel is grey whatever the session recorded,
                // because the session's answer never reaches the Agent.
                let (state_color, state_label) = match &availability {
                    SessionToolAvailability::Unavailable(_) => (
                        cx.theme().muted_foreground.opacity(0.55),
                        locale::text("Unavailable", "不可用", "不可用"),
                    ),
                    SessionToolAvailability::Available if enabled => {
                        (success, locale::text("On", "已启用", "已啟用"))
                    }
                    SessionToolAvailability::Available => (
                        cx.theme().muted_foreground,
                        locale::text("Off", "未启用", "未啟用"),
                    ),
                };
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .py_2()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::default()
                                    .path(icon)
                                    .size(px(15.0))
                                    .text_color(state_color),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(cx.theme().popover_foreground)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(state_color),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(state_color)
                                    .child(state_label),
                            ),
                    )
                    .child(
                        div()
                            .pl(px(23.0))
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(description),
                    )
                    .child(
                        div()
                            .pl(px(23.0))
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground.opacity(0.75))
                            .child(source),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        v_flex()
            .id("session-capabilities-panel")
            .w(px(SESSION_CAPABILITIES_PANEL_WIDTH))
            .min_w_0()
            .gap_1()
            .rounded(px(10.0))
            .border_1()
            .border_color(theme::popover_border_color(cx.theme()))
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .p_3()
            .shadow_lg()
            .child(div().w_full().text_sm().font_semibold().child(locale::text(
                "Session tools",
                "会话能力",
                "會話能力",
            )))
            .child(
                div()
                    .my_1()
                    .h(px(1.0))
                    .w_full()
                    .bg(cx.theme().border.opacity(0.60)),
            )
            .children(rows)
            .into_any_element()
    }

    pub(in crate::app) fn render_title_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.settings_open && !window.has_active_dialog(cx) {
            self.settings_open = false;
            self.settings_snapshot = None;
        }
        let strings = self.strings();
        let bot_mode = self.ui_state.bot_sidebar.enabled && self.bot_shell.bot_mode;
        let selected_session = self.selected_session().cloned();
        let show_session_context = !bot_mode
            && title_bar_session_context_visible(
                &self.ui_state.workbench.active_tab,
                self.new_session_open,
                self.settings_open,
                selected_session.is_some(),
            );
        // A session group owns the workbench while one of its members is
        // selected: the group's name and live count replace the single session's
        // title, capabilities and menu, because those describe one conversation
        // while the band is now describing several. Folding the group header into
        // this row is what frees the row the workspace used to spend repeating
        // itself under the chrome.
        let active_pane_host = show_session_context
            .then(|| self.active_pane_host())
            .flatten();
        let ad_hoc_split_active = active_pane_host == Some(PaneHostKey::AdHoc);
        let active_session_group = active_pane_host
            .as_ref()
            .and_then(PaneHostKey::group_id)
            .and_then(|group_id| {
                self.ui_state
                    .sidebar
                    .organization
                    .group(group_id)
                    .map(|group| (group_id.to_string(), group.clone()))
            });
        let management_open = self.ui_state.workbench.active_tab == "management";
        let management_loading = management_open && self.management_refresh_in_flight;
        let usage_open = self.ui_state.workbench.active_tab == "usage";
        let usage_loading = usage_open && self.usage_refresh_in_flight;
        let forge_open = self.ui_state.workbench.active_tab == "forge";
        let forge_loading = forge_open && self.forge_refresh_in_flight;
        let workflows_open = self.ui_state.developer.workflows_beta
            && self.ui_state.workbench.active_tab == "workflows";
        let workflows_loading = workflows_open && self.workflow_refresh_in_flight;
        let show_surface_refresh = management_open || usage_open || forge_open || workflows_open;
        let surface_refresh_loading =
            management_loading || usage_loading || forge_loading || workflows_loading;
        let active_session_id = selected_session
            .as_ref()
            .filter(|_| show_session_context)
            .map(|session| session.id.clone());
        let title_session_renaming = active_session_id.as_ref().is_some_and(|session_id| {
            self.sidebar_rename_target
                == Some(SidebarRenameTarget::TitleSession(session_id.clone()))
        });
        let title_session_rename_error = title_session_renaming
            .then(|| self.sidebar_rename_error.clone())
            .flatten();
        let session_title = selected_session
            .as_ref()
            .filter(|_| show_session_context)
            .map(|session| session.title.clone())
            .unwrap_or_else(|| strings.agent_select_session.to_string());
        let title_session_menu = selected_session
            .as_ref()
            .filter(|_| show_session_context)
            .map(|session| {
                let entity = cx.weak_entity();
                let session_id = session.id.clone();
                let session_title = truncate_title_bar_session_menu_title(&session.title);
                let pinned = self.sidebar_state.pinned_ids.contains(session.id.as_str());
                let tool_states = self.session_tool_states(session);
                let deletion_pending = self
                    .pending_session_deletion_ids
                    .contains(session.id.as_str());
                let archive_pending = self
                    .pending_session_archive_ids
                    .contains(session.id.as_str());
                let can_clone_to_instance =
                    self.has_clone_target_instances() && !session.is_terminal();
                div()
                    .id("title-session-actions")
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new("title-session-menu")
                            .small()
                            .ghost()
                            .compact()
                            .size(px(24.0))
                            .px_0()
                            .tooltip(locale::text("Session actions", "会话操作", "會話操作"))
                            .icon(IconName::Ellipsis)
                            .dropdown_menu(move |menu, window, menu_cx| {
                                Self::build_title_session_menu(
                                    menu,
                                    session_id.clone(),
                                    session_title.clone(),
                                    pinned,
                                    can_clone_to_instance,
                                    deletion_pending,
                                    archive_pending,
                                    tool_states.clone(),
                                    strings,
                                    entity.clone(),
                                    window,
                                    menu_cx,
                                )
                            })
                            .anchor(Anchor::TopRight),
                    )
                    .into_any_element()
            });
        // The capability pill names what this session runs with. It sits with
        // the title rather than in the composer because the answer is part of
        // the session's identity, and it is read-only: a running attachment
        // does not re-register tools.
        let title_session_capabilities = selected_session
            .as_ref()
            .filter(|_| {
                show_session_context && self.ui_state.workbench.topbar_show_capability_pills
            })
            .and_then(|session| self.render_session_capability_pill(session, cx));
        // The ad-hoc split's own controls ride beside the focused session's
        // heading: merging returns the plain view, and closing drops the
        // focused pane.
        let title_ad_hoc_split_controls = ad_hoc_split_active.then(|| {
            h_flex()
                .id("title-ad-hoc-split-controls")
                .debug_selector(|| "title-ad-hoc-split-controls".to_string())
                .flex_none()
                .items_center()
                .gap_1()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Button::new("title-ad-hoc-split-merge")
                        .xsmall()
                        .ghost()
                        .compact()
                        .size(px(24.0))
                        .px_0()
                        .icon(sidebar_icon("icons/vibex/columns-2.svg"))
                        .tooltip(strings.sidebar_group_merge_panes)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.merge_session_group_panes(&PaneHostKey::AdHoc, cx)
                        })),
                )
                .child({
                    let availability = self.save_split_as_group_availability();
                    let reason = availability.disabled_reason();
                    Button::new("title-ad-hoc-split-save-group")
                        .xsmall()
                        .ghost()
                        .compact()
                        .size(px(24.0))
                        .px_0()
                        .icon(sidebar_icon("icons/vibex/layers.svg"))
                        .tooltip(reason.unwrap_or(locale::text(
                            "Save as group",
                            "存为会话组",
                            "存為會話組",
                        )))
                        .disabled(reason.is_some())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_ad_hoc_split_as_group(window, cx);
                        }))
                })
                .child(
                    Button::new("title-ad-hoc-split-close-pane")
                        .xsmall()
                        .ghost()
                        .compact()
                        .size(px(24.0))
                        .px_0()
                        .icon(Icon::new(IconName::Close).size(px(14.0)))
                        .tooltip(locale::text("Close pane", "关闭面板", "關閉面板"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_focused_ad_hoc_pane(cx);
                        })),
                )
                .into_any_element()
        });
        let floating_sheets = self.is_floating_sheets_style();
        let unified_right_style = self.is_unified_right_panel_style();
        let activity_rail_docked = self.left_activity_rail_docked(self.last_visibility);
        let sidebar_selected = if self.last_visibility.sidebar_docked {
            self.ui_state.workbench.sidebar_visible
        } else {
            self.sidebar_overlay_open
        };
        let sidebar_inline_open =
            self.last_visibility.sidebar_docked && self.ui_state.workbench.sidebar_visible;
        let sidebar_width = if activity_rail_docked {
            (LEFT_ACTIVITY_RAIL_WIDTH
                + if sidebar_inline_open {
                    self.sidebar_panel_width(self.last_visibility)
                } else {
                    0.0
                })
            .max(TITLE_BAR_COLLAPSED_SIDEBAR_WIDTH)
        } else if sidebar_inline_open {
            self.sidebar_panel_width(self.last_visibility)
        } else {
            TITLE_BAR_COLLAPSED_SIDEBAR_WIDTH
        };
        let can_go_back = self.navigation_history.can_go_back();
        let can_go_forward = self.navigation_history.can_go_forward();
        let sidebar_tooltip = if sidebar_selected {
            strings.collapse_sidebar
        } else {
            strings.expand_sidebar
        };
        // One glyph in both states: the rail beside it already shows whether the
        // sidebar is open, and the tooltip names the action.
        let sidebar_toggle_icon = Icon::default().path("icons/vibex/sidebar-left.svg");
        let is_linux = cfg!(target_os = "linux");
        let is_macos = cfg!(target_os = "macos");
        let is_web = cfg!(target_family = "wasm");
        let is_client_decorated = matches!(window.window_decorations(), Decorations::Client { .. });
        let drag_move = self.title_bar_drag_move.clone();
        let wide_window_controls = self.last_visibility.layout.viewport_width >= 760;
        // Which caption buttons exist is a platform decision: macOS and a
        // server-decorated Linux window draw none, Windows keeps its
        // system-backed trio, and a client-decorated Linux window follows the
        // desktop's own layout.
        let window_controls = window_control_layout(window);
        let window_controls_maximized = window.is_maximized();
        let window_radii = gpui_component::window_corner_radii(window, cx);
        let left_controls_over_frosted_sidebar =
            (sidebar_inline_open || activity_rail_docked || floating_sheets)
                && self.ui_state.appearance.sidebar_frosted_glass;
        let titlebar_sidebar_button_variant = if left_controls_over_frosted_sidebar {
            sidebar_ghost_variant(cx)
        } else {
            gpui_component::button::ButtonVariant::Ghost
        };
        let titlebar_right_button_variant =
            if floating_sheets && self.ui_state.appearance.sidebar_frosted_glass {
                sidebar_ghost_variant(cx)
            } else {
                gpui_component::button::ButtonVariant::Ghost
            };
        let show_history_buttons = self.ui_state.workbench.topbar_show_history_buttons;
        let agent_tab_open = !bot_mode && self.ui_state.workbench.active_tab == "agent";
        let unified_panel_open = unified_right_style && self.unified_right_panel_open();
        let unified_panel_has_signal = (self.ui_state.workbench.show_git_change_count
            && self.git_pending_commit_count > 0)
            || (!self.new_session_open
                && (has_managed_child_agent_delegations(&self.timeline.items)
                    || !self.child_agent_tabs.is_empty()
                    || self.selected_session_has_computer()
                    || self.selected_session_phone_device_id().is_some()));
        let show_app_update_entry =
            self.update_surfaces_enabled() && self.update_snapshot.state.should_show_update_entry();
        let show_agent_update_entry = self.agent_update_entry_visible();
        let show_update_entry = show_app_update_entry || show_agent_update_entry;
        let update_version = self
            .update_snapshot
            .state
            .release()
            .map(|release| release.version.to_string())
            .unwrap_or_default();
        let update_entry = show_update_entry.then(|| self.render_update_entry(&update_version, cx));

        // The bar floats above the shell instead of taking a row of it: every
        // column keeps its full height underneath, and each one that must not
        // underlap the chrome reserves `TITLE_BAR_HEIGHT` at its top. Only the
        // workbench end of the strip carries a surface — with no closing
        // hairline so the content's translucent top fade veil meets the chrome
        // seamlessly; the sidebar end stays transparent so the rail's own tone
        // reaches the window edge.
        div()
            .id("title-bar")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .flex_row()
            .items_center()
            .h(px(TITLE_BAR_HEIGHT))
            // Horizontal clipping keeps long titles inside the band, while the
            // update panel hangs below it and must stay visible.
            .overflow_x_hidden()
            .text_color(cx.theme().foreground)
            .when(is_linux, |this| {
                this.on_double_click(|_, window, _| window.zoom_window())
            })
            .when(is_macos, |this| {
                this.on_double_click(|_, window, _| window.titlebar_double_click())
            })
            .on_mouse_down_out({
                let drag_move = drag_move.clone();
                move |_, _, _| {
                    drag_move.set(false);
                }
            })
            .on_mouse_down(MouseButton::Left, {
                let drag_move = drag_move.clone();
                move |_, _, _| {
                    drag_move.set(true);
                }
            })
            .on_mouse_up(MouseButton::Left, {
                let drag_move = drag_move.clone();
                move |_, _, _| {
                    drag_move.set(false);
                }
            })
            .on_mouse_move(move |_, window, _| {
                if drag_move.replace(false) {
                    window.start_window_move();
                }
            })
            .when(!window_controls.left.is_empty(), |this| {
                let surface = resolve_window_controls_surface(
                    WindowControlSide::Left,
                    floating_sheets,
                    sidebar_inline_open,
                    activity_rail_docked,
                    self.ui_state.appearance.sidebar_frosted_glass,
                );
                let divider_color = theme::window_controls_divider_color(
                    &self.ui_state.appearance,
                    surface.frosted,
                    cx.theme().is_dark(),
                );
                this.child(workbench_window_controls(
                    WindowControlSide::Left,
                    &window_controls.left,
                    wide_window_controls,
                    window_controls_maximized,
                    surface,
                    divider_color,
                    window_radii,
                    cx,
                ))
            })
            .child(
                h_flex()
                    .min_w_0()
                    .h_full()
                    .flex_1()
                    .items_center()
                    .when(!is_web, |this| {
                        this.window_control_area(WindowControlArea::Drag).when(
                            is_linux && is_client_decorated,
                            |this| {
                                this.on_mouse_down(MouseButton::Right, |event, window, _| {
                                    window.show_window_menu(event.position)
                                })
                            },
                        )
                    })
                    .child(
                        h_flex()
                            .id("title-bar-sidebar")
                            .h_full()
                            .w(px(sidebar_width))
                            .flex_none()
                            .items_center()
                            // While the rail is open behind it, the cluster sits
                            // on the rail instead of owning a surface, so the
                            // rail's tone and seam run up through the band. A
                            // collapsed rail leaves that corner with no surface
                            // under it at all — and with a wallpaper behind the
                            // window, an unpainted band shows the image at full
                            // strength beside a washed one, which reads as a
                            // hole in the chrome. The collapsed segment
                            // therefore takes the same page the rest of the
                            // strip paints.
                            .when(
                                !sidebar_inline_open && !activity_rail_docked && !floating_sheets,
                                |this| {
                                    this.bg(cx.theme().background)
                                        .when(window_controls.left.is_empty(), |this| {
                                            this.rounded_tl(window_radii.top_left)
                                        })
                                },
                            )
                            .px(px(TITLE_BAR_CLUSTER_PAD))
                            .when(cfg!(target_os = "macos"), |this| this.pl(px(80.0)))
                            .child(
                                h_flex()
                                    .items_center()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(
                                        div()
                                            .id("toggle-sidebar-hover-trigger")
                                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                                this.handle_sidebar_hover(
                                                    SidebarHoverSource::TitleToggle,
                                                    *hovered,
                                                    cx,
                                                )
                                            }))
                                            .child(
                                                Button::new("toggle-sidebar")
                                                    .small()
                                                    .with_variant(titlebar_sidebar_button_variant)
                                                    .compact()
                                                    .size(px(TITLE_BAR_CONTROL_SIZE))
                                                    .px_0()
                                                    .tooltip(sidebar_tooltip)
                                                    .child(
                                                        sidebar_toggle_icon.size(px(
                                                            TITLE_BAR_CONTROL_ICON_SIZE,
                                                        )),
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.toggle_sidebar(cx)
                                                    })),
                                            ),
                                    )
                                    .when(show_history_buttons, |this| {
                                        this.child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(TITLE_BAR_CONTROL_GAP))
                                                .ml(px(TITLE_BAR_GROUP_GAP))
                                                .when(activity_rail_docked && !is_macos, |row| {
                                                    row.pl(px(8.0))
                                                })
                                                .child(crate::animated_icon::hover_icon_wrapper(
                                                    "titlebar-icon:navigate-back",
                                                    cx.entity_id(),
                                                    Button::new("navigate-back")
                                                        .small()
                                                        .with_variant(
                                                            titlebar_sidebar_button_variant,
                                                        )
                                                        .compact()
                                                        .size(px(TITLE_BAR_CONTROL_SIZE))
                                                        .px_0()
                                                        .tooltip(strings.go_back)
                                                        .disabled(!can_go_back)
                                                        .child(
                                                            crate::animated_icon::AnimatedIcon::new(
                                                                crate::animated_icon::AnimatedIconKind::ArrowLeft,
                                                                if can_go_back {
                                                                    motion::icon_hover_t(
                                                                        "titlebar-icon:navigate-back",
                                                                    )
                                                                } else {
                                                                    0.0
                                                                },
                                                            )
                                                            .size(px(TITLE_BAR_CONTROL_ICON_SIZE)),
                                                        )
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.navigate_back(window, cx);
                                                            },
                                                        )),
                                                ))
                                                .child(crate::animated_icon::hover_icon_wrapper(
                                                    "titlebar-icon:navigate-forward",
                                                    cx.entity_id(),
                                                    Button::new("navigate-forward")
                                                        .small()
                                                        .with_variant(
                                                            titlebar_sidebar_button_variant,
                                                        )
                                                        .compact()
                                                        .size(px(TITLE_BAR_CONTROL_SIZE))
                                                        .px_0()
                                                        .tooltip(strings.go_forward)
                                                        .disabled(!can_go_forward)
                                                        .child(
                                                            crate::animated_icon::AnimatedIcon::new(
                                                                crate::animated_icon::AnimatedIconKind::ArrowRight,
                                                                if can_go_forward {
                                                                    motion::icon_hover_t(
                                                                        "titlebar-icon:navigate-forward",
                                                                    )
                                                                } else {
                                                                    0.0
                                                                },
                                                            )
                                                            .size(px(TITLE_BAR_CONTROL_ICON_SIZE)),
                                                        )
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.navigate_forward(window, cx);
                                                            },
                                                        )),
                                                )),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("title-bar-main")
                            .h_full()
                            .min_w_0()
                            .flex_1()
                            .justify_center()
                            .gap_0()
                            .py_1()
                            .px_3()
                            // The workbench end of the strip owns its surface in
                            // Tiled mode, while FloatingSheets lets the Desk shine through.
                            .when(!floating_sheets, |this| {
                                this.bg(cx.theme().background)
                                    .when(window_controls.right.is_empty(), |inner| {
                                        inner.rounded_tr(window_radii.top_right)
                                    })
                            })
                            .text_color(cx.theme().foreground)
                            .when(management_open, |this| {
                                let picker = self.build_instance_scope_picker_snapshot();
                                this.child(
                                    h_flex()
                                        .min_w_0()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            h_flex()
                                                .size(px(24.0))
                                                .flex_none()
                                                .items_center()
                                                .justify_center()
                                                .rounded(px(6.0))
                                                .bg(cx.theme().primary.opacity(0.08))
                                                .child(
                                                    Icon::default()
                                                        .path("icons/vibex/extensions.svg")
                                                        .size(px(14.0))
                                                        .text_color(cx.theme().primary),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_sm()
                                                .font_medium()
                                                .child(strings.sidebar_providers),
                                        )
                                        .when(picker.visible, |row| {
                                            row.child(self.render_instance_scope_picker_bar(
                                                "management-instance-scope-picker",
                                                &picker,
                                                cx,
                                            ))
                                        }),
                                )
                            })
                            .when(usage_open, |this| {
                                let show_usage_filter = !self.runtime_registry.runtimes.is_empty();
                                this.child(
                                    h_flex()
                                        .min_w_0()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            h_flex()
                                                .min_w_0()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    h_flex()
                                                        .size(px(24.0))
                                                        .flex_none()
                                                        .items_center()
                                                        .justify_center()
                                                        .rounded(px(6.0))
                                                        .bg(cx.theme().primary.opacity(0.08))
                                                        .child(
                                                            Icon::default()
                                                                .path("icons/vibex/speedometer.svg")
                                                                .size(px(15.0))
                                                                .text_color(cx.theme().primary),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .child(locale::text(
                                                            "Usage Statistics",
                                                            "用量统计",
                                                            "用量統計",
                                                        )),
                                                )
                                                .when(show_usage_filter, |row| {
                                                    row.child(
                                                        self.render_usage_runtime_filter_bar(cx),
                                                    )
                                                }),
                                        ),
                                )
                            })
                            .when(forge_open, |this| {
                                let picker = self.build_instance_scope_picker_snapshot();
                                this.child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .child(
                                            h_flex()
                                                .id("title-forge-heading")
                                                .min_w_0()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    h_flex()
                                                        .size(px(24.0))
                                                        .flex_none()
                                                        .items_center()
                                                        .justify_center()
                                                        .rounded(px(6.0))
                                                        .bg(cx.theme().primary.opacity(0.08))
                                                        .child(
                                                            Icon::default()
                                                                .path("icons/vibex/git-branch.svg")
                                                                .size(px(15.0))
                                                                .text_color(cx.theme().primary),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .child(locale::text(
                                                            "Repo Hub",
                                                            "仓库中心",
                                                            "倉庫中心",
                                                        )),
                                                )
                                                .when(picker.visible, |row| {
                                                    row.child(self.render_instance_scope_picker_bar(
                                                        "forge-instance-scope-picker",
                                                        &picker,
                                                        cx,
                                                    ))
                                                }),
                                        ),
                                )
                            })
                            // An ad-hoc split has no name of its own, so the
                            // band keeps naming the session whose pane holds
                            // the keyboard; only a group replaces the heading.
                            // `title-bar-main` is a `v_flex`, so the heading
                            // and the ad-hoc split's controls must share one
                            // horizontal row to stay on a single line.
                            .when(
                                show_session_context && active_session_group.is_none(),
                                |this| {
                                    let rename_session_id = active_session_id.clone();
                                    this.child(
                                        h_flex()
                                            .id("title-session-row")
                                            .min_w_0()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                h_flex()
                                                    .id("title-session-heading")
                                                    .debug_selector(|| {
                                                        "title-session-heading".to_string()
                                                    })
                                                    .w_auto()
                                                    .min_w_0()
                                                    .max_w(px(TITLE_BAR_SESSION_TITLE_MAX_WIDTH
                                                        + TITLE_BAR_SESSION_HEADING_EXTRA_WIDTH))
                                                    .items_center()
                                                    .gap(px(1.0))
                                                    .when(!title_session_renaming, |this| {
                                                        this.child(
                                                            div()
                                                                .id("title-session-title")
                                                                .debug_selector(|| {
                                                                    "title-session-title"
                                                                        .to_string()
                                                                })
                                                                .min_w_0()
                                                                .max_w(px(
                                                                    TITLE_BAR_SESSION_TITLE_MAX_WIDTH,
                                                                ))
                                                                .truncate()
                                                                .text_sm()
                                                                .font_medium()
                                                                .when(
                                                                    rename_session_id.is_some(),
                                                                    |this| {
                                                                        this.cursor_pointer()
                                                                            .on_mouse_down(
                                                                                MouseButton::Left,
                                                                                |_, _, cx| {
                                                                                    cx.stop_propagation()
                                                                                },
                                                                            )
                                                                            .on_click(cx.listener(
                                                                                move |this,
                                                                                      event: &ClickEvent,
                                                                                      window,
                                                                                      cx| {
                                                                                    if event.click_count()
                                                                                        >= 2
                                                                                        && let Some(
                                                                                            session_id,
                                                                                        ) =
                                                                                            rename_session_id
                                                                                                .clone()
                                                                                    {
                                                                                        cx.stop_propagation();
                                                                                        this.begin_title_session_rename(
                                                                                            session_id,
                                                                                            window,
                                                                                            cx,
                                                                                        );
                                                                                    }
                                                                                },
                                                                            ))
                                                                    },
                                                                )
                                                                .child(session_title),
                                                        )
                                                    })
                                                    .when(title_session_renaming, |this| {
                                                        this.child(
                                                            h_flex()
                                                                .id("title-session-rename")
                                                                .debug_selector(|| {
                                                                    "title-session-rename"
                                                                        .to_string()
                                                                })
                                                                .items_center()
                                                                .gap_1()
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    |_, _, cx| cx.stop_propagation(),
                                                                )
                                                                .on_key_down(cx.listener(
                                                                    Self::on_sidebar_rename_key_down,
                                                                ))
                                                                .child(
                                                                    Input::new(
                                                                        &self.sidebar_rename_input,
                                                                    )
                                                                    .small()
                                                                    .h(px(24.0))
                                                                    .w(px(
                                                                        TITLE_BAR_SESSION_TITLE_MAX_WIDTH,
                                                                    ))
                                                                    .min_w(px(160.0))
                                                                    .disabled(
                                                                        self.agent_action_pending,
                                                                    ),
                                                                )
                                                                .when_some(
                                                                    title_session_rename_error,
                                                                    |this, error| {
                                                                        this.child(
                                                                            div()
                                                                                .text_xs()
                                                                                .text_color(
                                                                                    cx.theme()
                                                                                        .danger,
                                                                                )
                                                                                .child(
                                                                                    locale::localize_error_message(
                                                                                        &error,
                                                                                    ),
                                                                                ),
                                                                        )
                                                                    },
                                                                ),
                                                        )
                                                    })
                                                    .when_some(
                                                        title_session_capabilities,
                                                        |this, pill| this.child(pill),
                                                    )
                                                    .when_some(title_session_menu, |this, menu| {
                                                        this.child(menu)
                                                    }),
                                            )
                                            .when_some(
                                                title_ad_hoc_split_controls,
                                                |this, controls| this.child(controls),
                                            ),
                                    )
                                },
                            )
                            // The group's own heading: the icon, the name, the
                            // live count and the merge action, all in the band
                            // the single session used to spend on one title.
                            .when_some(active_session_group.clone(), |this, (group_id, group)| {
                                let merge_host = PaneHostKey::Group(group_id);
                                let can_merge = group.pane_layout.tree.pane_count() > 1;
                                this.child(
                                    h_flex()
                                        .id("title-session-group-heading")
                                        .min_w_0()
                                        .flex_none()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            sidebar_icon("icons/vibex/layers.svg")
                                                .size(px(14.0))
                                                .text_color(cx.theme().muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .id("title-session-group-name")
                                                .min_w_0()
                                                .max_w(px(TITLE_BAR_SESSION_TITLE_MAX_WIDTH))
                                                .truncate()
                                                .text_sm()
                                                .font_medium()
                                                .child(group.name.clone()),
                                        )
                                        .children(self.render_session_group_team_status(&group, cx))
                                        .child(
                                            div()
                                                .flex_none()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .child(
                                                    Button::new("title-session-group-merge")
                                                        .xsmall()
                                                        .ghost()
                                                        .compact()
                                                        .size(px(24.0))
                                                        .px_0()
                                                        .icon(sidebar_icon(
                                                            "icons/vibex/columns-2.svg",
                                                        ))
                                                        .tooltip(strings.sidebar_group_merge_panes)
                                                        .disabled(!can_merge)
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.merge_session_group_panes(
                                                                    &merge_host,
                                                                    cx,
                                                                )
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .h_full()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .px_2()
                            // Carries the strip's surface to the window edge in
                            // Tiled mode; FloatingSheets sits transparently on the Desk.
                            .when(!floating_sheets, |this| this.bg(cx.theme().background))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when_some(update_entry, |this, entry| this.child(entry))
                            .when(show_surface_refresh, |this| {
                                this.child(crate::animated_icon::hover_icon_wrapper(
                                    "titlebar-icon:surface-refresh",
                                    cx.entity_id(),
                                    Button::new("title-surface-refresh")
                                        .small()
                                        .with_variant(titlebar_right_button_variant)
                                        .compact()
                                        .size(px(32.0))
                                        .px_0()
                                        .loading(surface_refresh_loading)
                                        .tooltip(locale::text("Refresh", "刷新", "重新整理"))
                                        .when(!surface_refresh_loading, |btn| {
                                            btn.child(
                                                crate::animated_icon::AnimatedIcon::for_hover_key(
                                                    crate::animated_icon::AnimatedIconKind::RotateCcw,
                                                    "titlebar-icon:surface-refresh",
                                                )
                                                .size(px(16.0)),
                                            )
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if management_open {
                                                this.management_view.update(cx, |management, cx| {
                                                    management.trigger_manual_refresh(cx)
                                                });
                                            } else if usage_open {
                                                this.usage_view
                                                    .update(cx, |usage, cx| usage.refresh(cx));
                                            } else if forge_open {
                                                this.forge_hub_view
                                                    .update(cx, |hub, cx| hub.refresh(cx));
                                            } else if workflows_open {
                                                this.workflow_flowchart_view
                                                    .update(cx, |wf, cx| wf.refresh(cx));
                                            }
                                        })),
                                ))
                            })
                            .child(crate::animated_icon::hover_icon_wrapper(
                                "titlebar-icon:search",
                                cx.entity_id(),
                                Button::new("open-command-palette")
                                    .small()
                                    .with_variant(titlebar_right_button_variant)
                                    .compact()
                                    .size(px(32.0))
                                    .px_0()
                                    .tooltip(strings.command_palette_open)
                                    .child(
                                        crate::animated_icon::AnimatedIcon::for_hover_key(
                                            crate::animated_icon::AnimatedIconKind::Search,
                                            "titlebar-icon:search",
                                        )
                                        .size(px(18.0)),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_command_palette(window, cx)
                                    })),
                            ))
                            .child(
                                div()
                                    .id("pair-mobile-hover")
                                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                        motion::set_hover(
                                            "titlebar-icon:mobile-pair",
                                            *hovered,
                                            cx.reduce_motion(),
                                            cx.entity_id(),
                                        );
                                        if this.pair_button_hovered != *hovered {
                                            this.pair_button_hovered = *hovered;
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        Button::new("pair-mobile")
                                            .small()
                                            .with_variant(titlebar_right_button_variant)
                                            .compact()
                                            .size(px(32.0))
                                            .px_0()
                                            .tooltip(strings.pair_mobile)
                                            .child(mobile_pair_icon(self.pair_button_hovered, cx))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_pairing(window, cx)
                                            })),
                                    ),
                            )
                            .when(agent_tab_open && unified_right_style, |this| {
                                this.child(
                                    div()
                                        .relative()
                                        .child(
                                            Button::new("title-toggle-right-workbench")
                                                .small()
                                                .with_variant(titlebar_right_button_variant)
                                                .compact()
                                                .size(px(32.0))
                                                .px_0()
                                                .selected(unified_panel_open)
                                                .tooltip(if unified_panel_open {
                                                    locale::text(
                                                        "Collapse workbench panel",
                                                        "收起右侧集成面板",
                                                        "收起右側整合面板",
                                                    )
                                                } else {
                                                    locale::text(
                                                        "Open workbench panel",
                                                        "打开右侧集成面板",
                                                        "開啟右側整合面板",
                                                    )
                                                })
                                                .child(
                                                    Icon::default()
                                                        .path("icons/vibex/sidebar-right.svg")
                                                        .size(px(17.0)),
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.toggle_unified_right_panel(cx)
                                                })),
                                        )
                                        .when(unified_panel_has_signal && !unified_panel_open, |el| {
                                            el.child(
                                                div()
                                                    .absolute()
                                                    .top(px(5.0))
                                                    .right(px(5.0))
                                                    .size(px(6.0))
                                                    .rounded_full()
                                                    .bg(cx.theme().primary),
                                            )
                                        }),
                                )
                            })
                            .when(!activity_rail_docked, |this| {
                                this.child(crate::animated_icon::hover_icon_wrapper(
                                    "titlebar-icon:settings",
                                    cx.entity_id(),
                                    Button::new("open-settings")
                                        .small()
                                        .with_variant(titlebar_right_button_variant)
                                        .compact()
                                        .size(px(32.0))
                                        .px_0()
                                        .tooltip(strings.open_settings)
                                        .child(
                                            crate::animated_icon::AnimatedIcon::for_hover_key(
                                                crate::animated_icon::AnimatedIconKind::Settings,
                                                "titlebar-icon:settings",
                                            )
                                            .size(px(18.0)),
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_settings(window, cx)
                                        })),
                                ))
                            }),
                    ),
            )
            .when(!window_controls.right.is_empty(), |this| {
                let surface = resolve_window_controls_surface(
                    WindowControlSide::Right,
                    floating_sheets,
                    sidebar_inline_open,
                    activity_rail_docked,
                    self.ui_state.appearance.sidebar_frosted_glass,
                );
                let divider_color = theme::window_controls_divider_color(
                    &self.ui_state.appearance,
                    surface.frosted,
                    cx.theme().is_dark(),
                );
                this.child(workbench_window_controls(
                    WindowControlSide::Right,
                    &window_controls.right,
                    wide_window_controls,
                    window_controls_maximized,
                    surface,
                    divider_color,
                    window_radii,
                    cx,
                ))
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn build_title_session_menu(
        mut menu: PopupMenu,
        session_id: VibexSessionId,
        session_title: String,
        pinned: bool,
        can_clone_to_instance: bool,
        deletion_pending: bool,
        archive_pending: bool,
        tool_states: Vec<SessionToolState>,
        strings: &'static Strings,
        entity: WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let menu_entity = cx.entity();
        let _ = entity.update(cx, |this, cx| this.begin_sidebar_menu_hover(cx));
        Self::hold_sidebar_hover_preview_for_menu(&menu_entity, &entity, window, cx);
        let rename_entity = entity.clone();
        let pin_entity = entity.clone();
        let details_entity = entity.clone();
        let clone_entity = entity.clone();
        let archive_entity = entity.clone();
        let bot_entity = entity.clone();
        let delete_entity = entity;
        let rename_id = session_id.clone();
        let pin_id = session_id.clone();
        let details_id = session_id.clone();
        let clone_id = session_id.clone();
        let archive_id = session_id.clone();
        let bot_session_id = session_id.clone();
        let delete_id = session_id;
        let delete_label = strings.sidebar_delete;
        let pin_label = if pinned {
            strings.sidebar_unpin
        } else {
            strings.sidebar_pin
        };

        menu = menu
            .min_w(px(TITLE_BAR_SESSION_MENU_WIDTH))
            .max_w(px(TITLE_BAR_SESSION_MENU_WIDTH))
            .item(PopupMenuItem::label(session_title))
            .separator()
            .item(
                PopupMenuItem::new(strings.sidebar_rename)
                    .icon(sidebar_icon("icons/vibex/pencil.svg"))
                    .on_click(move |_, window, cx| {
                        let _ = rename_entity.update(cx, |this, cx| {
                            this.begin_title_session_rename(rename_id.clone(), window, cx)
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(pin_label)
                    .icon(sidebar_icon("icons/vibex/pin.svg"))
                    .on_click(move |_, _, cx| {
                        let _ =
                            pin_entity.update(cx, |this, cx| this.toggle_session_pin(&pin_id, cx));
                    }),
            )
            .item(
                PopupMenuItem::new(locale::text(
                    "Session details & shortcuts",
                    "会话详情与快捷键",
                    "會話詳情與快捷鍵",
                ))
                .icon(Icon::new(IconName::PanelRight))
                .on_click(move |_, window, cx| {
                    let _ = details_entity.update(cx, |this, cx| {
                        this.open_session_inspector_sheet(details_id.clone(), window, cx)
                    });
                }),
            );
        if can_clone_to_instance {
            menu = menu.item(
                PopupMenuItem::new(locale::text(
                    "Clone to Instance",
                    "克隆到其他实例",
                    "複製到其他執行個體",
                ))
                .icon(Icon::new(IconName::Copy))
                .disabled(deletion_pending || archive_pending)
                .on_click(move |_, window, cx| {
                    let _ = clone_entity.update(cx, |this, cx| {
                        this.open_session_clone_dialog(
                            session_clone::CloneSourceRequest::Sessions(vec![clone_id.clone()]),
                            window,
                            cx,
                        );
                    });
                }),
            );
        }
        menu = Self::append_bot_session_handover_menu_items(
            menu,
            bot_session_id,
            bot_entity,
            window,
            cx,
        );
        menu = menu
            .separator()
            // A read-only group, not a command: these are the session's
            // answers, and the session cannot change them while it runs.
            .item(
                PopupMenuItem::label(locale::text("Session tools", "会话能力", "會話能力"))
                    .disabled(true),
            );
        for tool_state in tool_states {
            let (icon, label) = match tool_state.tool {
                AgentBuiltinTool::Browser => (
                    sidebar_icon("icons/vibex/globe.svg"),
                    locale::text("Browser tools", "浏览器工具", "瀏覽器工具"),
                ),
                AgentBuiltinTool::Computer => (
                    sidebar_icon("icons/vibex/monitor.svg"),
                    locale::text("Computer use", "电脑操作", "電腦操作"),
                ),
                AgentBuiltinTool::Phone => (
                    sidebar_icon("icons/vibex/smartphone.svg"),
                    locale::text("Phone control", "手机控制", "手機控制"),
                ),
            };
            let label_state = match &tool_state.availability {
                SessionToolAvailability::Unavailable(_) => {
                    locale::text("Unavailable", "不可用", "不可用")
                }
                SessionToolAvailability::Available if tool_state.enabled => {
                    locale::text("On", "已启用", "已啟用")
                }
                SessionToolAvailability::Available => locale::text("Off", "未启用", "未啟用"),
            };
            menu = menu.item(PopupMenuItem::new(format!("{label} · {label_state}")).icon(icon));
        }
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(locale::text("Archive", "归档", "封存"))
                    .icon(sidebar_icon("icons/vibex/package.svg"))
                    .disabled(archive_pending)
                    .on_click(move |_, _, cx| {
                        let _ = archive_entity
                            .update(cx, |this, cx| this.archive_session(archive_id.clone(), cx));
                    }),
            )
            .item(
                PopupMenuItem::new(delete_label)
                    .icon(sidebar_icon("icons/vibex/trash-2.svg"))
                    .disabled(deletion_pending)
                    .on_click(move |_, window, cx| {
                        let _ = delete_entity.update(cx, |this, cx| {
                            this.confirm_delete_session(delete_id.clone(), window, cx)
                        });
                    }),
            );
        menu
    }

    /// Opens a native GPUI Kit `Sheet` drawer summarizing the active session's
    /// workspace, runtime, enabled tools, and core keyboard shortcuts.
    pub(in crate::app) fn open_session_inspector_sheet(
        &mut self,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.registered_session(session_id.as_str()).cloned() else {
            return;
        };
        let title = if session.title.trim().is_empty() {
            agent_session_fallback_title(&session.agent_id)
        } else {
            session.title.clone()
        };
        let agent_name = self.session_agent_label(session.id.as_str());
        let workspace_path = self
            .workspaces
            .iter()
            .find(|(_, workspace)| workspace.id == session.workspace_id)
            .map(|(_, workspace)| workspace.root_path.clone())
            .unwrap_or_else(|| session.workspace_id.as_str().to_string());
        let tool_rows: Vec<(&'static str, &'static str, bool)> = self
            .session_tool_states(&session)
            .into_iter()
            .map(|state| {
                let name = match state.tool {
                    AgentBuiltinTool::Browser => {
                        locale::text("Browser tools", "浏览器工具", "瀏覽器工具")
                    }
                    AgentBuiltinTool::Computer => {
                        locale::text("Computer use", "电脑操作", "電腦操作")
                    }
                    AgentBuiltinTool::Phone => {
                        locale::text("Phone control", "手机控制", "手機控制")
                    }
                };
                let status = match &state.availability {
                    SessionToolAvailability::Unavailable(_) => {
                        locale::text("Unavailable", "不可用", "不可用")
                    }
                    SessionToolAvailability::Available if state.enabled => {
                        locale::text("On", "已启用", "已啟用")
                    }
                    SessionToolAvailability::Available => locale::text("Off", "未启用", "未啟用"),
                };
                (name, status, state.is_active())
            })
            .collect();
        let shortcuts: [(&'static str, &'static str); 7] = [
            (
                locale::text("New session", "新建会话", "新增會話"),
                if cfg!(target_os = "macos") {
                    "⌘N"
                } else {
                    "Ctrl+N"
                },
            ),
            (
                locale::text("Command palette", "命令面板", "命令面板"),
                if cfg!(target_os = "macos") {
                    "⌘K / ⌘⇧P"
                } else {
                    "Ctrl+K / Ctrl+Shift+P"
                },
            ),
            (
                locale::text("Toggle sidebar", "切换侧边栏", "切換側邊欄"),
                if cfg!(target_os = "macos") {
                    "⌘B"
                } else {
                    "Ctrl+B"
                },
            ),
            (
                locale::text("Toggle editor preview", "切换编辑器面板", "切換編輯器面板"),
                if cfg!(target_os = "macos") {
                    "⌘⇧E"
                } else {
                    "Ctrl+Shift+E"
                },
            ),
            (
                locale::text(
                    "Split pane right / down",
                    "向右 / 向下分屏",
                    "向右 / 向下分割",
                ),
                if cfg!(target_os = "macos") {
                    "⌘D / ⌘⇧D"
                } else {
                    "Ctrl+D / Ctrl+Shift+D"
                },
            ),
            (
                locale::text("Focus next / previous pane", "切换焦点分屏", "切換焦點分割"),
                if cfg!(target_os = "macos") {
                    "⌘] / ⌘["
                } else {
                    "Ctrl+] / Ctrl+["
                },
            ),
            (
                locale::text(
                    "Approve / deny permission",
                    "批准 / 拒绝权限请求",
                    "核准 / 拒絕權限請求",
                ),
                "Y / N",
            ),
        ];

        window.open_sheet(cx, move |sheet, _, cx| {
            let mut body = v_flex()
                .w_full()
                .gap_4()
                .child(
                    theme::grouped_card(cx)
                        .p_3()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text("Session", "会话信息", "會話資訊")),
                        )
                        .child(
                            v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .text_color(cx.theme().foreground)
                                        .child(title.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!(
                                            "{}: {agent_name}",
                                            locale::text("Agent", "Agent", "Agent")
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(cx.theme().muted_foreground)
                                        .child(workspace_path.clone()),
                                ),
                        ),
                )
                .child({
                    let mut card = theme::grouped_card(cx).p_3().gap_2().child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text("Session tools", "会话能力", "會話能力")),
                    );
                    for &(name, status, active) in &tool_rows {
                        card = card.child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .child(div().text_color(cx.theme().foreground).child(name))
                                .child(
                                    div()
                                        .font_medium()
                                        .text_color(if active {
                                            cx.theme().success
                                        } else {
                                            cx.theme().muted_foreground
                                        })
                                        .child(status),
                                ),
                        );
                    }
                    card
                });

            let mut shortcut_card = theme::grouped_card(cx).p_3().gap_2().child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text(
                        "Keyboard shortcuts",
                        "常用快捷键",
                        "常用快捷鍵",
                    )),
            );
            for (action_label, keycap) in shortcuts {
                shortcut_card = shortcut_card.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .child(div().text_color(cx.theme().foreground).child(action_label))
                        .child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .py(px(1.5))
                                .rounded_sm()
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(cx.theme().background)
                                .font_family(cx.theme().mono_font_family.clone())
                                .font_features(tabular_numerals())
                                .text_size(px(10.5))
                                .text_color(cx.theme().muted_foreground)
                                .child(keycap),
                        ),
                );
            }
            body = body.child(shortcut_card);

            sheet
                .title(locale::text(
                    "Session details & shortcuts",
                    "会话详情与快捷键",
                    "會話詳情與快捷鍵",
                ))
                .size(px(400.0))
                .child(body)
        });
    }

    /// The funnel's filter surface: persistent checkboxes, not a one-shot menu.
    ///
    /// A menu can only hand back the last clicked item because it dismisses on
    /// every activation. The sidebar needs several postures at once, so this
    /// control is a popover that stays open while its rows are checked. "All
    /// sessions" is the empty set: choosing it clears the other rows, and
    /// clearing the last posture falls back to it.
    pub(in crate::app) fn render_sidebar_session_filter_popover(
        &mut self,
        filters: SidebarSessionFilters,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.weak_entity();
        let trigger = Button::new("sidebar-session-filter")
            .small()
            .with_variant(sidebar_ghost_variant(cx))
            .compact()
            .w(px(28.0))
            .h(px(28.0))
            .p(px(0.0))
            .when(filters.narrowed(), |button| button.selected(true))
            .child(
                crate::animated_icon::AnimatedIcon::for_hover_key(
                    crate::animated_icon::AnimatedIconKind::Funnel,
                    "sidebar-toolbar-icon:filter",
                )
                .size(px(14.0)),
            )
            .tooltip(locale::text("Filter sessions", "筛选会话", "篩選會話"))
            .accessibility_label(locale::text("Filter sessions", "筛选会话", "篩選會話"));

        let all_entity = entity.clone();
        let all_row = Checkbox::new("sidebar-session-filter-all")
            .small()
            .w_full()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .checked(!filters.narrowed())
            .label(SidebarSessionFilters::all_label())
            .hover(|style| style.bg(cx.theme().sidebar_accent.opacity(0.35)))
            .on_click(move |_, _, cx| {
                let _ = all_entity.update(cx, |this, cx| this.clear_sidebar_session_filters(cx));
            });

        let show_control_scope_filters = self.ui_state.bot_sidebar.enabled
            || self.bot_shell.has_any_bot_linked_sessions()
            || self.sidebar_mirrors.has_any_bot_linked_sessions()
            || filters.contains(SidebarSessionFilter::UserSessions)
            || filters.contains(SidebarSessionFilter::BotSessions);
        let mut rows: Vec<AnyElement> = Vec::with_capacity(SidebarSessionFilter::ALL.len() + 1);
        for filter in SidebarSessionFilter::ALL {
            if filter.is_control_scope() && !show_control_scope_filters {
                continue;
            }
            if show_control_scope_filters && filter == SidebarSessionFilter::Running {
                rows.push(
                    div()
                        .mx_1()
                        .my_1()
                        .h(px(1.0))
                        .bg(cx.theme().border.opacity(0.60))
                        .into_any_element(),
                );
            }
            let entity = entity.clone();
            rows.push(
                Checkbox::new(SharedString::from(format!(
                    "sidebar-session-filter-{filter:?}"
                )))
                .small()
                .w_full()
                .px_2()
                .py_1()
                .rounded(px(6.0))
                .checked(filters.contains(filter))
                .label(filter.label())
                .hover(|style| style.bg(cx.theme().sidebar_accent.opacity(0.35)))
                .on_click(move |checked, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.toggle_sidebar_session_filter(filter, *checked, cx)
                    });
                })
                .into_any_element(),
            );
        }

        let sort = self.ui_state.sidebar.session_sort;
        let sort_entity = entity.clone();
        let sort_group = RadioGroup::new("sidebar-session-sort")
            .selected_index(Some(
                SidebarSessionSort::ALL
                    .iter()
                    .position(|candidate| *candidate == sort)
                    .unwrap_or_default(),
            ))
            .on_click(move |index, _, cx| {
                let Some(sort) = SidebarSessionSort::ALL.get(*index).copied() else {
                    return;
                };
                let _ = sort_entity.update(cx, |this, cx| this.set_sidebar_session_sort(sort, cx));
            })
            .children(SidebarSessionSort::ALL.map(|option| {
                Radio::new(SharedString::from(format!(
                    "sidebar-session-sort-{option:?}"
                )))
                .small()
                .w_full()
                .px_2()
                .py_1()
                .rounded(px(6.0))
                .label(sidebar_session_sort_label(option))
                .hover(|style| style.bg(cx.theme().sidebar_accent.opacity(0.35)))
            }));

        let panel = v_flex()
            .w(px(184.0))
            .gap(px(2.0))
            .child(
                div()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .font_medium()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text("Show sessions", "显示会话", "顯示會話")),
            )
            .child(all_row)
            .child(
                div()
                    .mx_1()
                    .my_1()
                    .h(px(1.0))
                    .bg(cx.theme().border.opacity(0.60)),
            )
            .children(rows)
            .child(
                div()
                    .mx_1()
                    .my_1()
                    .h(px(1.0))
                    .bg(cx.theme().border.opacity(0.60)),
            )
            .child(
                div()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .font_medium()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text("Sort by", "排序", "排序")),
            )
            .child(sort_group);

        Popover::new("sidebar-session-filter-popover")
            .anchor(Anchor::TopRight)
            .appearance(false)
            // The popover occludes the floating sidebar, which reports the
            // pointer as gone; latch the hover preview exactly as the column's
            // menus do so it does not slide away under an open filter.
            .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                if *open {
                    this.begin_sidebar_menu_hover(cx);
                } else {
                    this.end_sidebar_menu_hover(window, cx);
                }
            }))
            .trigger(trigger)
            .child(
                v_flex()
                    .w(px(200.0))
                    .gap(px(2.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme::popover_border_color(cx.theme()))
                    .bg(cx.theme().popover)
                    .p_2()
                    .shadow_lg()
                    .text_color(cx.theme().popover_foreground)
                    .child(panel),
            )
            .into_any_element()
    }

    pub(in crate::app) fn capture_sidebar_shell_snapshot(
        &mut self,
        cx: &mut Context<Self>,
    ) -> SidebarShellSnapshot {
        let bot_mode = self.ui_state.bot_sidebar.enabled && self.bot_shell.bot_mode;
        let frosted_glass = self.sidebar_uses_transparent_desk_plate();
        let header_view = self.ensure_sidebar_header_view(cx);
        let hover_backdrop_view = self.ensure_sidebar_hover_backdrop_view(cx);
        let list_view = self.ensure_sidebar_list_view(cx);
        SidebarShellSnapshot {
            bot_mode,
            frosted_glass,
            header_view,
            hover_backdrop_view,
            list_view,
            sidebar_scroll: self.sidebar_scroll.clone(),
        }
    }

    pub(in crate::app) fn render_agent_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bot_mode = self.ui_state.bot_sidebar.enabled && self.bot_shell.bot_mode;
        let frosted_glass = self.sidebar_uses_transparent_desk_plate();
        if bot_mode {
            return v_flex()
                .id("agent-sidebar")
                .size_full()
                .min_w_0()
                .overflow_hidden()
                .when(!frosted_glass, |this| this.bg(cx.theme().sidebar))
                .text_color(cx.theme().sidebar_foreground)
                .child(self.ensure_sidebar_header_view(cx))
                .child(self.render_bot_nsh_sidebar(window, cx))
                .into_any_element();
        }
        v_flex()
            .id("agent-sidebar")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .when(!frosted_glass, |this| this.bg(cx.theme().sidebar))
            .text_color(cx.theme().sidebar_foreground)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_sidebar_rename_on_blur(cx)),
            )
            .child(self.ensure_sidebar_header_view(cx))
            .child(
                div()
                    .id("sidebar-session-list-container")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(self.ensure_sidebar_hover_backdrop_view(cx)),
                    )
                    .child(
                        self.ensure_sidebar_list_view(cx)
                            .cached(StyleRefinement::default().size_full()),
                    )
                    // The bar rides on the container, not on the list it
                    // scrolls: a bar inside the scrolling node moves with the
                    // rows and leaves the viewport. Keeping the bar outside
                    // `SidebarListView` also keeps scroll-offset reads out of
                    // `SidebarListView`'s dependencies so `gpui-fast`'s
                    // `splice_cached` can splice running row shimmers in place.
                    .pinned_scrollbar(&self.sidebar_scroll, ScrollbarAxis::Vertical),
            )
            .into_any_element()
    }

    pub(in crate::app) fn visible_sidebar_top_nav_items(&self) -> Vec<SidebarTopNavItem> {
        let workflows_enabled = self.ui_state.developer.workflows_beta;
        SidebarTopNavItem::normalize_order(&self.ui_state.sidebar.top_nav_order)
            .into_iter()
            .filter(|&item| {
                (item != SidebarTopNavItem::Workflows || workflows_enabled)
                    && !self.ui_state.sidebar.is_top_nav_item_hidden(item)
            })
            .collect()
    }

    pub(in crate::app) fn update_sidebar_top_nav_drop_target(
        &mut self,
        next: Option<SidebarTopNavDropTarget>,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_top_nav_drop_target != next {
            self.sidebar_top_nav_drop_target = next;
            cx.notify();
        }
    }
}
