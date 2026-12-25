use super::*;

/// Releases a drain slot even when the drain task is cancelled.
///
/// The guard carries the generation it claimed: a cancelled task must free the
/// slot, but only the drain that owns it may, so a task dropped late cannot
/// unlock a newer drain.
struct LagRecoverySlot<'a> {
    recovery: &'a LagRecovery,
    generation: u64,
}

impl Drop for LagRecoverySlot<'_> {
    fn drop(&mut self) {
        self.recovery.abandon(self.generation);
    }
}

impl ImChannelService {
    pub(super) async fn event_loop(this: Weak<Self>, mut shutdown: watch::Receiver<bool>) {
        let Some(service) = this.upgrade() else {
            return;
        };
        let mut timeline = service.inner.agent.subscribe_timeline();
        let mut sessions = service.inner.agent.subscribe_session_updates();
        let mut notifications = service.inner.agent.subscribe_notifications();
        drop(service);
        loop {
            let Some(service) = this.upgrade() else {
                break;
            };
            tokio::select! {
                _ = shutdown.changed() => break,
                event = timeline.recv() => {
                    match event {
                        Ok(event) => {
                            if let Err(error) = service.handle_timeline_event(event).await {
                                tracing::warn!(target: "vibex_im", error_code = %error.code, "IM timeline event failed");
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(count)) => {
                            // Dropping these silently is what makes a busy runtime
                            // "go quiet" with no way to tell it happened. The
                            // backlog is drained beside the loop, one recovery at
                            // a time: awaiting it here made every reading wait for
                            // a send, which is how one backlog turned into a run
                            // of identical notices.
                            tracing::warn!(
                                target: "vibex_im",
                                skipped = count,
                                "IM timeline subscription fell behind"
                            );
                            service.spawn_lag_recovery();
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                event = sessions.recv() => {
                    if let Ok(session) = event {
                        let _ = service.handle_session_update(session).await;
                    }
                }
                event = notifications.recv() => {
                    if let Ok(notification) = event {
                        let _ = service.handle_notification(notification).await;
                    }
                }
            }
        }
    }

    /// Brings every bound chat back to a state the user can act on.
    ///
    /// A restart loses the in-memory broadcast ring, and a crash between writing
    /// an approval card and sending it leaves a card the user never saw. Both
    /// are reconciled here: missed final answers are counted against the stored
    /// delivery watermark, undelivered approval cards are re-sent, and a single
    /// line tells the chat what happened instead of resuming in silence.
    pub(super) async fn reconcile_on_start(&self) -> VibexResult<()> {
        let conn = self.open()?;
        for record in ImChannelRepository::list(&conn)? {
            if !record.enabled {
                continue;
            }
            let locale = self.locale_for_channel(&record.channel_id);
            let mut resend = Vec::new();
            let mut missed_total = 0_usize;
            for binding in ImBindingRepository::list_for_channel(&conn, &record.channel_id)?
                .into_iter()
                .filter(|binding| binding.status == ImBindingStatus::Active)
            {
                let page = self
                    .inner
                    .agent
                    .fetch_timeline(FetchTimelineRequest {
                        session_id: binding.session_id.clone(),
                        after_sequence: Some(binding.last_delivered_sequence),
                        before_sequence: None,
                        limit: 100,
                        max_turns: None,
                        max_bytes: None,
                    })
                    .await;
                let mut missed = 0_usize;
                let mut newest_sequence = binding.last_delivered_sequence;
                if let Ok(page) = page {
                    for item in &page.items {
                        if let TimelinePayload::AgentMessage(message) = &item.payload
                            && message.is_final
                            && !message.text.trim().is_empty()
                        {
                            missed = missed.saturating_add(1);
                        }
                        if let TimelinePayload::PermissionRequest(request) = &item.payload
                            && request.status == PermissionRequestStatus::Pending
                        {
                            resend.push((binding.clone(), request.clone()));
                        }
                        newest_sequence = newest_sequence.max(item.sequence);
                    }
                }
                if missed > 0 {
                    missed_total = missed_total.saturating_add(missed);
                    ImBindingRepository::set_delivered_sequence(
                        &conn,
                        &binding.binding_id,
                        newest_sequence,
                        unix_timestamp_ms(),
                    )?;
                }
            }
            if missed_total > 0 || !resend.is_empty() {
                let notice = render::resume_notice(locale, missed_total);
                let target_binding =
                    resend
                        .first()
                        .map(|(binding, _)| binding.clone())
                        .or_else(|| {
                            ImBindingRepository::list_for_channel(&conn, &record.channel_id)
                                .ok()
                                .and_then(|bindings| {
                                    bindings
                                        .into_iter()
                                        .find(|binding| binding.status == ImBindingStatus::Active)
                                })
                        });
                if let Some(binding) = target_binding {
                    let _ = self.send_to_binding(&binding, notice).await;
                }
            }
            for (binding, request) in resend {
                self.send_approval_card(&binding, &request, 0).await?;
            }
        }
        Ok(())
    }

    /// Starts a drain of a lagged subscription, unless one already owns the
    /// backlog.
    ///
    /// This is deliberately off the event loop: awaiting the drain there made
    /// every reading wait for a provider send, so a runtime that produced faster
    /// than the channel drained reported the same backlog again while the chat
    /// was still being told about the last one. Readings that arrive during a
    /// drain fold into one more round instead of being dropped or spamming a
    /// second drain.
    fn spawn_lag_recovery(self: &Arc<Self>) {
        let Some(generation) = self.inner.lag_recovery.try_begin(unix_timestamp_ms()) else {
            return;
        };
        let service = Arc::downgrade(self);
        tokio::spawn(async move {
            let Some(service) = service.upgrade() else {
                // The whole service is gone, and the claim with it.
                return;
            };
            let _slot = LagRecoverySlot {
                recovery: &service.inner.lag_recovery,
                generation,
            };
            loop {
                if *service.inner.shutdown.borrow() {
                    return;
                }
                if let Err(error) = service.recover_from_lag().await {
                    tracing::warn!(
                        target: "vibex_im",
                        error_code = %error.code,
                        "IM lag recovery failed"
                    );
                }
                if !service.inner.lag_recovery.finish_round(generation) {
                    return;
                }
            }
        });
    }

    /// Tells every bound chat that live updates were missed and re-sends the
    /// state they can act on.
    ///
    /// A successful turn is not replayed: the message text is gone from the
    /// broadcast ring, and the desktop timeline is the place to read it. What is
    /// re-sent is what a user would otherwise be stuck on — an approval card
    /// whose message never reached the chat.
    ///
    /// The notice is what used to flood a chat: one reading of a backlog is one
    /// line, and a backlog that takes several readings sent that line again and
    /// again. Each binding is told at most once per cooldown; the cards are
    /// re-sent on every recovery because a pending approval the chat never saw is
    /// the one thing it cannot find any other way.
    async fn recover_from_lag(&self) -> VibexResult<()> {
        let conn = self.open()?;
        let channels = ImChannelRepository::list(&conn)?;
        for record in channels {
            if !record.enabled {
                continue;
            }
            let bindings = ImBindingRepository::list_for_channel(&conn, &record.channel_id)?;
            for binding in bindings
                .into_iter()
                .filter(|binding| binding.status == ImBindingStatus::Active)
            {
                let mut pending = Vec::new();
                for card in
                    ImApprovalCardRepository::list_pending_for_binding(&conn, &binding.binding_id)?
                {
                    // A card with a message id is already on screen; tapping it
                    // is what resolves the request. Re-sending it would be a
                    // no-op inside `send_approval_card`, so the timeline read
                    // that would decide what to re-send is skipped here.
                    if card.external_message_id.is_some() {
                        continue;
                    }
                    if let Some(request) = self
                        .pending_permission(&binding.session_id, Some(&card.request_id))
                        .await?
                    {
                        pending.push(request);
                    }
                }
                let now = unix_timestamp_ms();
                if self
                    .inner
                    .lag_recovery
                    .claim_notice(&binding.binding_id, now)
                {
                    let locale = self.locale_for_channel(&record.channel_id);
                    let notice = render::lag_notice(locale, pending.len());
                    let _ = self.send_to_binding(&binding, &notice).await;
                }
                for request in pending {
                    if let Err(error) = self.send_approval_card(&binding, &request, 0).await {
                        // One chat's provider refusal must not keep the others
                        // from being brought back to a state they can act on.
                        tracing::warn!(
                            target: "vibex_im",
                            channel_id = %record.channel_id,
                            binding_id = %binding.binding_id,
                            error_code = %error.code,
                            "IM approval re-send after lag failed"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) async fn handle_timeline_event(
        self: &Arc<Self>,
        event: TimelineLiveEvent,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        // A user item names the prompt that produced it. This is the join a
        // later Agent reaction needs, and it is not a filtered event: a channel
        // that hides its own prompt echo still has to know where it went.
        if let TimelinePayload::UserMessage(_) = &event.item.payload {
            self.inner
                .noop_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&event.session_id);
            if let Some(correlation) = event.item.correlation_id.as_ref() {
                self.bind_prompt_item(
                    &event.session_id,
                    event.item.id.as_str(),
                    correlation.as_str(),
                );
            }
        }
        // A reaction names the user item it decorates, and the target it finds
        // already knows which chat message to react to. Handling it once, and
        // not per binding, keeps a session bound in two chats from reacting in
        // both.
        if let TimelinePayload::SystemNotice(notice) = &event.item.payload
            && let Some(correlation) = event.item.provider_correlation_id.as_deref()
        {
            if correlation.starts_with(vibex_core::BOT_NOOP_CORRELATION_PREFIX) {
                self.inner
                    .noop_sessions
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(event.session_id.clone());
            } else {
                self.mirror_reaction(&event.session_id, notice, correlation)
                    .await;
            }
        }
        let bindings = ImBindingRepository::list_active_for_session(&conn, &event.session_id)?;
        if bindings.is_empty() {
            return Ok(());
        }
        let is_noop_turn = self
            .inner
            .noop_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(&event.session_id);
        let event_id = timeline_event_id(&event.item.payload);
        for binding in bindings {
            let Some(record) = ImChannelRepository::get(&conn, &binding.channel_id)? else {
                continue;
            };
            if !record.enabled {
                continue;
            }
            if let Some(event_id) = event_id
                && !event_allowed(&record, event_id)
            {
                continue;
            }
            match &event.item.payload {
                TimelinePayload::AgentMessageDelta(delta) => {
                    if is_noop_turn {
                        continue;
                    }
                    // Deltas are not a filtered event: a channel that shows no
                    // tool progress still shows its answer growing. The
                    // provider's message id is what separates two text blocks.
                    self.note_live_delta(
                        &binding,
                        delta,
                        event.item.provider_correlation_id.as_deref(),
                    );
                }
                TimelinePayload::Reasoning(_) => {
                    if !is_noop_turn {
                        self.note_live_thinking(&binding);
                    }
                }
                TimelinePayload::ToolCall(tool) => {
                    if !is_noop_turn {
                        self.note_live_tool(&binding, &tool.tool_name, &tool.summary);
                    }
                }
                TimelinePayload::AgentMessage(message) if message.is_final => {
                    let is_routine_delivery = event
                        .item
                        .provider_correlation_id
                        .as_deref()
                        .is_some_and(|cid| {
                            cid.starts_with(vibex_core::BOT_ROUTINE_DELIVERY_CORRELATION_PREFIX)
                        });
                    if (!is_routine_delivery && is_noop_turn)
                        || vibex_core::is_bot_quiet_reply(&message.text)
                    {
                        let _ = self
                            .finish_live_turn(
                                &binding,
                                super::live::LiveOutcome::Stopped,
                                event.sequence,
                            )
                            .await;
                        ImBindingRepository::set_delivered_sequence(
                            &conn,
                            &binding.binding_id,
                            event.sequence,
                            unix_timestamp_ms(),
                        )?;
                        continue;
                    }
                    if !message.text.trim().is_empty() {
                        let live = self
                            .finish_live_turn(
                                &binding,
                                super::live::LiveOutcome::Answer(message.text.clone()),
                                event.sequence,
                            )
                            .await;
                        if !live {
                            self.send_answer_to_binding(&binding, &message.text).await?;
                            ImBindingRepository::set_delivered_sequence(
                                &conn,
                                &binding.binding_id,
                                event.sequence,
                                unix_timestamp_ms(),
                            )?;
                        }
                    } else {
                        // An empty final still ends the turn; the live message
                        // must not be left with a growing marker.
                        let _ = self
                            .finish_live_turn(
                                &binding,
                                super::live::LiveOutcome::Stopped,
                                event.sequence,
                            )
                            .await;
                    }
                }
                TimelinePayload::PermissionRequest(request)
                    if request.status == PermissionRequestStatus::Pending =>
                {
                    self.send_approval_card(&binding, request, event.sequence)
                        .await?;
                }
                TimelinePayload::PermissionResolution(resolution) => {
                    self.update_approval_cards(
                        &resolution.session_id,
                        resolution.request_id.as_str(),
                        resolution.response,
                    )
                    .await?;
                }
                TimelinePayload::Error(error) => {
                    let text = render::error_message(
                        &error.code,
                        &error.message,
                        self.locale_for_channel(&binding.channel_id),
                    );
                    let live = self
                        .finish_live_turn(
                            &binding,
                            super::live::LiveOutcome::Failure(text.clone()),
                            event.sequence,
                        )
                        .await;
                    if !live {
                        self.send_to_binding(&binding, &text).await?;
                    }
                    ImBindingRepository::set_delivered_sequence(
                        &conn,
                        &binding.binding_id,
                        event.sequence,
                        unix_timestamp_ms(),
                    )?;
                }
                TimelinePayload::ElicitationRequest(request) => {
                    self.send_elicitation(&binding, request).await?;
                    ImBindingRepository::set_delivered_sequence(
                        &conn,
                        &binding.binding_id,
                        event.sequence,
                        unix_timestamp_ms(),
                    )?;
                }
                TimelinePayload::ElicitationResolution(resolution) => {
                    self.close_elicitation(resolution.request_id.as_str())
                        .await?;
                }
                TimelinePayload::UiSurface(surface) => {
                    self.send_ui_surface(&binding, surface).await?;
                    ImBindingRepository::set_delivered_sequence(
                        &conn,
                        &binding.binding_id,
                        event.sequence,
                        unix_timestamp_ms(),
                    )?;
                }
                TimelinePayload::UiSurfaceAction(action) => {
                    self.close_ui_surface(action.surface_id.as_str()).await?;
                }

                _ => {}
            }
        }
        Ok(())
    }

    async fn handle_session_update(self: &Arc<Self>, session: AgentSession) -> VibexResult<()> {
        let conn = self.open()?;
        let bindings = ImBindingRepository::list_active_for_session(&conn, &session.id)?;
        let running = session.display_state() == AgentSessionState::Running;
        for binding in bindings {
            // The live message follows the turn: it starts when the session
            // does and settles when the session stops being busy, which is what
            // makes an interrupted turn leave something readable behind.
            if running {
                self.start_live_turn(&binding);
            } else {
                self.stop_live_turn(&binding).await;
            }
            if binding.title.as_deref() == Some(session.title.as_str()) {
                continue;
            }
            ImBindingRepository::update_title(
                &conn,
                &binding.binding_id,
                &session.title,
                unix_timestamp_ms(),
            )?;
            if binding.title_sync_enabled
                && binding.thread_kind.as_deref() == Some("telegram_forum_topic")
                && !binding.thread_key.is_empty()
                && let Some(runtime) = self
                    .inner
                    .channels
                    .read()
                    .await
                    .get(&binding.channel_id)
                    .cloned()
            {
                let _ = runtime
                    .adapter
                    .edit_thread_title(&binding.thread_key, &topic_title(&session.title))
                    .await;
            }
        }
        Ok(())
    }

    async fn handle_notification(&self, notification: AgentNotificationIntent) -> VibexResult<()> {
        if let AgentNotificationKind::ApprovalRequired { request_id } = notification.kind {
            let conn = self.open()?;
            let bindings =
                ImBindingRepository::list_active_for_session(&conn, &notification.session_id)?;
            for binding in bindings {
                if let Some(request) = self
                    .pending_permission(&notification.session_id, Some(request_id.as_str()))
                    .await?
                {
                    self.send_approval_card(&binding, &request, 0).await?;
                }
            }
        }
        Ok(())
    }

    /// The pending elicitation a button refers to.
    ///
    /// It is read from the timeline rather than the action row: the timeline is
    /// the fact, and a question answered on the desktop must make the chat card
    /// stale the same way an answered approval does.
    pub(super) async fn pending_elicitation(
        &self,
        session_id: &VibexSessionId,
        request_id: &str,
    ) -> VibexResult<Option<vibex_core::ElicitationRequest>> {
        let page = self
            .inner
            .agent
            .fetch_timeline(FetchTimelineRequest {
                session_id: session_id.clone(),
                after_sequence: None,
                before_sequence: None,
                limit: 100,
                max_turns: None,
                max_bytes: None,
            })
            .await?;
        for item in page.items.iter().rev() {
            if let TimelinePayload::ElicitationRequest(request) = &item.payload
                && request.status == vibex_core::ElicitationRequestStatus::Pending
                && request.id.as_str() == request_id
            {
                return Ok(Some(request.clone()));
            }
        }
        Ok(None)
    }

    pub(super) async fn pending_permission(
        &self,
        session_id: &VibexSessionId,
        request_id: Option<&str>,
    ) -> VibexResult<Option<PermissionRequest>> {
        let page = self
            .inner
            .agent
            .fetch_timeline(FetchTimelineRequest {
                session_id: session_id.clone(),
                after_sequence: None,
                before_sequence: None,
                limit: 100,
                max_turns: None,
                max_bytes: None,
            })
            .await?;
        for item in page.items.iter().rev() {
            if let TimelinePayload::PermissionRequest(request) = &item.payload
                && request.status == PermissionRequestStatus::Pending
                && request_id.is_none_or(|id| request.id.as_str() == id)
            {
                return Ok(Some(request.clone()));
            }
        }
        Ok(None)
    }
}
