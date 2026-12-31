use super::*;

struct ComposerQueueUndoNotification;

/// Handles a bubbled scroll-wheel event on the timeline container without
/// touching `VibexWorkbench` on repeated events in an active gesture, keeping
/// `gpui-fast`'s scroll layer composited and un-demoted.
pub(in crate::app) fn handle_timeline_wheel_bubble(
    wheel_bridge: &Rc<RefCell<crate::timeline_motion::TimelineWheelBridge>>,
    timeline_scroll: &gpui::ListState,
    wheel_entity: &WeakEntity<VibexWorkbench>,
    scroll_session_id: Option<&VibexSessionId>,
    event: &ScrollEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let line_height = window.line_height();
    let delta_y = f32::from(event.delta.pixel_delta(line_height).y);
    if delta_y == 0.0 || timeline_scroll.max_offset_for_scrollbar().y <= px(0.0) {
        return;
    }
    let scrolled_toward_bottom = delta_y < 0.0;
    let needs_workbench_sync = {
        let mut bridge = wheel_bridge.borrow_mut();
        bridge.last_wheel_at = Some(cx.background_executor().now());
        bridge.scrolled_toward_bottom = scrolled_toward_bottom;
        if matches!(
            event.delta,
            gpui::ScrollDelta::Pixels(_) | gpui::ScrollDelta::Pages(_)
        ) {
            bridge.smoother.cancel();
        }
        let needs_start = bridge.needs_gesture_start_sync || !bridge.idle_task_active;
        let needs_prefetch = !scrolled_toward_bottom && bridge.can_prefetch_older && {
            let viewport_h = f32::from(timeline_scroll.viewport_bounds().size.height);
            let dist_top = -f32::from(timeline_scroll.scroll_px_offset_for_scrollbar().y);
            viewport_h > 0.0 && dist_top <= viewport_h * 1.6
        };
        if needs_start || needs_prefetch {
            bridge.needs_gesture_start_sync = false;
            bridge.idle_task_active = true;
            true
        } else {
            false
        }
    };
    if !needs_workbench_sync {
        return;
    }
    if let Some(entity) = wheel_entity.upgrade() {
        entity.update(cx, |this, cx| {
            this.with_session_view_for_render(scroll_session_id, |this| {
                this.handle_timeline_scroll_wheel(event, line_height, cx)
            });
        });
    }
}

/// Applies one damped step from [`crate::timeline_motion::TimelineWheelSmoother`]
/// to `timeline_scroll` via `set_offset_from_scrollbar`, preserving `gpui-fast`
/// scroll-layer compositing with zero `VibexWorkbench` writes.
fn apply_timeline_wheel_smoother_step(
    wheel_bridge: &Rc<RefCell<crate::timeline_motion::TimelineWheelBridge>>,
    timeline_scroll: &gpui::ListState,
    cx: &App,
) -> (bool, bool) {
    let raw_max = f32::from(timeline_scroll.max_offset_for_scrollbar().y);
    if !raw_max.is_finite() || raw_max <= 0.0 {
        wheel_bridge.borrow_mut().smoother.cancel();
        return (false, false);
    }
    let now = cx.background_executor().now();
    let (step_delta_y, padding_top_px) = {
        let mut bridge = wheel_bridge.borrow_mut();
        if bridge.reduced_motion || motion::pauses_while_inactive(motion::window_is_inactive()) {
            bridge.smoother.cancel();
            return (false, false);
        }
        let step = bridge.smoother.step(now, motion::speed_scale());
        (step, bridge.padding_top_px)
    };
    let Some(step_delta_y) = step_delta_y else {
        let still_active = wheel_bridge.borrow().smoother.is_active();
        return (false, still_active);
    };
    let full_scroll_max = (raw_max + 2.0 * padding_top_px).max(0.0);
    let current_y =
        f32::from(timeline_scroll.scroll_px_offset_for_scrollbar().y).clamp(-full_scroll_max, 0.0);
    let next_y = (current_y + step_delta_y).clamp(-full_scroll_max, 0.0);
    let moved = (next_y - current_y).abs() >= 0.05;
    if moved {
        timeline_scroll.set_offset_from_scrollbar(point(px(0.0), px(next_y)));
    }
    let hit_edge = !moved
        || (step_delta_y > 0.0 && next_y >= -0.05)
        || (step_delta_y < 0.0 && next_y <= -full_scroll_max + 0.05);
    if hit_edge {
        wheel_bridge.borrow_mut().smoother.cancel();
    }
    let still_active = wheel_bridge.borrow().smoother.is_active();
    (moved, still_active)
}

fn notify_timeline_wheel_host(
    wheel_bridge: &Rc<RefCell<crate::timeline_motion::TimelineWheelBridge>>,
    primary_timeline_view: &Option<WeakEntity<TimelineView>>,
    cx: &mut App,
) {
    let Some(host_id) = wheel_bridge.borrow().host_view else {
        return;
    };
    if let Some(timeline_view) = primary_timeline_view
        .as_ref()
        .and_then(WeakEntity::upgrade)
        .filter(|view| view.entity_id() == host_id)
    {
        timeline_view.update(cx, |view, cx| view.notify_passthrough_only(cx));
    } else {
        cx.notify(host_id);
    }
}

fn schedule_timeline_wheel_smoother_frame(
    wheel_bridge: Rc<RefCell<crate::timeline_motion::TimelineWheelBridge>>,
    timeline_scroll: gpui::ListState,
    surface_owner: EntityId,
    primary_timeline_view: Option<WeakEntity<TimelineView>>,
    window: &mut Window,
) {
    if !wheel_bridge
        .borrow_mut()
        .smoother
        .try_mark_frame_scheduled()
    {
        return;
    }
    window.on_next_frame(move |window, cx| {
        wheel_bridge.borrow_mut().smoother.clear_frame_scheduled();
        let (moved, still_active) =
            apply_timeline_wheel_smoother_step(&wheel_bridge, &timeline_scroll, cx);
        if moved {
            cx.notify(surface_owner);
            notify_timeline_wheel_host(&wheel_bridge, &primary_timeline_view, cx);
        }
        if still_active {
            schedule_timeline_wheel_smoother_frame(
                wheel_bridge,
                timeline_scroll,
                surface_owner,
                primary_timeline_view,
                window,
            );
        }
    });
}

/// Intercepts discrete vertical mouse-wheel line detents (`ScrollDelta::Lines`)
/// in bubble phase (after nested scrollers inside rows, before `gpui::list`'s
/// instant 60px jump) and glides smoothly via `set_offset_from_scrollbar`.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn try_smooth_discrete_timeline_wheel(
    wheel_bridge: &Rc<RefCell<crate::timeline_motion::TimelineWheelBridge>>,
    timeline_scroll: &gpui::ListState,
    surface_owner: Option<EntityId>,
    primary_timeline_view: &Option<WeakEntity<TimelineView>>,
    wheel_entity: &WeakEntity<VibexWorkbench>,
    scroll_session_id: Option<&VibexSessionId>,
    event: &ScrollEvent,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let gpui::ScrollDelta::Lines(lines) = event.delta else {
        return false;
    };
    if lines.y == 0.0
        || event.modifiers.control
        || event.modifiers.platform
        || event.modifiers.shift
    {
        return false;
    }
    let Some(surface_owner) = surface_owner else {
        return false;
    };
    let raw_max = f32::from(timeline_scroll.max_offset_for_scrollbar().y);
    if !raw_max.is_finite() || raw_max <= 0.0 {
        return false;
    }
    let (reduced_motion, padding_top_px, has_active_smoother) = {
        let bridge = wheel_bridge.borrow();
        (
            bridge.reduced_motion,
            bridge.padding_top_px,
            bridge.smoother.is_active(),
        )
    };
    if reduced_motion || motion::pauses_while_inactive(motion::window_is_inactive()) {
        return false;
    }
    let delta_y = f32::from(event.delta.pixel_delta(px(20.0)).y);
    if !delta_y.is_finite() || delta_y == 0.0 {
        return false;
    }
    let full_scroll_max = (raw_max + 2.0 * padding_top_px).max(0.0);
    let current_y =
        f32::from(timeline_scroll.scroll_px_offset_for_scrollbar().y).clamp(-full_scroll_max, 0.0);
    let can_move = (delta_y > 0.0 && current_y < -0.5)
        || (delta_y < 0.0 && -current_y < full_scroll_max - 0.5)
        || has_active_smoother;
    if !can_move {
        return false;
    }
    let viewport_h = f32::from(timeline_scroll.viewport_bounds().size.height);
    wheel_bridge.borrow_mut().smoother.push(delta_y, viewport_h);
    let (moved, still_active) =
        apply_timeline_wheel_smoother_step(wheel_bridge, timeline_scroll, cx);
    if moved {
        cx.notify(surface_owner);
        notify_timeline_wheel_host(wheel_bridge, primary_timeline_view, cx);
    }
    if still_active {
        schedule_timeline_wheel_smoother_frame(
            wheel_bridge.clone(),
            timeline_scroll.clone(),
            surface_owner,
            primary_timeline_view.clone(),
            window,
        );
    }
    handle_timeline_wheel_bubble(
        wheel_bridge,
        timeline_scroll,
        wheel_entity,
        scroll_session_id,
        event,
        window,
        cx,
    );
    true
}

impl VibexWorkbench {
    /// Parks a turn height prepaint observed, under the session that painted it.
    ///
    /// Prepaint runs after the whole element tree is built, so it cannot know
    /// which view it measured for. Parking the raw measurement by session id
    /// lets the pane's own render replay it while that session's view is the
    /// borrowed one — the same routing [`Self::sync_session_view_layout_width`]
    /// already does for width.
    pub(in crate::app) fn defer_timeline_turn_height(
        &mut self,
        session_id: Option<&str>,
        turn_index: usize,
        turn_id: String,
        measured_height: f32,
        settled_geometry_fingerprint: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if !measured_height.is_finite() || measured_height <= 0.0 {
            return;
        }
        let Some(session_id) = session_id else {
            // No session to route by means no pane owns the measurement, so the
            // borrowed view is the only candidate left.
            self.record_timeline_turn_height(
                turn_index,
                turn_id,
                measured_height,
                settled_geometry_fingerprint,
                cx,
            );
            return;
        };
        let view = if self
            .timeline
            .session_id
            .as_ref()
            .map(VibexSessionId::as_str)
            == Some(session_id)
        {
            Some(&self.view)
        } else {
            self.session_views.get(session_id)
        };
        let needs_frame = view.is_some_and(|view| {
            let differs = view.timeline_row_sizes.get(turn_index).is_none_or(|size| {
                (f32::from(size.height) - measured_height.ceil().max(72.0)).abs() >= 1.0
            });
            // A repeatable shorter measurement needs another frame to settle.
            // Oscillating parser measurements wait for the next stream update.
            differs
                && view
                    .timeline_streaming_shrink_candidates
                    .get(&turn_id)
                    .is_none_or(|candidate| {
                        (candidate.height - measured_height.ceil().max(72.0)).abs() < 1.0
                    })
        });
        let needs_settled_confirm = settled_geometry_fingerprint.is_some_and(|expected| {
            view.is_some_and(|view| {
                view.timeline_settled_turn_measured_fingerprints
                    .get(&turn_id)
                    != Some(&expected)
            })
        });
        let surface_only_height = view.is_some_and(|view| {
            view.timeline_follow.following_bottom
                && !view.timeline_disclosure_animating
                && view.timeline_disclosure_settle_frames == 0
        });
        let wheel_scrolling = view.is_some_and(|view| {
            view.timeline_scroll_wheel_idle_task.is_some()
                || view.timeline_wheel_bridge.borrow().is_scrolling()
        });
        self.pending_timeline_turn_measurements
            .entry(session_id.to_string())
            .or_default()
            .insert(
                turn_index,
                PendingTimelineTurnMeasurement {
                    turn_id,
                    measured_height,
                    settled_geometry_fingerprint,
                },
            );
        if wheel_scrolling && settled_geometry_fingerprint.is_some() {
            return;
        }
        // Idle history has no stream tick to flush the measurement batch.
        if needs_frame {
            if surface_only_height
                && let Some(surface_view) = self.timeline_surface_views.get(session_id)
            {
                surface_view.update(cx, |_, cx| cx.notify());
                // Flush the parked heights and any resulting `timeline_scroll`
                // updates via post-draw `cx.defer` (outside `window.draw`) so
                // `TimelineSurfaceView::render()` never bumps `timeline_scroll`
                // during `gpui-fast`'s `try_splice_prepaint`.
                self.schedule_deferred_timeline_surface_flush(session_id, false, cx);
            } else {
                self.notify_timeline_surfaces(cx);
            }
        } else if needs_settled_confirm
            && let Some(surface_view) = self.timeline_surface_views.get(session_id)
        {
            surface_view.update(cx, |_, cx| cx.notify());
            self.schedule_deferred_timeline_surface_flush(session_id, false, cx);
        }
    }

    /// Queues a coalesced post-draw `cx.defer` pass that flushes deferred turn
    /// heights and pending bottom-follow scroll state for `session_id` before
    /// the next `window.draw` begins.
    pub(in crate::app) fn schedule_deferred_timeline_surface_flush(
        &mut self,
        session_id: &str,
        notify_surface: bool,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .pending_timeline_surface_flush_sessions
            .entry(session_id.to_string())
            .or_insert(false);
        *entry |= notify_surface;
        if self.timeline_surface_flush_scheduled {
            return;
        }
        self.timeline_surface_flush_scheduled = true;
        let workbench = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workbench.update(cx, |this, cx| {
                this.flush_deferred_timeline_surface_sessions(cx);
            });
        });
    }

    pub(in crate::app) fn flush_deferred_timeline_surface_sessions(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        self.timeline_surface_flush_scheduled = false;
        let sessions = std::mem::take(&mut self.pending_timeline_surface_flush_sessions);
        for (raw_id, notify_surface) in sessions {
            let Ok(session_id) = VibexSessionId::parse(&raw_id) else {
                continue;
            };
            let changed = self.with_session_view_for_render(Some(&session_id), |this| {
                this.flush_timeline_surface_state_outside_draw(cx)
            });
            if notify_surface
                && changed
                && let Some(surface_view) = self.timeline_surface_views.get(raw_id.as_str())
            {
                surface_view.update(cx, |_, cx| cx.notify());
            }
        }
    }

    /// Flushes deferred prepaint turn heights, batched virtual row sizes, and
    /// pending bottom-follow scroll updates for the borrowed session *before*
    /// `window.draw` begins.
    ///
    /// Keeping all `timeline_scroll` mutations outside
    /// [`TimelineSurfaceView::render`] prevents mutating a `ListState` during
    /// `gpui-fast 0.1.24`'s `try_splice_prepaint` rollback path, where stale
    /// `layer.rows.frame` state otherwise corrupts nested `.cached()`
    /// `RetainedSubtree` paint ranges and panics at `retained.rs:442:26`.
    pub(in crate::app) fn flush_timeline_surface_state_outside_draw(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        let had_deferred = self.timeline.session_id.as_ref().is_some_and(|sid| {
            self.pending_timeline_turn_measurements
                .contains_key(sid.as_str())
        }) || !self
            .timeline_wheel_bridge
            .borrow()
            .parked_measurements
            .is_empty();
        let previous_suppress = self.suppress_timeline_height_workbench_notify;
        self.suppress_timeline_height_workbench_notify = true;
        self.flush_deferred_timeline_turn_heights(cx);
        self.suppress_timeline_height_workbench_notify = previous_suppress;
        let heights_changed = self.apply_pending_timeline_row_heights();
        let had_pending_scroll = self.timeline_scroll_to_latest_pending;
        if self.timeline_row_sizes.len() == self.timeline_scroll.item_count() {
            self.apply_pending_timeline_scroll();
        }
        had_deferred || heights_changed || had_pending_scroll
    }

    /// Replays the heights prepaint parked for the borrowed view's session.
    ///
    /// Only the borrowed session's entry is taken, so the store stays bounded by
    /// the number of sessions that actually painted a timeline.
    pub(in crate::app) fn flush_deferred_timeline_turn_heights(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.timeline.session_id.clone() else {
            return;
        };
        let mut measurements = self
            .pending_timeline_turn_measurements
            .remove(session_id.as_str())
            .unwrap_or_default();
        let wheel_parked =
            std::mem::take(&mut self.timeline_wheel_bridge.borrow_mut().parked_measurements);
        for (turn_index, parked) in wheel_parked {
            measurements
                .entry(turn_index)
                .or_insert(PendingTimelineTurnMeasurement {
                    turn_id: parked.turn_id,
                    measured_height: parked.measured_height,
                    settled_geometry_fingerprint: Some(parked.settled_geometry_fingerprint),
                });
        }
        if measurements.is_empty() {
            return;
        }
        // The layout signature reads the projection, so make it current before
        // replaying against turn indices.
        self.conversation_turns_cached();
        for (
            turn_index,
            PendingTimelineTurnMeasurement {
                turn_id,
                measured_height,
                settled_geometry_fingerprint,
            },
        ) in measurements
        {
            // The projection can move between prepaint and this render. A height
            // measured against another turn at that index cannot be trusted.
            if self
                .conversation_turns_cache
                .get(turn_index)
                .is_none_or(|turn| turn.id != turn_id)
            {
                continue;
            }
            self.record_timeline_turn_height(
                turn_index,
                turn_id,
                measured_height,
                settled_geometry_fingerprint,
                cx,
            );
        }
    }

    /// Drops parked measurements for sessions that no longer paint a timeline.
    pub(in crate::app) fn invalidate_deferred_timeline_turn_heights(&mut self) {
        // Clone the id out first: the key would otherwise borrow the view the
        // parked map is about to be mutated beside.
        let Some(session_id) = self.timeline.session_id.clone() else {
            return;
        };
        self.pending_timeline_turn_measurements
            .remove(session_id.as_str());
        self.pending_timeline_surface_flush_sessions
            .remove(session_id.as_str());
        self.timeline_wheel_bridge
            .borrow_mut()
            .parked_measurements
            .clear();
    }

    pub(in crate::app) fn record_timeline_turn_height(
        &mut self,
        turn_index: usize,
        turn_id: String,
        measured_height: f32,
        settled_geometry_fingerprint: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if !measured_height.is_finite() || measured_height <= 0.0 {
            return;
        }
        let measured_height = measured_height.ceil().max(72.0);
        let previous_height = self.timeline_measured_turn_heights.get(&turn_id).copied();
        let process_expansion = self.timeline_process_expansion.get(&turn_id).copied();
        // Prepaint records the same turn on every frame while it streams, so
        // the fingerprint is memoized. It keys on the turn's rendered shape,
        // and every toggle that changes that shape — plus every projection
        // rebuild — drops the memoized entry.
        let measured_turn = self
            .conversation_turns_cache
            .get(turn_index)
            .filter(|turn| turn.id == turn_id)
            .cloned();
        let layout_signature =
            measured_turn.map(|turn| self.timeline_turn_layout_signature(&turn, process_expansion));
        let previous_layout_signature = self
            .timeline_measured_turn_layout_signatures
            .get(&turn_id)
            .copied();
        // A held extent is a blank band under the last row, and the viewport
        // is anchored to that extent: releasing it slides the last row down by
        // the band's height. While the reader is at the live edge the band is
        // the last thing on screen, so the hold buys nothing there and costs
        // that slide. Hold only while they are scrolled up, where the band sits
        // below the fold and a transient reparse would otherwise bounce.
        let preserve_streaming_extent = !self.timeline_disclosure_animating
            && !self.timeline_follow.following_bottom
            && self.streaming_row_state.as_ref().is_some_and(|state| {
                state.turn_id == turn_id
                    && self
                        .conversation_turns_cache
                        .get(turn_index)
                        .and_then(|turn| streaming_timeline_row_body_len(turn, state))
                        .is_some_and(|body_len| body_len == state.body_len)
            });
        let extent_preserved = streaming_extent_is_preserved(
            preserve_streaming_extent,
            previous_layout_signature,
            layout_signature,
        );
        let stable_height = stable_streaming_timeline_height_for_layout(
            previous_height,
            measured_height,
            preserve_streaming_extent,
            previous_layout_signature,
            layout_signature,
        );
        // A streaming turn must not follow every shorter Markdown reparse, but a
        // repeatable smaller measurement is real content reduction. Accept the
        // settled one so the held extent cannot leave permanent slack - the
        // blank band bottom-follow would otherwise park the viewport on.
        let (measured_height, shrink_candidate) = settle_streaming_timeline_shrink(
            previous_height,
            measured_height,
            stable_height,
            extent_preserved,
            self.timeline_streaming_shrink_candidates
                .get(&turn_id)
                .copied(),
            // The settle window runs on the clock that drives this view's
            // frames, not on the process clock. A test advances the frame clock
            // to draw, so reading `Instant::now()` here made the window depend
            // on how long the fixture happened to take: the same probe failed
            // on its own and passed in the suite, because wall time was what
            // settled the hold.
            cx.background_executor().now(),
        );
        if let Some(candidate) = shrink_candidate {
            self.timeline_streaming_shrink_candidates
                .insert(turn_id.clone(), candidate);
        } else {
            self.timeline_streaming_shrink_candidates.remove(&turn_id);
        }
        if let Some(layout_signature) = measured_timeline_layout_signature(
            previous_height,
            measured_height,
            previous_layout_signature,
            layout_signature,
        ) {
            self.timeline_measured_turn_layout_signatures
                .insert(turn_id.clone(), layout_signature);
        } else {
            self.timeline_measured_turn_layout_signatures
                .remove(&turn_id);
        }
        // The cached measurement alone does not prove the virtual row
        // converged: a streaming refresh can drop a pending height batch
        // before it is applied, leaving the slot at a stale estimate. Requeue
        // the correction whenever the slot disagrees, otherwise a switched-to
        // session would keep an empty band under its last row until an
        // unrelated event invalidated the turn again.
        //
        // A confirmed shrink candidate also needs frames: the settle window has
        // to elapse before its smaller extent is accepted. Unconfirmed ones do
        // not ask for a repaint, so an oscillating measurement cannot spin the
        // workbench on its own.
        let shrink_awaiting_settle = shrink_candidate.is_some_and(|candidate| {
            candidate.confirmations >= AGENT_TIMELINE_STREAMING_SHRINK_CONFIRMATIONS
        });
        let height_converged_for_cache = shrink_candidate.is_none()
            && !shrink_awaiting_settle
            && !self.timeline_disclosure_animating
            && self.timeline_disclosure_settle_frames == 0;
        if let Some(geometry_fingerprint) = settled_geometry_fingerprint
            && height_converged_for_cache
        {
            self.timeline_settled_turn_measured_fingerprints
                .insert(turn_id.clone(), geometry_fingerprint);
        } else if settled_geometry_fingerprint.is_none() {
            self.timeline_settled_turn_measured_fingerprints
                .remove(&turn_id);
            self.timeline_turn_views.remove(&turn_id);
        }
        if previous_height.is_some_and(|current| (current - measured_height).abs() < 1.0)
            && self
                .timeline_row_sizes
                .get(turn_index)
                .is_some_and(|row_size| (f32::from(row_size.height) - measured_height).abs() < 1.0)
            && !shrink_awaiting_settle
        {
            return;
        }
        self.timeline_measured_turn_heights
            .insert(turn_id.clone(), measured_height);
        let indexed_turn_matches = self
            .conversation_turns_cache
            .get(turn_index)
            .is_some_and(|turn| turn.id == turn_id);
        let content_extent_changed = !indexed_turn_matches
            || self
                .timeline_row_sizes
                .get(turn_index)
                .is_none_or(|row_size| row_size.height != px(measured_height));
        self.timeline_pending_turn_heights
            .insert(turn_index, (turn_id, measured_height));
        if timeline_should_auto_follow_content(
            self.timeline_follow.following_bottom,
            self.timeline_scroll_wheel_idle_task.is_some(),
            self.timeline_scrollbar_interaction_active,
            content_extent_changed,
        ) {
            self.request_timeline_scroll_to_latest();
        }
        if !self.suppress_timeline_height_workbench_notify {
            cx.notify();
        }
    }

    /// Apply every height observed during the prior prepaint in one pass.
    /// The active element tree holds the previous `Rc<Vec<_>>`; mutating once
    /// on the next render avoids cloning the full size table per visible row.
    pub(in crate::app) fn apply_pending_timeline_row_heights(&mut self) -> bool {
        if self.timeline_pending_turn_heights.is_empty() {
            return false;
        }
        let pending = std::mem::take(&mut self.timeline_pending_turn_heights);
        let valid = pending.iter().all(|(turn_index, (turn_id, _))| {
            *turn_index < self.timeline_row_sizes.len()
                && self
                    .conversation_turns_cache
                    .get(*turn_index)
                    .is_some_and(|turn| turn.id == *turn_id)
        });
        if !valid {
            return self.rebuild_timeline_sizes();
        }

        let row_count = self.timeline_row_sizes.len();
        let mut trailing_grew = false;
        let mut total_height = px(0.0);
        let changed = {
            let row_sizes = Rc::make_mut(&mut self.timeline_row_sizes);
            let mut changed = false;
            for (turn_index, (_, height)) in pending {
                let height = px(height);
                if row_sizes[turn_index].height != height {
                    if turn_index + 1 == row_count && height > row_sizes[turn_index].height {
                        trailing_grew = true;
                    }
                    row_sizes[turn_index].height = height;
                    changed = true;
                }
            }
            if trailing_grew {
                total_height = row_sizes.iter().map(|row| row.height).sum();
            }
            changed
        };
        // Smoothly glide the live edge when an active streaming trailing turn
        // grows while the reader is following the bottom: pause
        // `FollowMode::Tail` before layout so the newly added height sits
        // cleanly below the fold for one frame instead of snapping the
        // viewport upward, then chase it via `scroll_by`. Never arm
        // `LiveChase` when a finished turn wraps taller during a pane resize.
        let trailing_is_live = self
            .conversation_turns_cache
            .last()
            .is_some_and(|turn| !timeline_turn_finished(turn));
        if trailing_grew
            && trailing_is_live
            && self.timeline_follow.following_bottom
            && self.timeline_smooth_scroll_allowed()
            && self.timeline_viewport.size.height > px(0.0)
            && (total_height > self.timeline_viewport.size.height
                || self.timeline_scroll.max_offset_for_scrollbar().y > px(0.0))
        {
            if self.timeline_scroll.is_following_tail() {
                self.timeline_scroll.pause_following_tail();
            }
            self.timeline_smooth_scroll.arm_live_chase();
        }
        changed
    }

    /// The transcript's scroll position, in the list's own content coordinates.
    ///
    /// `ListState` reports the offset with the list's padding folded in and the
    /// maximum without it, so subtracting the two raw values leaves a band
    /// equal to the padding: the transcript then reads as never reaching its
    /// bottom edge. Both are taken through one accessor so every caller shares
    /// the same coordinates.
    pub(in crate::app) fn timeline_scroll_offset(&self) -> Pixels {
        // Measured on a 600px row in a 400px viewport with `py_4`: the maximum
        // is 200 — content less viewport, padding excluded — while the offset
        // at the bottom edge is -232. The difference is the list's top *and*
        // bottom padding: its scroll arithmetic adds both, and the maximum
        // getter reports neither. The offset is already in the coordinates the
        // bottom edge is defined in, so it is returned as reported.
        self.timeline_scroll.scroll_px_offset_for_scrollbar().y
    }

    /// How far the transcript can travel, as a positive distance.
    ///
    /// `ListState` reports the offset with the list's top *and* bottom padding
    /// folded in and this maximum with neither, so the padding band is added
    /// back here. That is what puts a viewport on the bottom edge at
    /// `offset == -max`, which is how the rest of this file reads it.
    pub(in crate::app) fn timeline_max_scroll_offset(&self) -> Pixels {
        self.timeline_scroll.max_offset_for_scrollbar().y
            + px(2.0 * self.timeline_list_padding_top_px)
    }

    pub(in crate::app) fn timeline_distance_to_bottom(&self) -> f32 {
        timeline_distance_to_bottom(
            f32::from(self.timeline_scroll_offset()),
            f32::from(self.timeline_max_scroll_offset()),
        )
    }

    pub(in crate::app) fn timeline_is_near_bottom(&self) -> bool {
        self.timeline_distance_to_bottom() <= AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX
    }

    pub(in crate::app) fn sync_timeline_bottom_control(
        &mut self,
        scrollable: bool,
        cx: &mut Context<Self>,
    ) {
        let should_be_visible = timeline_should_show_bottom_control(
            scrollable,
            self.timeline_follow.following_bottom,
            self.timeline_distance_to_bottom(),
            self.timeline_bottom_control.visible,
        );
        if self.timeline_bottom_control.visible == should_be_visible {
            if !should_be_visible
                && self.timeline_bottom_control.mounted
                && self.ui_state.appearance.reduced_motion
            {
                self.timeline_bottom_control.close_task = None;
                self.timeline_bottom_control.mounted = false;
            }
            return;
        }

        self.timeline_bottom_control.close_task = None;
        self.timeline_bottom_control.visible = should_be_visible;
        if should_be_visible {
            self.timeline_bottom_control.mounted = true;
        } else if self.ui_state.appearance.reduced_motion {
            self.timeline_bottom_control.mounted = false;
        } else if self.timeline_bottom_control.mounted {
            self.timeline_bottom_control.close_task = Some(cx.spawn(async move |entity, cx| {
                cx.background_executor()
                    .timer(AGENT_TIMELINE_BOTTOM_CONTROL_TRANSITION_DURATION)
                    .await;
                let _ = entity.update(cx, |this, cx| {
                    this.timeline_bottom_control.close_task = None;
                    if !this.timeline_bottom_control.visible {
                        this.timeline_bottom_control.mounted = false;
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(in crate::app) fn sync_timeline_duration_tick(
        &mut self,
        has_incomplete_turn: bool,
        cx: &mut Context<Self>,
    ) {
        if !has_incomplete_turn {
            self.timeline_duration_tick_task = None;
            return;
        }
        if self.timeline_duration_tick_task.is_some() {
            return;
        }

        let generation = self.session_generation;
        self.timeline_duration_tick_task = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(AGENT_TURN_DURATION_TICK_INTERVAL)
                .await;
            let _ = entity.update(cx, |this, cx| {
                if this.session_generation != generation {
                    return;
                }
                this.timeline_duration_tick_task = None;
                if motion::pauses_while_inactive(motion::window_is_inactive()) {
                    // Nobody can see the elapsed-time label while the window is
                    // in the background: keep the tick armed but skip the
                    // repaint. Coming back to the window repaints anyway, and
                    // the label is rebuilt from wall time. With the appearance
                    // preference off — the default — the label keeps counting
                    // in the background.
                    this.sync_timeline_duration_tick(true, cx);
                    return;
                }
                if !this.notify_elapsed_duration_views_only(cx) {
                    this.notify_timeline_surface_views_only(cx);
                }
                if this.ui_state.session.show_agent_generation_status {
                    for key in this.visible_timeline_surface_keys() {
                        if let Some(view) = this.composer_views.get(&key) {
                            view.update(cx, |_, cx| cx.notify());
                        }
                    }
                }
                // Re-arm directly so the 1s elapsed-time clock keeps running
                // while `TimelineView` stays on its passthrough fast path.
                if this.conversation_turns_summary.has_incomplete_turn {
                    this.sync_timeline_duration_tick(true, cx);
                }
            });
        }));
    }

    pub(in crate::app) fn timeline_smooth_motion_allowed(&self) -> bool {
        !self.ui_state.appearance.reduced_motion
            && !motion::pauses_while_inactive(motion::window_is_inactive())
            && self.live_label_frame_gate.animating()
            && !self.rendering_child_agent_timeline()
    }

    pub(in crate::app) fn timeline_smooth_scroll_allowed(&self) -> bool {
        self.timeline_smooth_motion_allowed()
            && !self.timeline_disclosure_animating
            && self.timeline_disclosure_settle_frames == 0
            && self.timeline_scroll_wheel_idle_task.is_none()
            && !self.timeline_scrollbar_interaction_active
    }

    /// Collects next-frame scheduling intent for the borrowed session's
    /// [`TimelineSurfaceView`] without recording any GPUI scroll-offset reads.
    pub(in crate::app) fn collect_timeline_surface_motion_schedule(
        &mut self,
        cx: &mut Context<Self>,
    ) -> TimelineSurfaceMotionSchedule {
        if !self.timeline_smooth_motion_allowed() {
            let had_active_smooth_scroll = self.timeline_smooth_scroll.is_active();
            self.timeline_smooth_scroll.cancel();
            self.timeline_streaming_pacer.pause();
            if had_active_smooth_scroll && self.timeline_follow.following_bottom {
                self.request_timeline_scroll_to_latest();
                if let Some(session_id) = self.timeline.session_id.clone() {
                    self.schedule_deferred_timeline_surface_flush(session_id.as_str(), true, cx);
                }
            }
            return TimelineSurfaceMotionSchedule::default();
        }
        let now = cx.background_executor().now();
        let entrances_active = self
            .timeline_live_row_entrances
            .prune_and_has_active(now, motion::speed_scale());
        let smooth_scroll_active =
            self.timeline_smooth_scroll.is_active() && self.timeline_smooth_scroll_allowed();
        if smooth_scroll_active {
            // This surface render lays out any newly grown row heights, so
            // clear the one-frame layout deferral latch now; `on_next_frame`
            // can step smoothly on the very next vsync before `window.draw`.
            let _ = self.timeline_smooth_scroll.take_pending_layout_frame();
        } else if self.timeline_smooth_scroll.is_active() {
            // Smooth scroll is armed but disallowed (e.g. disclosure started
            // or reduced motion flipped): settle it in `on_next_frame` rather
            // than mutating `timeline_scroll` inside `TimelineSurfaceView::render`.
            if self.timeline_smooth_scroll.try_mark_frame_scheduled() {
                return TimelineSurfaceMotionSchedule {
                    needs_animation_frame: true,
                    pacer_delay: None,
                };
            }
            return TimelineSurfaceMotionSchedule::default();
        }
        if smooth_scroll_active || entrances_active {
            if self.timeline_smooth_scroll.try_mark_frame_scheduled() {
                return TimelineSurfaceMotionSchedule {
                    needs_animation_frame: true,
                    pacer_delay: None,
                };
            }
            return TimelineSurfaceMotionSchedule::default();
        }
        if let Some(delay) = self.timeline_streaming_pacer.next_tick_delay(now)
            && self.timeline_streaming_pacer.try_mark_timer_armed()
        {
            return TimelineSurfaceMotionSchedule {
                needs_animation_frame: false,
                pacer_delay: Some(delay),
            };
        }
        TimelineSurfaceMotionSchedule::default()
    }

    /// Advances one frame of smooth bottom-follow / jump-to-bottom scrolling
    /// outside [`TimelineSurfaceView::render`] (from `window.on_next_frame` or
    /// `TimelineView`'s `render_agent_workbench_for`).
    ///
    /// Returns `true` when `timeline_scroll` was advanced or landed at bottom
    /// so `window.on_next_frame` still paints the final landing frame.
    pub(in crate::app) fn step_timeline_smooth_scroll(&mut self, cx: &Context<Self>) -> bool {
        if !self.timeline_smooth_scroll.is_active() {
            return false;
        }
        if !self.timeline_follow.following_bottom {
            self.timeline_smooth_scroll.cancel();
            return false;
        }
        if !self.timeline_smooth_scroll_allowed() {
            self.timeline_smooth_scroll.cancel();
            self.scroll_timeline_to_latest();
            return true;
        }
        if self.timeline_smooth_scroll.take_pending_layout_frame() {
            return false;
        }
        let now = cx.background_executor().now();
        let remaining = self.timeline_distance_to_bottom();
        let viewport_h = f32::from(self.timeline_scroll.viewport_bounds().size.height);
        match self
            .timeline_smooth_scroll
            .step(remaining, viewport_h, now, motion::speed_scale())
        {
            crate::timeline_motion::SmoothScrollStep::Advance(delta) => {
                self.scroll_timeline_by_pixels_jump(delta.max(0.0));
                true
            }
            crate::timeline_motion::SmoothScrollStep::LandAtBottom => {
                self.scroll_timeline_to_latest();
                true
            }
            crate::timeline_motion::SmoothScrollStep::Idle => false,
        }
    }

    /// Runs inside `window.on_next_frame` (before `window.draw` begins) to
    /// clear the frame latch, advance any smooth-scroll chase outside
    /// `TimelineSurfaceView::render`, and decide whether [`TimelineSurfaceView`]
    /// needs another vsync redraw.
    pub(in crate::app) fn should_notify_timeline_motion_frame(
        &mut self,
        session_id: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = cx.background_executor().now();
        self.with_session_view_for_render(session_id, |this| {
            this.timeline_smooth_scroll.clear_frame_scheduled();
            let synced = this.flush_timeline_surface_state_outside_draw(cx);
            let stepped = this.step_timeline_smooth_scroll(cx);
            synced
                || stepped
                || this.timeline_smooth_scroll.is_active()
                || this
                    .timeline_live_row_entrances
                    .prune_and_has_active(now, motion::speed_scale())
                || this.timeline_streaming_pacer.has_backlog()
        })
    }

    pub(in crate::app) fn request_timeline_scroll_to_latest(&mut self) {
        self.timeline_scroll_to_latest_pending = true;
    }

    /// Resumes bottom-follow from the floating "return to bottom" affordance
    /// with a smooth damped glide (or an immediate snap under reduced motion).
    pub(in crate::app) fn request_timeline_smooth_jump_to_latest(&mut self) {
        self.timeline_scroll_wheel_idle_task = None;
        self.reset_timeline_wheel_bridge();
        self.timeline_scroll_anchor_pending = false;
        self.timeline_follow.set_following_bottom(true);
        self.request_timeline_scroll_to_latest();
        if self.timeline_smooth_scroll_allowed()
            && self.timeline_scroll.max_offset_for_scrollbar().y > px(0.0)
        {
            let was_following_tail = self.timeline_scroll.is_following_tail();
            if was_following_tail {
                self.timeline_scroll.pause_following_tail();
            }
            self.timeline_smooth_scroll
                .arm_jump_to_bottom(was_following_tail);
        }
    }

    /// Land the timeline on the turn the reader just sent.
    ///
    /// Sending is an explicit instruction to look at the message that was sent,
    /// so it outranks the scroll position that preceded it: a reader who had
    /// scrolled up into the history still gets the new turn, which would
    /// otherwise be appended below the fold with nothing but the unread pill to
    /// announce it. Resuming bottom-follow also clears the unread count and the
    /// preserved anchor, so the returned viewport is exact rather than a later
    /// correction. The wheel-idle task is dropped because it carries the
    /// decision made before the send and would restore it the moment it fires.
    pub(in crate::app) fn focus_timeline_on_sent_message(&mut self) {
        self.timeline_scroll_wheel_idle_task = None;
        self.reset_timeline_wheel_bridge();
        self.timeline_scroll_anchor_pending = false;
        self.timeline_follow.set_following_bottom(true);
        self.request_timeline_scroll_to_latest();
        if self.timeline_smooth_scroll_allowed()
            && self.timeline_scroll.max_offset_for_scrollbar().y > px(0.0)
        {
            let was_following_tail = self.timeline_scroll.is_following_tail();
            if was_following_tail {
                self.timeline_scroll.pause_following_tail();
            }
            self.timeline_smooth_scroll
                .arm_jump_to_bottom(was_following_tail);
        }
    }

    /// Lands the transcript on the live edge when the reader asked to follow it.
    ///
    /// Resolved before [`Self::sync_timeline_list_rows`], because the list only
    /// takes a row count through a reset and a reset drops the anchor
    /// `scroll_timeline_to_latest` just set: `scroll_to_end` on an empty list is
    /// a no-op, so the count has to be in place before the end can be named at
    /// all.
    pub(in crate::app) fn apply_pending_timeline_scroll(&mut self) {
        if std::mem::take(&mut self.timeline_scroll_to_latest_pending)
            && self.timeline_follow.following_bottom
            && self.timeline_scroll_wheel_idle_task.is_none()
            && !self.timeline_scrollbar_interaction_active
        {
            if self.timeline_smooth_scroll.is_active()
                && self.timeline_smooth_scroll_allowed()
                && self.timeline_viewport.size.height > px(0.0)
            {
                if self.timeline_scroll.is_following_tail() {
                    self.timeline_scroll.pause_following_tail();
                }
            } else {
                self.timeline_smooth_scroll.cancel();
                self.scroll_timeline_to_latest();
            }
        }
    }

    /// Puts the reader back on their row when the document shrank under them.
    ///
    /// A row above the viewport that measures shorter than the hint it was
    /// seeded with takes height out of the document. An offset that no longer
    /// fits is resolved by the list clamping it to the new end, and that moves
    /// the viewport by however much the document lost — a screen, when the row
    /// that shrank is a long turn. While the reader is scrolled up, their place
    /// is the row they were reading, so it is restored by row instead of being
    /// left to the clamp.
    pub(in crate::app) fn keep_the_reader_out_of_the_clamp(&mut self) {
        if self.timeline_follow.following_bottom
            || self.timeline_scroll_wheel_idle_task.is_some()
            || self.timeline_scrollbar_interaction_active
            || self.timeline_scroll_anchor_pending
            || self.pending_timeline_reveal_delta != px(0.0)
        {
            return;
        }
        // An anchor named past the last row is the list's own "at the end", not
        // a position that was clamped: its offset is the whole document, which
        // is a viewport beyond the last offset it can actually travel. Treating
        // that as a clamp would restore the reader to their row on the first
        // frame after they left the live edge — a jump of exactly one screen.
        if self.timeline_scroll.logical_scroll_top().item_ix >= self.timeline_scroll.item_count() {
            return;
        }
        let max_offset = self.timeline_scroll.max_offset_for_scrollbar().y;
        let offset = self.timeline_scroll.scroll_px_offset_for_scrollbar().y;
        // The offset at the true bottom already runs past `max_offset` by the
        // list's top padding, which scrolls with the content: comparing against
        // the bare maximum calls every frame at the bottom a clamp.
        let reach = max_offset + px(self.timeline_list_padding_top_px);
        if max_offset <= px(0.0) || -offset <= reach {
            return;
        }
        self.apply_timeline_scroll_anchor();
    }

    /// Puts a captured anchor back under the viewport top.
    ///
    /// Resolved *after* [`Self::sync_timeline_list_rows`], so the restore lands on
    /// the table the reset installed and is clamped against its extent. A reader
    /// who asked to follow the bottom already has their place, and
    /// [`Self::apply_timeline_scroll_anchor`] refuses while following.
    pub(in crate::app) fn apply_pending_timeline_anchor(&mut self) {
        if std::mem::take(&mut self.timeline_scroll_anchor_pending) {
            self.apply_timeline_scroll_anchor();
        }
    }

    /// Holds the timeline for a disclosure the reader is toggling.
    ///
    /// Opening a row of a finished turn is an instruction about that row, not
    /// about the live edge: following the bottom would grow it upward, out from
    /// under the pointer, and lift whatever was on screen with it. Leave the
    /// follow and the row opens below an unmoved screen, the way it does
    /// anywhere else in the timeline. A turn still running stays on the live
    /// edge, which is where the reader is watching it arrive, and so does a row
    /// closing there: it gives height back to a viewport that has to come down
    /// to meet it either way.
    pub(in crate::app) fn hold_timeline_for_disclosure(
        &mut self,
        turn_id: Option<&str>,
        opening: bool,
    ) {
        // A row of the child Agent rail names a turn of another timeline: this
        // one's screen and follow are not that row's to move.
        let Some(turn) = turn_id.and_then(|turn_id| {
            self.conversation_turns_cache
                .iter()
                .rev()
                .find(|turn| turn.id == turn_id)
        }) else {
            return;
        };
        let holds_screen = opening && timeline_turn_finished(turn);
        self.timeline_smooth_scroll.cancel();
        if holds_screen {
            // The idle task carries a decision made before this click.
            self.timeline_scroll_wheel_idle_task = None;
            self.reset_timeline_wheel_bridge();
            self.timeline_follow.set_following_bottom(false);
        }
        self.capture_timeline_scroll_anchor();
        self.timeline_disclosure_holds_screen = holds_screen;
        // A body with no spring lands in the next frame, against a stale box.
        self.timeline_disclosure_animating = true;
    }

    /// Readies a turn for a disclosure that changes its height.
    ///
    /// The turn and its process units keep their measured extents as the seed
    /// for the next prepaint. Dropping them hands the row table an estimate,
    /// and at the bottom edge the scroll offset is resolved from that table, so
    /// the whole timeline would jump for a frame and come back.
    pub(in crate::app) fn prepare_timeline_disclosure(
        &mut self,
        turn_id: Option<&str>,
        opening: bool,
    ) {
        self.hold_timeline_for_disclosure(turn_id, opening);
        if let Some(turn_id) = turn_id {
            self.remeasure_timeline_turn(turn_id);
        }
    }

    /// Toggles a disclosure kept in [`Self::timeline_command_expansion`].
    pub(in crate::app) fn set_timeline_disclosure(
        &mut self,
        row_id: String,
        turn_id: Option<&str>,
        expanded: bool,
    ) {
        self.prepare_timeline_disclosure(turn_id, expanded);
        self.timeline_command_expansion.insert(row_id, expanded);
    }

    /// Whether the card of the subagent `subagent_ref` names is open. Cards
    /// start collapsed, like Claude Code's own.
    pub(in crate::app) fn timeline_subagent_card_expanded(&self, subagent_ref: &str) -> bool {
        self.timeline_command_expansion
            .get(&timeline_subagent_card_key(subagent_ref))
            .copied()
            .unwrap_or(false)
    }

    /// Hashes what a turn's subagent cards draw beyond their launching rows:
    /// for every subagent with rows, whether its card is open, how many rows
    /// it holds and how far they reach, and each nested row's own state and
    /// disclosure. Cost is in nested rows, which a turn without subagents
    /// does not have.
    pub(in crate::app) fn hash_timeline_subagent_shape(
        &self,
        turn: &TimelineConversationTurn,
        hasher: &mut impl std::hash::Hasher,
    ) {
        turn.subagent_rows.len().hash(hasher);
        for (subagent_ref, rows) in &turn.subagent_rows {
            subagent_ref.hash(hasher);
            self.timeline_subagent_card_expanded(subagent_ref)
                .hash(hasher);
            rows.len().hash(hasher);
            rows.iter().map(|row| row.last_sequence).max().hash(hasher);
            for row in rows {
                self.hash_timeline_subagent_row(row, hasher);
            }
        }
    }

    /// One row's part of [`Self::hash_timeline_subagent_shape`].
    pub(in crate::app) fn hash_timeline_subagent_row(
        &self,
        row: &TimelineRow,
        hasher: &mut impl std::hash::Hasher,
    ) {
        row.id.hash(hasher);
        std::mem::discriminant(&row.kind).hash(hasher);
        row.streaming.hash(hasher);
        row.failed.hash(hasher);
        row.pending_permission.hash(hasher);
        row.body.is_empty().hash(hasher);
        self.timeline_command_expansion
            .get(&row.id)
            .copied()
            .hash(hasher);
        self.reasoning_expansion.get(&row.id).copied().hash(hasher);
        row.subagent_ref
            .as_deref()
            .map(|subagent_ref| self.timeline_subagent_card_expanded(subagent_ref))
            .hash(hasher);
    }

    /// Hashes the card state of every subagent launched straight from the
    /// turn's own rows, including cards that hold no rows yet.
    pub(in crate::app) fn hash_timeline_subagent_launches(
        &self,
        turn: &TimelineConversationTurn,
        hasher: &mut impl std::hash::Hasher,
    ) {
        for row in turn
            .process_rows
            .iter()
            .filter(|row| row.subagent_ref.is_some())
        {
            self.hash_timeline_subagent_row(row, hasher);
        }
    }

    /// The content revision of the process unit a row paints.
    ///
    /// A subagent card's height follows the rows nested under it and whether
    /// it is open, none of which moves the launching row's own sequence, so a
    /// card folds them in. A nested card does the same, one level per launch.
    pub(in crate::app) fn timeline_process_row_revision(
        &self,
        turn: &TimelineConversationTurn,
        row: &TimelineRow,
    ) -> i64 {
        let Some(subagent_ref) = row.subagent_ref.as_deref() else {
            return row.last_sequence;
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        row.last_sequence.hash(&mut hasher);
        let mut pending = vec![(subagent_ref, 0usize)];
        while let Some((subagent_ref, depth)) = pending.pop() {
            subagent_ref.hash(&mut hasher);
            let expanded = self.timeline_subagent_card_expanded(subagent_ref);
            expanded.hash(&mut hasher);
            let Some(rows) = turn.subagent_rows.get(subagent_ref) else {
                continue;
            };
            rows.len().hash(&mut hasher);
            for nested in rows {
                nested.last_sequence.hash(&mut hasher);
                self.hash_timeline_subagent_row(nested, &mut hasher);
                if expanded
                    && depth + 1 < SUBAGENT_NESTING_LIMIT
                    && let Some(child) = nested.subagent_ref.as_deref()
                {
                    pending.push((child, depth + 1));
                }
            }
        }
        hasher.finish() as i64
    }

    /// Whether this frame's rows are drawn against the bottom of their boxes.
    ///
    /// A row's box is the height the previous frame measured, so while a
    /// disclosure travels the content is a frame ahead of it. Top-aligned, that
    /// difference lands on the box's bottom edge, which is harmless anywhere a
    /// reader is holding the top of the screen still. On the bottom edge it is
    /// the visible edge: the content below the disclosure is thrown down by a
    /// frame of the spring and comes back, and a closing row flashes a blank
    /// band. Hanging the rows from the bottom keeps that edge exact and moves
    /// the difference to the top of the turn.
    ///
    /// The windowed run and group body place their rows the same way, because
    /// each reserves a height another frame behind the rows it places. See
    /// [`timeline_window_origins`].
    ///
    /// Only a disclosure may do this. A stream's shorter reparse is held in
    /// place by the same slack, and hanging it would bounce the whole turn.
    pub(in crate::app) fn timeline_rows_hang_from_bottom(&self) -> bool {
        self.timeline_rows_hang_from_bottom_cached
    }

    /// Resolves [`Self::timeline_rows_hang_from_bottom`] for this frame.
    ///
    /// The row builders run while `gpui::list` holds its own layout borrow, and
    /// reading the list's scroll state from inside that borrow panics. The
    /// decision is therefore taken once, before the element is built, and every
    /// row builder in the frame reads the cached answer.
    pub(in crate::app) fn resolve_timeline_rows_hang_from_bottom(&mut self) {
        self.timeline_rows_hang_from_bottom_cached = self.timeline_disclosure_settle_frames > 0
            && !self.timeline_disclosure_holds_screen
            && !self.rendering_child_agent_timeline()
            && self.timeline_scroll.max_offset_for_scrollbar().y > px(0.0)
            && self.timeline_distance_to_bottom() < 1.0;
    }

    /// Picks the follow back up when a disclosure lands on the bottom edge.
    ///
    /// A row opened with the screen held leaves the live edge, and closing it
    /// returns the reader there. Nothing else would resume the follow, because
    /// the reader never scrolled. The handle's extent is still the last
    /// prepaint's, so the distance is taken from the row table this render
    /// settled: a row that opened in one frame would otherwise read as landing
    /// where it started.
    pub(in crate::app) fn resume_timeline_follow_after_disclosure(&mut self) {
        // A disclosure that holds the screen has done exactly what the reader
        // asked for: the row opened below a still viewport. Resuming the follow
        // here would scroll the new content into view and undo the hold, and the
        // landing frame is where that used to happen.
        if std::mem::take(&mut self.timeline_disclosure_holds_screen) {
            return;
        }
        if self.timeline_follow.following_bottom
            || self.timeline_scroll_wheel_idle_task.is_some()
            || self.timeline_scrollbar_interaction_active
        {
            return;
        }
        let content = self
            .timeline_row_sizes
            .iter()
            .map(|row| row.height)
            .sum::<Pixels>()
            + px(self.timeline_list_padding_top_px * 2.0);
        let max_offset = content - self.timeline_scroll.viewport_bounds().size.height;
        let distance = timeline_distance_to_bottom(
            f32::from(self.timeline_scroll.scroll_px_offset_for_scrollbar().y),
            f32::from(max_offset).max(0.0),
        );
        if distance <= AGENT_TIMELINE_DISCLOSURE_LANDING_SLACK_PX {
            self.timeline_follow.set_following_bottom(true);
            self.request_timeline_scroll_to_latest();
        }
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(in crate::app) fn timeline_row_heights(&self) -> Vec<f32> {
        self.timeline_row_sizes
            .iter()
            .map(|row_size| f32::from(row_size.height))
            .collect()
    }

    /// Remember the row under the viewport top while the reader is not
    /// following the bottom, so the same conversation content can be restored
    /// after a session switch or an authoritative replacement.
    ///
    /// The row is captured twice over: by the turn id it has now, and by the
    /// sequence range that turn covers. The id is the fast path, but a page
    /// landing above the reader renames the leading turn — see
    /// [`TimelineAnchorSpan`] — and the range is what survives that.
    pub(in crate::app) fn capture_timeline_scroll_anchor(&mut self) {
        if self.timeline_follow.following_bottom
            || self.timeline_row_sizes.len() != self.conversation_turns_cache.len()
        {
            return;
        }
        // The list's own anchor is the reader's place: a row and the distance
        // into it. Reading it costs nothing, where the old pixel offset had to
        // be resolved against a copy of every row's height, so the render can
        // keep this current on every frame — and an anchor that is always
        // current cannot restore a place the reader has already scrolled away
        // from, which is a jump in whichever direction they went.
        let top = self.timeline_scroll.logical_scroll_top();
        let last_row = self.conversation_turns_cache.len().saturating_sub(1);
        // An anchor past the last row is how the list names its end. It names no
        // row and no distance into one, so reading `offset_in_item` off it would
        // record the *top* of the last row as the reader's place — and a restore
        // of that anchor lands a screen above the live edge, which is exactly a
        // reader on the bottom being thrown up the conversation. The place that
        // anchor paints is the bottom of the last row.
        let (row_index, offset_in_row) = if top.item_ix > last_row {
            let height = self
                .timeline_row_sizes
                .get(last_row)
                .map(|row| row.height)
                .unwrap_or(px(0.0));
            let viewport = self.timeline_scroll.viewport_bounds().size.height;
            (last_row, (height - viewport).max(px(0.0)))
        } else {
            (top.item_ix, top.offset_in_item)
        };
        let Some(turn) = self.conversation_turns_cache.get(row_index) else {
            return;
        };
        let Some(span) = timeline_turn_anchor_span(turn) else {
            return;
        };
        let turn_id = turn.id.clone();
        self.timeline_follow.preserve_anchor_at(
            turn_id,
            span,
            f32::from(offset_in_row).round() as i32,
        );
    }

    /// The row the captured anchor names, in the row table that is current now.
    ///
    /// The id wins when it still exists, because it names the turn outright.
    /// A window change can rename that turn, so the recorded range is the
    /// fallback: the turn overlapping it most is the one the reader was
    /// looking at, and a row that shares no sequence with it was not that turn.
    pub(in crate::app) fn timeline_anchor_row_index(&self) -> Option<usize> {
        if let Some(turn_id) = self.timeline_follow.anchor_row_id.as_deref()
            && let Some(row_index) = self
                .conversation_turns_cache
                .iter()
                .position(|turn| turn.id == turn_id)
        {
            return Some(row_index);
        }
        let span = self.timeline_follow.anchor_span?;
        self.conversation_turns_cache
            .iter()
            .enumerate()
            .filter_map(|(row_index, turn)| {
                let turn = timeline_turn_anchor_span(turn)?;
                let overlap = span.overlap(turn.first_sequence, turn.last_sequence);
                (overlap > 0).then_some((row_index, overlap))
            })
            .max_by_key(|(_, overlap)| *overlap)
            .map(|(row_index, _)| row_index)
    }

    /// Put the captured anchor back under the viewport top against the current
    /// row table. Returns whether an anchor was applied.
    ///
    /// An anchor this table cannot resolve is not left to the list to settle:
    /// see [`Self::settle_timeline_anchor_on_oldest_row`].
    pub(in crate::app) fn apply_timeline_scroll_anchor(&mut self) -> bool {
        if self.timeline_follow.following_bottom {
            return false;
        }
        // The anchor is a row and a distance into it, so it is placed as one:
        // a pixel offset would be mapped back through the list's own heights and
        // its padding, and the padding is exactly the bias that mapping adds.
        if let Some(row_index) = self.timeline_anchor_row_index() {
            self.timeline_scroll.scroll_to(gpui::ListOffset {
                item_ix: row_index,
                offset_in_item: px(self.timeline_follow.anchor_offset_px as f32),
            });
            return true;
        }
        // An anchor that resolved to nothing means the row table no longer holds
        // the turn the reader was reading — a replacement installed a window
        // that starts somewhere below it, and no offset in the old window means
        // anything here. The offset that was left behind is the old window's,
        // and it is beyond this one's range, so the list clamps it to the newest
        // row: the reader is thrown forward to the live edge, which is exactly
        // the "scroll went back by itself" report. Land on the oldest row the
        // window does hold instead, and move the anchor there with it, so a
        // later geometry change or history page does not re-apply the lost turn.
        if self.timeline_follow.has_anchor() {
            self.settle_timeline_anchor_on_oldest_row();
        }
        false
    }

    /// Holds the oldest row of the current window, abandoning an anchor the
    /// installed window cannot honour.
    ///
    /// The alternative — keeping the old offset — is not a neutral choice: it
    /// describes a window with more content above it than this one has, and the
    /// virtual list resolves that by clamping to the newest row.
    pub(in crate::app) fn settle_timeline_anchor_on_oldest_row(&mut self) {
        self.timeline_scroll
            .set_offset_from_scrollbar(point(px(0.0), px(0.0)));
        let Some((turn_id, span)) = self
            .conversation_turns_cache
            .first()
            .and_then(|turn| timeline_turn_anchor_span(turn).map(|span| (turn.id.clone(), span)))
        else {
            return;
        };
        // The offset that maps to the top of the list is the top padding
        // cancelled out, which is the anchor `offset 0` resolves from.
        let offset_in_row = -(self.timeline_list_padding_top_px.round() as i32);
        self.timeline_follow
            .preserve_anchor_at(turn_id, span, offset_in_row);
    }

    /// Refreshes the per-session interior-mutable wheel bridge snapshot so the
    /// `.on_scroll` handler can debounce repeated wheel events and drive
    /// discrete wheel smoothing without calling `VibexWorkbench::update`.
    pub(in crate::app) fn sync_timeline_wheel_bridge(&self) {
        let mut bridge = self.timeline_wheel_bridge.borrow_mut();
        bridge.idle_task_active = self.timeline_scroll_wheel_idle_task.is_some();
        bridge.needs_gesture_start_sync = self.timeline_follow.following_bottom
            || self.timeline_smooth_scroll.is_active()
            || self.timeline_scroll_to_latest_pending
            || self.timeline_scroll_anchor_pending
            || self.pending_session_search_reveal_item_id.is_some()
            || self.pending_permission_reveal_item_id.is_some();
        bridge.can_prefetch_older = !self.agent_loading
            && self.timeline_load_updates.upgrade().is_none()
            && self.timeline_has_older
            && self.timeline_older_in_flight < AGENT_TIMELINE_OLDER_MAX_IN_FLIGHT;
        bridge.reduced_motion = self.ui_state.appearance.reduced_motion;
        bridge.padding_top_px = self.timeline_list_padding_top_px;
    }

    pub(in crate::app) fn reset_timeline_wheel_bridge(&self) {
        self.timeline_wheel_bridge.borrow_mut().reset_gesture();
    }

    pub(in crate::app) fn handle_timeline_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        line_height: Pixels,
        cx: &mut Context<Self>,
    ) {
        // The wheel reports lines for a mouse and pixels for a trackpad, and the
        // list scrolls by pixels. `pixel_delta` is the list's own conversion, so
        // the trace compares like with like; reading the raw line count made
        // every frame look like it moved twenty times further than the wheel
        // asked, which is noise exactly where the answer should be.
        let delta_y = f32::from(event.delta.pixel_delta(line_height).y);
        if delta_y == 0.0 || self.timeline_scroll.max_offset_for_scrollbar().y <= px(0.0) {
            return;
        }
        #[cfg(debug_assertions)]
        {
            // The offset moves by this much in the direction the wheel asked;
            // `trace_timeline_scroll` tells that apart from anything else that
            // moved the list.
            self.timeline_trace.expected += px(delta_y);
        }

        self.timeline_scroll_wheel_idle_task = None;
        self.timeline_scroll_to_latest_pending = false;
        self.timeline_scroll_anchor_pending = false;
        self.timeline_smooth_scroll.cancel();
        // A manual scroll outranks a reveal that never landed, so a match the
        // user scrolled away from is not yanked back into view later.
        self.pending_session_search_reveal_item_id = None;
        self.pending_permission_reveal_item_id = None;
        self.timeline_follow.set_following_bottom(false);
        let scrolled_toward_bottom = delta_y < 0.0;
        {
            let mut bridge = self.timeline_wheel_bridge.borrow_mut();
            bridge.last_wheel_at = Some(cx.background_executor().now());
            bridge.scrolled_toward_bottom = scrolled_toward_bottom;
            bridge.idle_task_active = true;
            bridge.needs_gesture_start_sync = false;
            if matches!(
                event.delta,
                gpui::ScrollDelta::Pixels(_) | gpui::ScrollDelta::Pages(_)
            ) {
                bridge.smoother.cancel();
            }
        }
        if !scrolled_toward_bottom && self.timeline_older_in_flight == 0 {
            // `gpui::list` has already applied this wheel step in bubble phase,
            // and active scroll frames repaint only `TimelineSurfaceView` so
            // `render_agent_workbench_for` does not run until inertia settles.
            // Kick off the older-page read as soon as an upward scroll crosses
            // the prefetch threshold without notifying the workbench mid-scroll.
            self.prefetch_older_timeline_if_needed(cx);
        }
        // A wheel event is routed to the pane under the pointer, which is not
        // necessarily the focused one, so the follow state just cleared above
        // belongs to the session this handler was borrowed for. Carry it into
        // the idle task: applying the resume to whichever view is borrowed when
        // the timer fires is what let a pane the reader scrolled away from snap
        // itself back to the bottom as its session kept streaming.
        let session_id = self.view_session_id.clone();
        let wheel_bridge = self.timeline_wheel_bridge.clone();
        // Trackpad inertia and discrete wheel smoothing emit more updates after
        // the first event; wait until both are idle before resuming follow or
        // repainting the shell overlays.
        self.timeline_scroll_wheel_idle_task = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(AGENT_TIMELINE_SCROLL_IDLE_DELAY)
                .await;
            loop {
                let remaining = {
                    let now = cx.background_executor().now();
                    let state = wheel_bridge.borrow();
                    if state.smoother.is_active() {
                        Duration::from_millis(32)
                    } else if let Some(last) = state.last_wheel_at {
                        AGENT_TIMELINE_SCROLL_IDLE_DELAY
                            .saturating_sub(now.saturating_duration_since(last))
                    } else {
                        Duration::ZERO
                    }
                };
                if remaining.is_zero() {
                    break;
                }
                cx.background_executor().timer(remaining).await;
            }
            let _ = entity.update(cx, |this, cx| {
                this.with_session_view_for_render(session_id.as_ref(), |this| {
                    let scrolled_toward_bottom =
                        this.timeline_wheel_bridge.borrow().scrolled_toward_bottom;
                    this.timeline_wheel_bridge.borrow_mut().idle_task_active = false;
                    this.timeline_scroll_wheel_idle_task = None;
                    let should_follow = timeline_should_resume_follow_after_scroll_idle(
                        scrolled_toward_bottom,
                        this.timeline_distance_to_bottom(),
                        this.timeline_scrollbar_interaction_active,
                    );
                    this.timeline_follow.set_following_bottom(should_follow);
                    if should_follow {
                        this.request_timeline_scroll_to_latest();
                    }
                    this.notify_timeline_surfaces(cx);
                });
            });
        }));
    }

    pub(in crate::app) fn begin_timeline_scrollbar_interaction(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.timeline_scroll.viewport_bounds();
        if event.button != MouseButton::Left
            || self.timeline_scroll.max_offset_for_scrollbar().y <= px(0.0)
            || !bounds.contains(&event.position)
            || event.position.x < bounds.right() - px(AGENT_TIMELINE_SCROLLBAR_HIT_WIDTH_PX)
        {
            return;
        }

        self.timeline_scroll_wheel_idle_task = None;
        self.reset_timeline_wheel_bridge();
        self.timeline_scrollbar_interaction_active = true;
        self.timeline_scroll_to_latest_pending = false;
        self.timeline_scroll_anchor_pending = false;
        self.timeline_smooth_scroll.cancel();
        self.pending_session_search_reveal_item_id = None;
        self.pending_permission_reveal_item_id = None;
        self.timeline_follow.set_following_bottom(false);
        self.notify_timeline_surfaces(cx);
    }

    pub(in crate::app) fn finish_timeline_scrollbar_interaction(&mut self, cx: &mut Context<Self>) {
        if !self.timeline_scrollbar_interaction_active {
            return;
        }
        self.timeline_scrollbar_interaction_active = false;
        let should_follow = self.timeline_is_near_bottom();
        self.timeline_follow.set_following_bottom(should_follow);
        if should_follow {
            self.request_timeline_scroll_to_latest();
        } else if self.timeline_older_in_flight == 0 {
            self.prefetch_older_timeline_if_needed(cx);
        }
        self.notify_timeline_surfaces(cx);
    }

    pub(in crate::app) fn scroll_to_timeline_turn_top(
        &mut self,
        turn_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(turn_index) = self
            .conversation_turns()
            .iter()
            .position(|turn| turn.id == turn_id)
        else {
            return;
        };

        self.timeline_scroll_wheel_idle_task = None;
        self.timeline_follow.set_following_bottom(false);
        self.timeline_scroll_to_latest_pending = false;
        self.timeline_scroll_anchor_pending = false;
        self.timeline_smooth_scroll.cancel();
        self.timeline_scroll.scroll_to(gpui::ListOffset {
            item_ix: turn_index,
            offset_in_item: px(0.0),
        });
        cx.notify();
    }

    /// Scrolls the timeline to the card the permission alert points at.
    ///
    /// The alert names a request rather than a row: its card can sit inside a
    /// collapsed process section and, in a long conversation, outside the
    /// rendered window. The turn is expanded and centered first, then the row
    /// itself is revealed once it has been laid out.
    pub(in crate::app) fn reveal_pending_permission_card(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.pending_permission_reveal_target() else {
            return;
        };
        self.timeline_scroll_wheel_idle_task = None;
        self.timeline_follow.set_following_bottom(false);
        self.timeline_scroll_to_latest_pending = false;
        self.timeline_scroll_anchor_pending = false;
        self.timeline_smooth_scroll.cancel();
        self.pending_session_search_reveal_item_id = None;
        self.timeline_process_expansion
            .insert(target.turn_id.clone(), true);
        self.invalidate_timeline_turn_measurement(&target.turn_id);
        self.rebuild_timeline_sizes();
        self.pending_permission_reveal_item_id = Some(target.item_id);
        self.timeline_scroll
            .scroll_to_reveal_item(target.turn_index);
        cx.notify();
    }

    /// The newest pending request the alert covers, as a scroll target.
    ///
    /// The turns come from the same projection the virtual list renders, so the
    /// index it returns addresses the row table the scroll is resolved against.
    pub(in crate::app) fn pending_permission_reveal_target(
        &mut self,
    ) -> Option<PendingPermissionRevealTarget> {
        let turns = self.conversation_turns_cached();
        turns
            .iter()
            .enumerate()
            .rev()
            .find_map(|(turn_index, turn)| {
                if !turn.pending_permission {
                    return None;
                }
                let row = turn
                    .process_rows
                    .iter()
                    .rev()
                    .find(|row| row.pending_permission)?;
                let item_id = row.item_ids.last()?.clone();
                Some(PendingPermissionRevealTarget {
                    turn_id: turn.id.clone(),
                    turn_index,
                    item_id,
                })
            })
    }

    /// Scrolls the timeline to an approximate vertical fraction inside `turn_id`
    /// (used by the long-response Markdown outline TOC).
    pub(in crate::app) fn scroll_to_timeline_turn_fraction(
        &mut self,
        turn_id: &str,
        fraction: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(turn_index) = self
            .conversation_turns()
            .iter()
            .position(|turn| turn.id == turn_id)
        else {
            return;
        };
        let clamped = fraction.clamp(0.0, 0.96);
        let offset_in_item = self
            .timeline_measured_turn_heights
            .get(turn_id)
            .copied()
            .map(|height| px((height * clamped).max(0.0)))
            .unwrap_or(px(0.0));
        self.timeline_scroll_wheel_idle_task = None;
        self.timeline_follow.set_following_bottom(false);
        self.timeline_scroll_to_latest_pending = false;
        self.timeline_scroll_anchor_pending = false;
        self.timeline_smooth_scroll.cancel();
        self.timeline_scroll.scroll_to(gpui::ListOffset {
            item_ix: turn_index,
            offset_in_item,
        });
        cx.notify();
    }

    /// Returns the newest pending [`vibex_core::PermissionRequest`] in the live
    /// timeline session, paired with its owning session ID.
    pub(in crate::app) fn active_pending_permission_request(
        &mut self,
    ) -> Option<(VibexSessionId, vibex_core::PermissionRequest)> {
        let session_id = self.timeline.session_id.clone()?;
        let turns = self.conversation_turns_cached();
        let row = turns.iter().rev().find_map(|turn| {
            if !turn.pending_permission {
                return None;
            }
            turn.process_rows
                .iter()
                .rev()
                .find(|row| row.pending_permission)
                .cloned()
        })?;
        let request = self.permission_request_for_row(&row)?;
        Some((session_id, request))
    }

    /// Hides the permission alert for the live session and refreshes the state
    /// the sidebar shows for it.
    ///
    /// Dismissing the alert is a view decision: the request stays pending and
    /// the Agent stays parked. It is persisted with the rest of the UI state,
    /// so acknowledging a request survives a restart. The refresh keeps the
    /// sidebar row honest — it reads the session's latest state instead of the
    /// state the alert was raised against.
    pub(in crate::app) fn dismiss_pending_permission_alert(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.timeline.session_id.clone() else {
            return;
        };
        if let Some(signature) = self.pending_permission_alert_signature() {
            self.ui_state
                .session
                .dismissed_permission_alerts
                .insert(session_id.as_str().to_string(), signature);
            self.queue_ui_state();
        }
        self.load_agent_overview(cx);
        if self.selected_session_id.as_ref() == Some(&session_id) {
            self.refresh_selected_agent_timeline(cx);
        }
        cx.notify();
    }

    /// Whether the alert stays hidden for the requests currently pending.
    ///
    /// A dismissal only holds while the same set is pending: answering one
    /// request and receiving the next changes the signature, so the alert comes
    /// back rather than staying dismissed for the rest of the session.
    pub(in crate::app) fn permission_alert_is_dismissed(
        &self,
        session_id: Option<&VibexSessionId>,
    ) -> bool {
        let Some(session_id) = session_id else {
            return false;
        };
        let Some(signature) = self.pending_permission_alert_signature() else {
            return false;
        };
        self.ui_state
            .session
            .dismissed_permission_alerts
            .get(session_id.as_str())
            .is_some_and(|dismissed| dismissed == &signature)
    }

    /// Whether the permission alert belongs on screen for this pane.
    ///
    /// The banner, its dismissal and the frame after a click all read this one
    /// answer, so the three can never disagree. Two conditions make a request
    /// answerable: the window still holds it unresolved (the signature), and
    /// the session's persisted state can still be parked on it. An interrupt
    /// can cancel the native callback without a resolution item ever reaching a
    /// client, and a settled, failed or closed session has no surface left to
    /// answer its card; that is when the banner must go away for good instead
    /// of coming back on the next frame.
    ///
    /// A session this pane cannot look up keeps its alert: an optimistic
    /// session is registered a moment later, and hiding a request the reader
    /// could answer is worse than showing one that is about to be.
    pub(in crate::app) fn permission_alert_is_pending(
        &self,
        session_id: Option<&VibexSessionId>,
    ) -> bool {
        let Some(session_id) = session_id else {
            return false;
        };
        if self.pending_permission_alert_signature().is_none() {
            return false;
        }
        if self.permission_alert_is_dismissed(Some(session_id)) {
            return false;
        }
        self.registered_session(session_id.as_str())
            .is_none_or(|session| {
                session_awaits_user_input(
                    session.display_state(),
                    &self.pending_user_request_ids,
                    session_id.as_str(),
                )
            })
    }

    /// The pending-request set the alert covers, as one comparable string.
    ///
    /// A resolution settles its request for the whole session, not for the turn
    /// the projection happened to put it in: a steer, an interrupt and a fresh
    /// prompt all split the turn, and the item that answers a card can land
    /// after that split. Reading the window's requests and resolutions is what
    /// keeps the signature — and with it the banner and its dismissal — from
    /// claiming a card is still open once it has been answered elsewhere.
    pub(in crate::app) fn pending_permission_alert_signature(&self) -> Option<String> {
        let pending = self.timeline.pending_permission_ids();
        (!pending.is_empty()).then(|| pending.into_iter().collect::<Vec<_>>().join("|"))
    }

    pub(in crate::app) fn clear_suggestions(&mut self) {
        self.composer_suggestions.entries.clear();
        self.composer_suggestions.phrases.clear();
        self.composer_suggestions.delegations.clear();
        self.composer_suggestions.sessions.clear();
        self.composer_suggestions.tab = ComposerSuggestionTab::default();
        self.composer_suggestions.selection.dismiss();
        self.composer_suggestions.delegation_action = ComposerDelegationAction::default();
        self.composer_suggestions.scroll.scroll_to_item(0);
        self.composer_suggestions.context = None;
        self.suggestion_dismissed = None;
        self.composer_suggestions.loading = false;
        self.composer_suggestions.request_serial =
            self.composer_suggestions.request_serial.saturating_add(1);
    }

    /// The textarea a composer target writes into.
    ///
    /// The session target is the *borrowed* view's textarea, so a group pane
    /// reads and writes the composer of the session it is showing.
    pub(in crate::app) fn input_for_composer_target(
        &self,
        target: ComposerTarget,
    ) -> Option<Entity<TextareaState>> {
        match target {
            ComposerTarget::Session => self.composer_input_entity(),
            ComposerTarget::NewSession => Some(self.new_session_input.clone()),
        }
    }

    pub(in crate::app) fn sync_composer_command_entry(&mut self, target: ComposerTarget, cx: &App) {
        let Some(input) = self.input_for_composer_target(target) else {
            return;
        };
        let raw_text = input.read(cx).value().to_string();
        let (text, _) = composer_submission_payload(
            &raw_text,
            match target {
                ComposerTarget::Session => &self.composer_attachments,
                ComposerTarget::NewSession => &self.new_session_attachments,
            },
        );
        let entry = match target {
            ComposerTarget::Session => self.composer_command_entry.as_ref(),
            ComposerTarget::NewSession => self.new_session_command_entry.as_ref(),
        };
        if !command_entry_matches_draft(&text, entry) {
            match target {
                ComposerTarget::Session => self.composer_command_entry = None,
                ComposerTarget::NewSession => self.new_session_command_entry = None,
            }
        }
    }

    pub(in crate::app) fn refresh_suggestions(
        &mut self,
        target: ComposerTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.input_for_composer_target(target) else {
            return;
        };
        let composition_active = input.update(cx, |input, cx| {
            EntityInputHandler::marked_text_range(input, window, cx).is_some()
        });
        if composition_active {
            if self
                .composer_suggestions
                .context
                .as_ref()
                .is_some_and(|context| context.target == target)
            {
                self.clear_suggestions();
                cx.notify();
            }
            return;
        }

        self.refresh_suggestions_for_current_token(target, cx);
    }

    pub(in crate::app) fn refresh_suggestions_for_current_token(
        &mut self,
        target: ComposerTarget,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.input_for_composer_target(target) else {
            return;
        };

        let value = input.read(cx).value().to_string();
        let selection = input.read(cx).selected_range();
        let trigger = composer_trigger_for_selection(&value, selection);
        match ComposerSuggestionRefresh::decide(
            self.suggestion_dismissed,
            target,
            trigger
                .as_ref()
                .map(|trigger| trigger.character_range.start),
        ) {
            ComposerSuggestionRefresh::Clear => {
                if self
                    .composer_suggestions
                    .context
                    .as_ref()
                    .is_some_and(|context| context.target == target)
                {
                    self.clear_suggestions();
                    cx.notify();
                }
                self.suggestion_dismissed = None;
            }
            // Escape closed this token and no text has changed it since, so a
            // caret move or continued typing must leave the popup closed.
            ComposerSuggestionRefresh::Suppressed => {}
            ComposerSuggestionRefresh::Open => {
                self.suggestion_dismissed = None;
                if let Some(trigger) = trigger {
                    self.request_composer_suggestions(target, trigger, cx);
                }
            }
        }
    }

    pub(in crate::app) fn refresh_active_suggestions(
        &mut self,
        target: ComposerTarget,
        cx: &mut Context<Self>,
    ) {
        if self
            .composer_suggestions
            .context
            .as_ref()
            .is_some_and(|context| context.target == target)
        {
            self.refresh_suggestions_for_current_token(target, cx);
        }
    }

    pub(in crate::app) fn request_composer_suggestions(
        &mut self,
        target: ComposerTarget,
        trigger: ComposerTrigger,
        cx: &mut Context<Self>,
    ) {
        let trigger_kind = match trigger.kind {
            vibex_desktop_model::ComposerTriggerKind::Command => AgentCommandTrigger::Slash,
            vibex_desktop_model::ComposerTriggerKind::File => AgentCommandTrigger::Mention,
            vibex_desktop_model::ComposerTriggerKind::Skill => AgentCommandTrigger::Dollar,
        };
        let (agent_id, provider_profile_id, session_id, workspace_id) = match target {
            ComposerTarget::Session => {
                let Some(session) = self.selected_session().cloned() else {
                    self.composer_suggestions.loading = false;
                    cx.notify();
                    return;
                };
                let selection = self.selected_runtime_selection();
                (
                    selection
                        .as_ref()
                        .map(|selection| selection.agent_id.clone()),
                    selection
                        .as_ref()
                        .and_then(|selection| selection.provider_profile_id().cloned()),
                    Some(session.id),
                    Some(session.workspace_id),
                )
            }
            ComposerTarget::NewSession => {
                let workspace_id = self
                    .new_session_workspace
                    .selected_workspace()
                    .map(|workspace| workspace.id.clone())
                    .or_else(|| self.new_session_workspace.origin_workspace_id.clone());
                (
                    self.new_session_runtime_selection
                        .as_ref()
                        .map(|selection| selection.agent_id.clone()),
                    self.new_session_runtime_selection
                        .as_ref()
                        .and_then(|selection| selection.provider_profile_id().cloned()),
                    None,
                    workspace_id,
                )
            }
        };
        let request = AgentCommandDiscoverRequest {
            agent_id,
            provider_profile_id,
            session_id,
            workspace_id,
            trigger: Some(trigger_kind),
            query: Some(trigger.query),
            limit: Some(COMPOSER_SUGGESTION_MAX_ROWS as u32),
        };
        let context = ComposerSuggestionContext {
            target,
            request: request.clone(),
            character_range: trigger.character_range,
        };
        if self.composer_suggestions.context.as_ref() == Some(&context) {
            return;
        }
        let preserve_rows = self
            .composer_suggestions
            .context
            .as_ref()
            .is_some_and(|current| composer_suggestion_collection_matches(current, &context));

        self.composer_suggestions.request_serial =
            self.composer_suggestions.request_serial.saturating_add(1);
        let request_serial = self.composer_suggestions.request_serial;
        let request_session_id = self.view_session_id.clone();
        self.composer_suggestions.context = Some(context.clone());
        if !preserve_rows {
            // A new trigger kind starts on its first tab: `/` opens on commands
            // and `@` on the workspace files. A query change keeps the rows and
            // the tab, so typing does not bounce the reader back to the first.
            self.composer_suggestions.entries.clear();
            self.composer_suggestions.phrases.clear();
            self.composer_suggestions.delegations.clear();
            self.composer_suggestions.sessions.clear();
            self.composer_suggestions.tab = ComposerSuggestionTab::default();
            self.composer_suggestions.selection.dismiss();
            self.composer_suggestions.delegation_action = ComposerDelegationAction::default();
            self.composer_suggestions.scroll.scroll_to_item(0);
        }
        self.composer_suggestions.loading = true;

        let Some(backend) = self.backend.clone() else {
            self.composer_suggestions.entries.clear();
            self.composer_suggestions.phrases.clear();
            self.composer_suggestions.delegations.clear();
            self.composer_suggestions.sessions.clear();
            self.composer_suggestions.selection.dismiss();
            self.composer_suggestions.delegation_action = ComposerDelegationAction::default();
            self.composer_suggestions.loading = false;
            cx.notify();
            return;
        };

        let is_remote = self.remote_client.is_some();
        let query_lower = request
            .query
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let remote_cache_key = is_remote.then(|| {
            let scope = format!(
                "{}:{}:{}",
                self.runtime_registry.active_runtime_id(),
                request
                    .workspace_id
                    .as_ref()
                    .map(|w| w.as_str())
                    .unwrap_or_default(),
                request
                    .agent_id
                    .as_ref()
                    .map(|a| a.as_str())
                    .unwrap_or_default()
            );
            let kind = match trigger_kind {
                AgentCommandTrigger::Slash => "slash",
                AgentCommandTrigger::Dollar => "dollar",
                AgentCommandTrigger::Mention => "mention",
            };
            (scope, kind.to_string())
        });

        // Instant zero-latency candidates while connected to a remote instance:
        // - `@`: immediately filter already-loaded file tree paths so the popup
        //   tracks every keystroke without waiting on a network round-trip.
        // - `/` and `$`: serve directly from the 60s per-runtime command cache.
        if is_remote {
            match trigger_kind {
                AgentCommandTrigger::Mention => {
                    if let Some(ws_id) = request.workspace_id.as_ref() {
                        let cached_paths =
                            self.code_workbench.read(cx).cached_file_tree_paths(ws_id);
                        if !cached_paths.is_empty() {
                            let instant_entries: Vec<AgentCommandEntry> = cached_paths
                                .into_iter()
                                .filter(|p| {
                                    query_lower.is_empty()
                                        || p.to_ascii_lowercase().contains(&query_lower)
                                })
                                .take(COMPOSER_SUGGESTION_MAX_ROWS)
                                .map(|path| AgentCommandEntry {
                                    id: format!("cached-file:{path}"),
                                    trigger: AgentCommandTrigger::Mention,
                                    source_kind: AgentCommandSourceKind::Reference,
                                    label: path.clone(),
                                    description: None,
                                    insertion_text: format!("@{path}"),
                                    command_name: None,
                                    provider_kind: None,
                                    prompt_id: None,
                                    skill_id: None,
                                    reference_path: Some(path),
                                    selection_behavior:
                                        vibex_core::AgentCommandSelectionBehavior::Insert,
                                    execution_behavior: AgentCommandExecutionBehavior::None,
                                    destructive: false,
                                    metadata: Vec::new(),
                                })
                                .collect();
                            if !instant_entries.is_empty() {
                                self.composer_suggestions.entries = instant_entries;
                                self.reseat_suggestion_selection(false);
                            }
                        }
                    }
                }
                AgentCommandTrigger::Slash | AgentCommandTrigger::Dollar => {
                    if let Some(key) = remote_cache_key.as_ref()
                        && let Some((fetched_at, cached)) =
                            self.remote_composer_command_cache.get(key)
                        && fetched_at.elapsed() < Duration::from_secs(60)
                    {
                        let filtered: Vec<AgentCommandEntry> = cached
                            .iter()
                            .filter(|entry| {
                                query_lower.is_empty()
                                    || entry.label.to_ascii_lowercase().contains(&query_lower)
                                    || entry.command_name.as_deref().is_some_and(|n| {
                                        n.to_ascii_lowercase().contains(&query_lower)
                                    })
                                    || entry.description.as_deref().is_some_and(|d| {
                                        d.to_ascii_lowercase().contains(&query_lower)
                                    })
                            })
                            .take(COMPOSER_SUGGESTION_MAX_ROWS)
                            .cloned()
                            .collect();
                        self.composer_suggestions.entries = filtered;
                        self.composer_suggestions.loading = false;
                        self.reseat_suggestion_selection(false);
                        if let Some(index) = self.composer_suggestions.selection.selected_index {
                            self.composer_suggestions.scroll.scroll_to_item(index);
                        }
                        cx.notify();
                        return;
                    }
                }
            }
        }

        let debounce_ms = if is_remote && !query_lower.is_empty() {
            120
        } else {
            0
        };
        let remote_cache_key_for_store = (is_remote
            && matches!(
                trigger_kind,
                AgentCommandTrigger::Slash | AgentCommandTrigger::Dollar
            )
            && query_lower.is_empty())
        .then_some(remote_cache_key)
        .flatten();

        let runner = if debounce_ms > 0 {
            ComposerDiscovery::Async(gpui_tokio::Tokio::spawn(cx, async move {
                tokio::time::sleep(Duration::from_millis(debounce_ms)).await;
                discover_desktop_composer_commands(backend, request).await
            }))
        } else {
            match trigger_kind {
                // Locally, the `@` lists are the workspace tree and the collaborator
                // catalogue: no provider is asked, and both are file and database
                // work, so they run on the background executor to stay off the
                // async runtime. Against a paired remote authority the same read is
                // a Remote v2 RPC and must run inside Tokio.
                AgentCommandTrigger::Mention if self.remote_client.is_none() => {
                    ComposerDiscovery::Background(cx.background_executor().spawn(async move {
                        discover_desktop_composer_commands(backend, request).await
                    }))
                }
                _ => ComposerDiscovery::Async(gpui_tokio::Tokio::spawn(cx, async move {
                    discover_desktop_composer_commands(backend, request).await
                })),
            }
        };
        self.composer_suggestions.task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.outcome().await;
                let _ = entity.update(cx, |this, cx| {
                    if this.composer_suggestions.request_serial != request_serial
                        || this.composer_suggestions.context.as_ref() != Some(&context)
                        || this.view_session_id.as_ref() != request_session_id.as_ref()
                    {
                        return;
                    }
                    this.composer_suggestions.loading = false;
                    let (entries, quick_phrases, delegation_entries, session_entries) =
                        match outcome {
                            Ok(discovery) => (
                                discovery.response.entries,
                                discovery.quick_phrases,
                                discovery.delegation_entries,
                                discovery.session_entries,
                            ),
                            Err(_) => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
                        };
                    if let Some(cache_key) = remote_cache_key_for_store.as_ref()
                        && !entries.is_empty()
                    {
                        if this.remote_composer_command_cache.len() >= 32 {
                            this.remote_composer_command_cache.clear();
                        }
                        this.remote_composer_command_cache.insert(
                            cache_key.clone(),
                            (std::time::Instant::now(), entries.clone()),
                        );
                    }
                    this.composer_suggestions.entries = entries;
                    this.composer_suggestions.phrases = quick_phrases;
                    let (delegation_entries, mut session_entries) =
                        split_mention_suggestions(delegation_entries, session_entries);
                    session_entries.retain(|entry| {
                        composer_suggestion_session_id(entry)
                            .is_none_or(|session_id| !this.is_bot_session(&session_id))
                    });
                    for entry in &session_entries {
                        this.remember_side_chat_parent_from_entry(entry);
                    }
                    this.composer_suggestions.delegations = delegation_entries;
                    this.composer_suggestions.sessions = session_entries;
                    // Keep the selected row where it was across a query update;
                    // the active tab decides which list supplies the count.
                    this.reseat_suggestion_selection(false);
                    if let Some(index) = this.composer_suggestions.selection.selected_index {
                        this.composer_suggestions.scroll.scroll_to_item(index);
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    /// `Up`/`Down` on the session composer: the suggestion popup owns the keys
    /// while it is open, history recall owns them while the composer is empty
    /// or already showing a recalled message, and everything else falls through
    /// to the textarea's own caret movement.
    pub(in crate::app) fn capture_composer_arrow_action(
        &mut self,
        action: ComposerSuggestionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = match action {
            ComposerSuggestionAction::Previous => true,
            ComposerSuggestionAction::Next => false,
            ComposerSuggestionAction::Apply | ComposerSuggestionAction::Dismiss => return,
        };
        // An in-progress IME composition owns every arrow key, and a suggestion
        // popup opened by the recalled text keeps its own selection keys.
        let composing = self.composer_input_entity().is_some_and(|input| {
            input.update(cx, |input, cx| {
                EntityInputHandler::marked_text_range(input, window, cx).is_some()
            })
        });
        if composing {
            return;
        }
        if self.composer_suggestions_active(ComposerTarget::Session) {
            self.capture_composer_suggestion_action(ComposerTarget::Session, action, window, cx);
            return;
        }
        if self.navigate_composer_history(previous, window, cx) {
            cx.stop_propagation();
        }
    }

    /// Active predicted follow-up input for the borrowed session, if the
    /// session is idle, a prediction exists for the latest user turn, and the
    /// reader has not dismissed it with Escape.
    pub(in crate::app) fn active_predicted_session_input(&self) -> Option<PredictedSessionInput> {
        if !self.ui_state.session.predict_session_input {
            return None;
        }
        if agent_turn_is_active(self.agent_turn_pending, self.live_agent_session_state()) {
            return None;
        }
        let prediction = predicted_session_input_from_items(&self.timeline.items)?;
        if self
            .dismissed_predicted_inputs
            .contains(&prediction.item_id)
        {
            return None;
        }
        Some(prediction)
    }

    /// `Tab` on the session composer: the suggestion popup owns `Tab` while it
    /// is open; otherwise, when the composer is empty and an AI-predicted
    /// follow-up is shown as the placeholder, `Tab` fills it into the draft.
    pub(in crate::app) fn capture_composer_tab_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_suggestions_active(ComposerTarget::Session) {
            self.capture_composer_suggestion_action(
                ComposerTarget::Session,
                ComposerSuggestionAction::Apply,
                window,
                cx,
            );
            return;
        }
        if self.view_session_id.is_none() || self.agent_action_pending {
            return;
        }
        let Some(input) = self.composer_input_entity() else {
            return;
        };
        let (composing, empty_draft) = input.update(cx, |input, cx| {
            let composing = EntityInputHandler::marked_text_range(input, window, cx).is_some();
            let empty_draft = input.value().is_empty();
            (composing, empty_draft)
        });
        if composing || !empty_draft {
            return;
        }
        let Some(prediction) = self.active_predicted_session_input() else {
            return;
        };
        self.apply_composer_history_text(InputContent::new(prediction.text), window, cx);
        cx.stop_propagation();
    }

    pub(in crate::app) fn dismiss_active_predicted_session_input(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(prediction) = self.active_predicted_session_input() else {
            return false;
        };
        self.dismissed_predicted_inputs.insert(prediction.item_id);
        cx.notify();
        true
    }

    /// Backspace on the session composer: delegate to inline attachment
    /// deletion without dismissing an active AI-predicted follow-up (predicted
    /// prompts are dismissed via Escape only).
    pub(in crate::app) fn capture_composer_backspace_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_inline_attachment_edit(InlineAttachmentEdit::Backspace, false, window, cx);
    }

    /// Escape on the session composer. The suggestion popup dismisses first;
    /// next Escape ends a history recall and puts the preserved draft back;
    /// finally, on an empty composer with an AI-predicted follow-up, Escape
    /// dismisses the predicted placeholder for that turn.
    pub(in crate::app) fn capture_composer_escape_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_suggestions_active(ComposerTarget::Session) {
            self.capture_composer_suggestion_action(
                ComposerTarget::Session,
                ComposerSuggestionAction::Dismiss,
                window,
                cx,
            );
            return;
        }
        if self.cancel_composer_history_recall(window, cx) {
            cx.stop_propagation();
            return;
        }
        let empty_uncomposed = self.composer_input_entity().is_some_and(|input| {
            let state = input.read(cx);
            state.value().is_empty() && !state.is_composing()
        });
        if empty_uncomposed && self.dismiss_active_predicted_session_input(cx) {
            cx.stop_propagation();
        }
    }

    /// Whether the suggestion popup currently owns the composer's arrow keys.
    pub(in crate::app) fn composer_suggestions_active(&self, target: ComposerTarget) -> bool {
        self.composer_suggestions
            .context
            .as_ref()
            .is_some_and(|context| context.target == target)
    }

    /// Whether the open popup offers more than one tab.
    ///
    /// `/` resolves commands and quick phrases, `@` files, collaborators and
    /// conversations; `$` skills keep their single-panel popup and their plain
    /// `Left`/`Right` caret movement.
    pub(in crate::app) fn composer_suggestion_tabs_available(
        &self,
        target: ComposerTarget,
    ) -> bool {
        self.composer_suggestions
            .context
            .as_ref()
            .is_some_and(|context| context.target == target && self.suggestion_tabs().len() > 1)
    }

    /// The tabs the open popup offers, in header order.
    pub(in crate::app) fn suggestion_tabs(&self) -> &'static [ComposerSuggestionTab] {
        ComposerSuggestionTab::tabs(
            self.composer_suggestions
                .context
                .as_ref()
                .and_then(|context| context.request.trigger),
        )
    }

    /// The tab the popup is showing, clamped into the open trigger's tabs so a
    /// leftover quick-phrase tab from an earlier `/` cannot leak into `@`.
    pub(in crate::app) fn active_suggestion_tab(&self) -> ComposerSuggestionTab {
        let tabs = self.suggestion_tabs();
        if tabs.contains(&self.composer_suggestions.tab) {
            self.composer_suggestions.tab
        } else {
            tabs.first()
                .copied()
                .unwrap_or(ComposerSuggestionTab::Commands)
        }
    }

    /// The rows the popup is showing right now.
    pub(in crate::app) fn visible_suggestions(&self) -> &[AgentCommandEntry] {
        self.active_suggestion_tab().rows(
            &self.composer_suggestions.entries,
            &self.composer_suggestions.phrases,
            &self.composer_suggestions.entries,
            &self.composer_suggestions.delegations,
            &self.composer_suggestions.sessions,
        )
    }

    /// Points the popup's selection at the active tab's rows.
    ///
    /// Switching tabs counts as a fresh list, so the selection restarts at the
    /// first row instead of keeping an index from the other tab.
    pub(in crate::app) fn reseat_suggestion_selection(&mut self, reset: bool) {
        if reset {
            self.composer_suggestions.selection.dismiss();
            self.composer_suggestions.delegation_action = ComposerDelegationAction::default();
        }
        let rows = self.visible_suggestions().len();
        self.composer_suggestions.selection.replace_items(rows);
        if reset {
            self.composer_suggestions.scroll.scroll_to_item(0);
        }
    }

    /// `Left`/`Right` on an open `/` or `@` popup moves between its tabs.
    ///
    /// Returns whether the key was consumed. At the edge in that direction the
    /// key is *not* consumed: the caret keeps its usual movement inside the
    /// `/query` being edited, which is also what keeps the popup open.
    pub(in crate::app) fn capture_composer_suggestion_tab(
        &mut self,
        target: ComposerTarget,
        forward: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.composer_suggestion_tabs_available(target) {
            return false;
        }
        let next = self
            .active_suggestion_tab()
            .moved(self.suggestion_tabs(), forward);
        if next == self.active_suggestion_tab() {
            return false;
        }
        self.composer_suggestions.tab = next;
        self.reseat_suggestion_selection(true);
        cx.notify();
        true
    }

    /// Whether the selected row is a collaborator that can be delegated to.
    pub(in crate::app) fn selected_suggestion_is_agent(&self) -> bool {
        let Some(index) = self.composer_suggestions.selection.selected_index else {
            return false;
        };
        self.visible_suggestions()
            .get(index)
            .is_some_and(|entry| delegation_target(entry).is_some())
    }

    /// `Left`/`Right` on a selected collaborator row moves between its
    /// `Reference` and `Delegate` halves.
    ///
    /// The key is consumed only while it changes the half. At the left edge a
    /// Left press falls through to the tab strip, and at the right edge a Right
    /// press is left to the caret; that keeps the tab keys reachable from the
    /// delegation panel without a second modifier.
    pub(in crate::app) fn capture_composer_delegation_action(
        &mut self,
        target: ComposerTarget,
        forward: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if target != ComposerTarget::Session
            || self.active_suggestion_tab() != ComposerSuggestionTab::Delegation
            || !self.selected_suggestion_is_agent()
        {
            return false;
        }
        let Some(next) = self.composer_suggestions.delegation_action.moved(forward) else {
            return false;
        };
        self.composer_suggestions.delegation_action = next;
        cx.notify();
        true
    }

    /// Whether the composer is showing a message recalled from history rather
    /// than live text. A cursor left over from another session does not count.
    pub(in crate::app) fn composer_history_recall_active(&self) -> bool {
        self.composer_history.index.is_some()
            && self.composer_history.session_id == self.selected_session_id
    }

    /// Forget any in-flight recall. Called wherever the composer text changes
    /// out from under the walk — a session switch, a send, or a user edit.
    pub(in crate::app) fn reset_composer_history(&mut self) {
        self.composer_history = ComposerHistoryState::default();
    }

    /// The selected session's earlier user messages, oldest first — the pool
    /// the composer's `Up`/`Down` walk draws from. Messages that carry no text
    /// (attachment only) have nothing to recall and are skipped; a message
    /// still waiting for its authoritative row is appended so the newest send
    /// is recallable at once.
    pub(in crate::app) fn composer_history_entries(
        &self,
        session_id: &VibexSessionId,
    ) -> Vec<InputContent> {
        if self.timeline.session_id.as_ref() != Some(session_id) {
            return Vec::new();
        }
        let mut entries = self
            .timeline
            .items
            .iter()
            .filter_map(|item| match &item.payload {
                TimelinePayload::UserMessage(message)
                    if !vibex_core::is_hidden_system_user_message(message) =>
                {
                    Some(composer_content_with_mentions(
                        &message.text,
                        &message.mentions,
                    ))
                }
                _ => None,
            })
            .filter(|content| !content.text().trim().is_empty())
            .collect::<Vec<_>>();
        // Every unsent row is recallable, oldest first: a refused message is the
        // one the reader most often wants back, and the authoritative list will
        // never carry it.
        if let Some(pending) = self.optimistic_user_messages.get(session_id.as_str()) {
            entries.extend(
                unconfirmed_optimistic_rows(pending, &self.timeline)
                    .into_iter()
                    .filter(|message| !message.text.trim().is_empty())
                    .map(|message| {
                        composer_content_with_mentions(&message.text, &message.mentions)
                    }),
            );
        }
        entries
    }

    /// Walk the selected session's user messages, one step per arrow press.
    /// Returns whether the key was consumed; an unconsumed key keeps its normal
    /// meaning inside the textarea.
    pub(in crate::app) fn navigate_composer_history(
        &mut self,
        previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let composer_input = self.ensure_composer_input(window, cx);
        let Some(session_id) = self.selected_session_id.clone() else {
            return false;
        };
        let active = self.composer_history_recall_active();
        let empty = composer_input.read(cx).value().trim().is_empty();
        // `Up` is the way in, and only from an empty composer. `Down` only ever
        // walks back toward that empty state.
        if !active && !(previous && empty) {
            return false;
        }
        let entries = self.composer_history_entries(&session_id);
        let current = active.then_some(self.composer_history.index).flatten();
        if let Some(index) = current
            && index >= entries.len()
        {
            // The recalled message left the timeline — the session was cleared
            // or reloaded. End the walk rather than pointing at nothing.
            self.reset_composer_history();
            return false;
        }
        let next = if previous {
            composer_history_previous(current, entries.len())
        } else {
            composer_history_next(current, entries.len())
        };
        let Some(index) = next else {
            if !active {
                return false;
            }
            // Past the newest message: the walk ends and the draft returns.
            let draft = self
                .composer_history
                .draft
                .take()
                .unwrap_or_else(|| InputContent::new(""));
            self.composer_history.index = None;
            self.composer_history.session_id = None;
            self.apply_composer_history_text(draft, window, cx);
            return true;
        };
        if Some(index) == current {
            // The oldest message is sticky; consume the key so the caret does
            // not wander inside a recalled message instead.
            return true;
        }
        let Some(text) = entries.get(index).cloned() else {
            return false;
        };
        if !active {
            self.composer_history.draft = Some(composer_input.read(cx).content());
            self.composer_history.session_id = Some(session_id);
        }
        self.composer_history.index = Some(index);
        self.apply_composer_history_text(text, window, cx);
        true
    }

    /// End a history recall without sending anything, restoring the draft the
    /// composer held before the walk started. Returns whether one was running.
    pub(in crate::app) fn cancel_composer_history_recall(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.composer_history_recall_active() {
            return false;
        }
        let draft = self
            .composer_history
            .draft
            .take()
            .unwrap_or_else(|| InputContent::new(""));
        self.composer_history.index = None;
        self.composer_history.session_id = None;
        self.apply_composer_history_text(draft, window, cx);
        true
    }

    /// Write recalled history — or the restored draft — into the composer,
    /// leaving the caret at the end so the next arrow press keeps walking.
    pub(in crate::app) fn apply_composer_history_text(
        &mut self,
        text: InputContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composer_input = self.ensure_composer_input(window, cx);
        composer_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            let end = input.value().len();
            input.set_selected_range(end..end, cx);
            input.focus(window, cx);
        });
        self.sync_inline_composer_attachments(false, cx);
        self.sync_composer_command_entry(ComposerTarget::Session, cx);
        // A recalled message is a different draft: the rephraser's preview
        // and Undo belonged to the one it replaced.
        self.reset_composer_rephrase();
        // The whole value was replaced, so an Escape dismissal from a previous
        // token no longer applies to whatever the recalled text now holds.
        self.suggestion_dismissed = None;
        self.refresh_suggestions(ComposerTarget::Session, window, cx);
        // `set_value` suppresses its own change event, so the store is told
        // about the recalled message — or the restored draft — here.
        self.remember_composer_draft(cx);
        cx.notify();
    }

    pub(in crate::app) fn capture_composer_suggestion_action(
        &mut self,
        target: ComposerTarget,
        action: ComposerSuggestionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .composer_suggestions
            .context
            .as_ref()
            .is_none_or(|context| context.target != target)
            || self.input_for_composer_target(target).is_none_or(|input| {
                input.update(cx, |input, cx| {
                    EntityInputHandler::marked_text_range(input, window, cx).is_some()
                })
            })
        {
            return;
        }
        match action {
            ComposerSuggestionAction::Previous => {
                let before = self.composer_suggestions.selection.selected_index;
                self.composer_suggestions.selection.select_previous();
                if before != self.composer_suggestions.selection.selected_index {
                    self.composer_suggestions.delegation_action =
                        ComposerDelegationAction::default();
                    if let Some(index) = self.composer_suggestions.selection.selected_index {
                        self.composer_suggestions.scroll.scroll_to_item(index);
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }
            ComposerSuggestionAction::Next => {
                let before = self.composer_suggestions.selection.selected_index;
                self.composer_suggestions.selection.select_next();
                if before != self.composer_suggestions.selection.selected_index {
                    self.composer_suggestions.delegation_action =
                        ComposerDelegationAction::default();
                    if let Some(index) = self.composer_suggestions.selection.selected_index {
                        self.composer_suggestions.scroll.scroll_to_item(index);
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }
            ComposerSuggestionAction::Apply => {
                if let Some(index) = self.composer_suggestions.selection.selected_index
                    && let Some(entry) = self.visible_suggestions().get(index).cloned()
                {
                    let choice = if target == ComposerTarget::Session
                        && self.active_suggestion_tab() == ComposerSuggestionTab::Delegation
                        && composer_suggestion_is_agent(&entry)
                    {
                        self.composer_suggestions.delegation_action
                    } else {
                        ComposerDelegationAction::Reference
                    };
                    self.apply_suggestion(target, entry, choice, window, cx);
                }
                cx.stop_propagation();
            }
            ComposerSuggestionAction::Dismiss => {
                // Remember which token Escape closed before the context is
                // dropped: `clear_suggestions` forgets the dismissal it is
                // about to record, so read the start first and set it after.
                let dismissed = self.composer_suggestions.context.as_ref().map(|context| {
                    ComposerSuggestionDismissal {
                        target: context.target,
                        start: context.character_range.start,
                    }
                });
                self.clear_suggestions();
                self.suggestion_dismissed = dismissed;
                cx.stop_propagation();
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn hover_composer_suggestion(
        &mut self,
        target: ComposerTarget,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if self
            .composer_suggestions
            .context
            .as_ref()
            .is_some_and(|context| context.target == target)
            && index < self.visible_suggestions().len()
            && self.composer_suggestions.selection.selected_index != Some(index)
        {
            self.composer_suggestions.selection.selected_index = Some(index);
            self.composer_suggestions.delegation_action = ComposerDelegationAction::default();
            cx.notify();
        }
    }

    pub(in crate::app) fn apply_suggestion(
        &mut self,
        target: ComposerTarget,
        entry: AgentCommandEntry,
        choice: ComposerDelegationAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.input_for_composer_target(target) else {
            return;
        };
        let value = input.read(cx).value().to_string();
        let selection = input.read(cx).selected_range();
        let Some(trigger) = composer_trigger_for_selection(&value, selection) else {
            return;
        };
        let range = character_offset_to_byte(&value, trigger.character_range.start)
            ..character_offset_to_byte(&value, trigger.character_range.end);
        if target == ComposerTarget::NewSession && composer_suggestion_is_delegate_now(&entry) {
            // A new-session page has no parent session to hang a child task
            // from. The row is filtered out of that composer, but an older or
            // stale popup must not be able to fire it either.
            return;
        }
        if choice.is_delegate() {
            if target != ComposerTarget::Session {
                return;
            }
            let Some((agent_id, selection_ref)) = delegation_target(&entry) else {
                return;
            };
            // The delegate half does not insert anything: the draft becomes the
            // task, minus the trigger the reader was typing. Removing the
            // trigger first is what keeps the task text exactly what they wrote.
            input.update(cx, |input, cx| {
                let value = input.value().to_string();
                let mut trimmed = String::with_capacity(value.len());
                trimmed.push_str(&value[..range.start]);
                trimmed.push_str(value[range.end..].trim_start());
                input.set_value(trimmed, window, cx);
                input.focus(window, cx);
            });
            self.clear_suggestions();
            self.start_immediate_delegation(agent_id, selection_ref, window, cx);
            return;
        }
        self.remember_side_chat_parent_from_entry(&entry);
        input.update(cx, |input, cx| {
            replace_composer_trigger(input, &entry, range, window, cx);
            input.focus(window, cx);
        });
        match target {
            ComposerTarget::Session => {
                self.composer_command_entry =
                    is_executable_command_source(&entry).then_some(entry.clone())
            }
            ComposerTarget::NewSession => {
                self.new_session_command_entry =
                    is_executable_command_source(&entry).then_some(entry.clone())
            }
        }
        self.record_quick_phrase_usage(&entry, cx);
        self.clear_suggestions();
        cx.notify();
    }

    /// Reports one quick-phrase insertion to the authority that owns the Prompt.
    ///
    /// The composer orders its quick phrases by use count, so the counter has to
    /// reach the authoritative store — the native runtime here, or the paired
    /// authority behind a remote client. The write is best effort: it must never
    /// delay or fail the insertion the user already sees.
    pub(in crate::app) fn record_quick_phrase_usage(
        &mut self,
        entry: &AgentCommandEntry,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt_id) = quick_phrase_prompt_id(entry) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        gpui_tokio::Tokio::spawn(cx, async move {
            let _ = backend
                .management()
                .record_prompt_usage(MutationRequest::new(PromptUsageRecordRequest { prompt_id }))
                .await;
        })
        .detach();
    }

    pub(in crate::app) fn remove_inline_composer_attachment(
        &mut self,
        attachment_id: &str,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = if new_session {
            self.new_session_input.clone()
        } else {
            self.ensure_composer_input(window, cx)
        };
        let marker = if new_session {
            self.new_session_attachments
                .iter()
                .find(|item| item.attachment.id == attachment_id)
                .map(|item| item.marker.clone())
        } else {
            self.composer_attachments
                .iter()
                .find(|item| item.attachment.id == attachment_id)
                .map(|item| item.marker.clone())
        };
        let Some(marker) = marker else {
            return;
        };
        let text = input.read(cx).value().to_string();
        if let Some(start) = text.find(&marker) {
            let range = inline_composer_attachment_padded_range(&text, start..start + marker.len());
            input.update(cx, |input, cx| {
                input.set_selected_range(range, cx);
                input.replace("", window, cx);
                input.focus(window, cx);
            });
        }
        // Keep the metadata in memory so InputState undo can restore the marker
        // and its image overlay after this explicit deletion.
        cx.notify();
    }

    pub(in crate::app) fn remove_queue_inline_composer_attachment(
        &mut self,
        attachment_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(marker) = self
            .composer_queue_edit_attachments
            .iter()
            .find(|item| item.attachment.id == attachment_id)
            .map(|item| item.marker.clone())
        else {
            return;
        };
        let text = self.composer_queue_edit_input.read(cx).value().to_string();
        if let Some(start) = text.find(&marker) {
            let range = inline_composer_attachment_padded_range(&text, start..start + marker.len());
            self.composer_queue_edit_input.update(cx, |input, cx| {
                input.set_selected_range(range, cx);
                input.replace("", window, cx);
                input.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub(in crate::app) fn remove_user_message_inline_attachment(
        &mut self,
        attachment_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(marker) = self
            .inline_user_message_edit
            .as_ref()
            .and_then(|edit| {
                edit.attachments
                    .iter()
                    .find(|item| item.attachment.id == attachment_id)
            })
            .map(|item| item.marker.clone())
        else {
            return;
        };
        let text = self.user_message_edit_input.read(cx).value().to_string();
        if let Some(start) = text.find(&marker) {
            let range = inline_composer_attachment_padded_range(&text, start..start + marker.len());
            self.user_message_edit_input.update(cx, |input, cx| {
                input.set_selected_range(range, cx);
                input.replace("", window, cx);
                input.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub(in crate::app) fn inline_attachment_key_action(
        &self,
        edit: InlineAttachmentEdit,
        input: &Entity<TextareaState>,
        attachments: &[InlineComposerAttachment],
        cx: &mut Context<Self>,
    ) -> InlineAttachmentKeyAction {
        if attachments.is_empty() {
            return InlineAttachmentKeyAction::None;
        }
        let text = input.read(cx).value().to_string();
        let selection = input.read(cx).selected_range();
        let ranges = attachments
            .iter()
            .filter_map(|item| {
                item.range_in(&text)
                    .map(|range| (item.attachment.id.clone(), range))
            })
            .collect::<Vec<_>>();
        if !selection.is_empty()
            && matches!(
                edit,
                InlineAttachmentEdit::Backspace | InlineAttachmentEdit::Delete
            )
        {
            let mut expanded = selection.clone();
            for (_, range) in &ranges {
                if expanded.start < range.end && expanded.end > range.start {
                    expanded.start = expanded.start.min(range.start);
                    expanded.end = expanded.end.max(range.end);
                }
            }
            if expanded != selection {
                input.update(cx, |input, cx| input.set_selected_range(expanded, cx));
            }
            return InlineAttachmentKeyAction::None;
        }

        let cursor = selection.end;
        for (attachment_id, range) in ranges {
            let inside = cursor > range.start && cursor < range.end;
            match edit {
                InlineAttachmentEdit::Backspace if inside || cursor == range.end => {
                    return InlineAttachmentKeyAction::Remove(attachment_id);
                }
                InlineAttachmentEdit::Delete if inside || cursor == range.start => {
                    return InlineAttachmentKeyAction::Remove(attachment_id);
                }
                InlineAttachmentEdit::Left if inside || cursor == range.end => {
                    input.update(cx, |input, cx| {
                        input.set_selected_range(range.start..range.start, cx)
                    });
                    return InlineAttachmentKeyAction::Handled;
                }
                InlineAttachmentEdit::Right if inside || cursor == range.start => {
                    input.update(cx, |input, cx| {
                        input.set_selected_range(range.end..range.end, cx)
                    });
                    return InlineAttachmentKeyAction::Handled;
                }
                _ if inside => {
                    input.update(cx, |input, cx| {
                        input.set_selected_range(range.end..range.end, cx)
                    });
                    return InlineAttachmentKeyAction::None;
                }
                _ => {}
            }
        }
        InlineAttachmentKeyAction::None
    }

    pub(in crate::app) fn handle_inline_attachment_key(
        &mut self,
        edit: InlineAttachmentEdit,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let input = if new_session {
            self.new_session_input.clone()
        } else {
            self.ensure_composer_input(window, cx)
        };
        let attachments = if new_session {
            self.new_session_attachments.clone()
        } else {
            self.composer_attachments.clone()
        };
        match self.inline_attachment_key_action(edit, &input, &attachments, cx) {
            InlineAttachmentKeyAction::Remove(attachment_id) => {
                self.remove_inline_composer_attachment(&attachment_id, new_session, window, cx);
                true
            }
            InlineAttachmentKeyAction::Handled => true,
            InlineAttachmentKeyAction::None => false,
        }
    }

    pub(in crate::app) fn capture_inline_attachment_edit(
        &mut self,
        edit: InlineAttachmentEdit,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.handle_inline_attachment_key(edit, new_session, window, cx) {
            cx.stop_propagation();
        }
    }

    pub(in crate::app) fn capture_queue_inline_attachment_edit(
        &mut self,
        edit: InlineAttachmentEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.composer_queue_edit_input.clone();
        let attachments = self.composer_queue_edit_attachments.clone();
        match self.inline_attachment_key_action(edit, &input, &attachments, cx) {
            InlineAttachmentKeyAction::Remove(attachment_id) => {
                self.remove_queue_inline_composer_attachment(&attachment_id, window, cx);
                cx.stop_propagation();
            }
            InlineAttachmentKeyAction::Handled => cx.stop_propagation(),
            InlineAttachmentKeyAction::None => {}
        }
    }

    pub(in crate::app) fn capture_user_message_inline_attachment_edit(
        &mut self,
        edit: InlineAttachmentEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(attachments) = self
            .inline_user_message_edit
            .as_ref()
            .map(|edit| edit.attachments.clone())
        else {
            return;
        };
        let input = self.user_message_edit_input.clone();
        match self.inline_attachment_key_action(edit, &input, &attachments, cx) {
            InlineAttachmentKeyAction::Remove(attachment_id) => {
                self.remove_user_message_inline_attachment(&attachment_id, window, cx);
                cx.stop_propagation();
            }
            InlineAttachmentKeyAction::Handled => cx.stop_propagation(),
            InlineAttachmentKeyAction::None => {}
        }
    }

    pub(in crate::app) fn capture_composer_paste(
        &mut self,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = if new_session {
            self.new_session_input.clone()
        } else {
            self.ensure_composer_input(window, cx)
        };
        let composition_active = input.update(cx, |input, cx| {
            EntityInputHandler::marked_text_range(input, window, cx).is_some()
        });
        if composition_active {
            return;
        }

        let captured = self.paste_composer_clipboard_to(new_session, window, cx);
        reveal_composer_cursor_after_layout(input, window);
        if captured {
            cx.stop_propagation();
        }
    }

    pub(in crate::app) fn capture_user_message_edit_paste(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.user_message_edit_input.update(cx, |input, cx| {
            EntityInputHandler::marked_text_range(input, window, cx).is_some()
        }) {
            return;
        }
        let Some(clipboard) = cx.read_from_clipboard() else {
            return;
        };
        let mut captured = false;
        for entry in clipboard.into_entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    captured |= self.add_user_message_edit_image(&image, window, cx);
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in paths.paths() {
                        captured |= self.add_user_message_edit_path(path, None, window, cx);
                    }
                }
                ClipboardEntry::String(string) => {
                    if let Some(metadata) = string.metadata_json::<VibexMessageClipboard>()
                        && self.add_user_message_edit_clipboard(metadata, window, cx)
                    {
                        captured = true;
                        continue;
                    }
                    let mut captured_image = false;
                    if let Some((format, bytes)) = decode_html_data_image(&string.text) {
                        captured_image |= self.add_user_message_edit_image(
                            &Image::from_bytes(format, bytes),
                            window,
                            cx,
                        );
                    }
                    if let Some(metadata) = string.metadata.as_deref()
                        && let Some((format, bytes)) = decode_html_data_image(metadata)
                    {
                        captured_image |= self.add_user_message_edit_image(
                            &Image::from_bytes(format, bytes),
                            window,
                            cx,
                        );
                    }
                    if captured_image {
                        captured = true;
                        continue;
                    }
                    if crate::pasted_text_preview::should_collapse_pasted_text(&string.text) {
                        captured |=
                            self.add_user_message_edit_pasted_text(&string.text, window, cx);
                    }
                }
            }
        }
        if captured {
            reveal_composer_cursor_after_layout(self.user_message_edit_input.clone(), window);
            cx.stop_propagation();
        }
    }

    /// Pastes into the queued-message editor exactly like the composer does.
    ///
    /// The queued message owns its own attachment list, so clipboard images,
    /// dragged paths and Vibex message payloads are folded into markers on the
    /// queue edit buffer instead of leaking into the composer's attachments.
    pub(in crate::app) fn capture_composer_queue_edit_paste(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_queue_editing_id.is_none() {
            return;
        }
        if self.composer_queue_edit_input.update(cx, |input, cx| {
            EntityInputHandler::marked_text_range(input, window, cx).is_some()
        }) {
            return;
        }
        let Some(clipboard) = cx.read_from_clipboard() else {
            return;
        };
        let mut captured = false;
        for entry in clipboard.into_entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    captured |= self.add_composer_queue_edit_image(&image, window, cx);
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in paths.paths() {
                        captured |= self.add_composer_queue_edit_path(path, None, window, cx);
                    }
                }
                ClipboardEntry::String(string) => {
                    if let Some(metadata) = string.metadata_json::<VibexMessageClipboard>()
                        && self.add_composer_queue_edit_clipboard(metadata, window, cx)
                    {
                        captured = true;
                        continue;
                    }
                    let mut captured_image = false;
                    if let Some((format, bytes)) = decode_html_data_image(&string.text) {
                        captured_image |= self.add_composer_queue_edit_image(
                            &Image::from_bytes(format, bytes),
                            window,
                            cx,
                        );
                    }
                    if let Some(metadata) = string.metadata.as_deref()
                        && let Some((format, bytes)) = decode_html_data_image(metadata)
                    {
                        captured_image |= self.add_composer_queue_edit_image(
                            &Image::from_bytes(format, bytes),
                            window,
                            cx,
                        );
                    }
                    if captured_image {
                        captured = true;
                        continue;
                    }
                    if crate::pasted_text_preview::should_collapse_pasted_text(&string.text) {
                        captured |=
                            self.add_composer_queue_edit_pasted_text(&string.text, window, cx);
                    }
                }
            }
        }
        if captured {
            reveal_composer_cursor_after_layout(self.composer_queue_edit_input.clone(), window);
            cx.stop_propagation();
        }
    }

    pub(in crate::app) fn capture_composer_copy(
        &mut self,
        new_session: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = if new_session {
            self.new_session_input.clone()
        } else {
            self.ensure_composer_input(window, cx)
        };
        let (text, selection, tokens) = {
            let input = input.read(cx);
            (
                input.value().to_string(),
                input.selected_range(),
                input.tokens().to_vec(),
            )
        };
        let attachments = if new_session {
            &self.new_session_attachments
        } else {
            &self.composer_attachments
        };
        let selected_tokens: Vec<_> = tokens
            .into_iter()
            .filter(|span| {
                let range = span.range();
                range.start >= selection.start && range.end <= selection.end
            })
            .collect();
        let mentions = composer_mentions(&selected_tokens);
        let Some(mut clipboard) =
            inline_composer_clipboard_item(&text, attachments, selection.clone())
        else {
            return;
        };
        if !mentions.is_empty() {
            let selected_text = text.get(selection).unwrap_or_default();
            let (message_text, selected_attachments) =
                composer_submission_payload(selected_text, attachments);
            clipboard = user_message_clipboard_item_with_mentions(
                &message_text,
                &selected_attachments,
                &mentions,
            );
        }
        cx.write_to_clipboard(clipboard);
        cx.stop_propagation();
    }

    pub(in crate::app) fn handle_composer_enter(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.composer_expanded {
            self.submit_composer(window, cx);
            return;
        }

        let composer_input = self.ensure_composer_input(window, cx);
        composer_input.update(cx, |input, cx| input.replace("\n", window, cx));
        self.sync_inline_composer_attachments(false, cx);
        self.sync_composer_command_entry(ComposerTarget::Session, cx);
        self.refresh_suggestions(ComposerTarget::Session, window, cx);
    }

    pub(in crate::app) fn submit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_project_composer_recording() {
            self.stop_speech_dictation(true, cx);
            return;
        }
        let session_running = self
            .view_session_id
            .as_ref()
            .is_some_and(|session_id| self.agent_session_is_active(session_id));
        if self.agent_action_pending && !session_running {
            return;
        }
        // A queued message lifted into the composer is sent from here: the
        // submission rewrites the queued entry in place, so it keeps its
        // position in the queue instead of becoming a second message.
        if let Some(edit) = self.composer_queue_edit_in_composer
            && self.submit_edited_composer_queue_message(edit, window, cx)
        {
            return;
        }
        let Some(message) = self.take_composer_message(window, cx) else {
            return;
        };
        let session_id = message.session_id.clone();
        let queue_has_messages = self
            .composer_queue
            .iter()
            .any(|queued| queued.session_id == session_id);
        let queue_paused = queue_has_messages
            && self
                .composer_queue_paused_session_ids
                .contains(session_id.as_str());
        if message.scheduled_at_ms.is_some()
            || session_running
            || queue_paused
            || queue_has_messages
        {
            let queued_snapshot = message.clone();
            self.composer_queue.push(message);
            self.enqueue_remote_composer_queue_message(&queued_snapshot, cx);
            self.start_message_schedule_timer(window, cx);
            self.publish_sidebar_invalidation();
            self.composer_queue_changed();
            cx.notify();
            if !session_running && !queue_paused {
                // The user sent from the composer while the session is idle, so
                // this is an explicit instruction to advance the queue even when
                // its latest turn stopped abnormally. Auto/Manual send mode still
                // decides whether that is allowed.
                self.maybe_dispatch_next_composer_queue_message(
                    Some(&session_id),
                    ComposerQueueDispatchBehavior::ExplicitSend,
                    window,
                    cx,
                );
            }
            return;
        }
        // The user sent directly from the composer while the session is idle
        // and has no queued messages, so this is an explicit send that goes
        // out immediately even when the previous turn was interrupted or
        // stopped abnormally.
        self.dispatch_composer_message(
            message,
            ComposerQueueDispatchBehavior::ExplicitSend,
            window,
            cx,
        );
        // A dispatch that had to wait re-queues the message it was handed, so
        // the queue is persisted after the decision, not only before it.
        self.composer_queue_changed();
    }

    pub(in crate::app) fn take_composer_message(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ComposerQueueMessage> {
        let composer_input = self.ensure_composer_input(window, cx);
        if composer_input.update(cx, |input, cx| {
            EntityInputHandler::marked_text_range(input, window, cx).is_some()
        }) {
            return None;
        }
        if self.local_authority().is_none() {
            // Remote-client mode: command discovery is an authority-local
            // capability, so manual slash expansion stays disabled and typed
            // text is submitted verbatim. A parked embedded runtime is still
            // `Some`, so the question has to be asked of the authority on
            // screen rather than of the field.
            return self.take_composer_message_remote(window, cx);
        }
        let session_id = self.view_session_id.clone()?;
        let Some(selection) = self.view_runtime_selection() else {
            self.agent_error = Some("Runtime selection is not ready".into());
            return None;
        };
        let raw_text = composer_input.read(cx).value().to_string();
        let (text, attachments) =
            composer_submission_payload(&raw_text, &self.composer_attachments);
        if text.trim().is_empty() && attachments.is_empty() {
            return None;
        }
        let scheduled_at_ms = match self
            .composer_message_schedule()
            .map(|schedule| schedule.deadline(unix_timestamp_ms()))
            .transpose()
        {
            Ok(at_ms) => at_ms,
            Err(error) => {
                self.agent_error = Some(error.into());
                cx.notify();
                return None;
            }
        };
        self.sync_composer_command_entry(ComposerTarget::Session, cx);
        // Only a command picked from the Composer menu executes on send; a
        // leading `/` typed into the draft is prose and reaches the Agent as
        // the message the reader wrote. See `resolve_composer_command_invocation`.
        let command_invocation =
            resolve_composer_command_invocation(&text, self.composer_command_entry.as_ref());
        self.composer_queue_serial = self.composer_queue_serial.saturating_add(1).max(1);
        let mentions = composer_input.read(cx).tokens().to_vec();
        let message = ComposerQueueMessage {
            id: self.composer_queue_serial,
            session_id,
            desired_runtime: selection,
            text,
            attachments,
            command_invocation,
            scheduled_at_ms,
            mentions: composer_mentions(&mentions),
            dispatch_key: mint_composer_queue_dispatch_key(),
        };
        // Clear the captured draft before queueing or dispatch so completion can
        // never erase text the user typed for a later message.
        composer_input.update(cx, |input, cx| input.set_value("", window, cx));
        self.composer_attachments.clear();
        self.composer_command_entry = None;
        self.clear_suggestions();
        // `set_value` raises no change event, so the rephraser hears that its
        // draft is gone here: no Undo pill or old preview outlives the send.
        self.reset_composer_rephrase();
        // The message consumed the draft; the store must not hand it back when
        // the session is shown again.
        self.composer_drafts.consume(message.session_id.as_str());
        self.sync_composer_draft_to_runtime(message.session_id.as_str(), cx);
        // The sent message becomes the newest history entry; a walk that was
        // still pointing at the previous timeline is stale from here on.
        self.reset_composer_history();
        Some(message)
    }

    /// Sends the queued message that is currently lifted into the composer.
    ///
    /// A deadline the reader picked in the Composer replaces the entry's own;
    /// without one the entry keeps the schedule it already carried, so editing
    /// a scheduled message never turns it into an immediate send.
    ///
    /// Returns `true` when the submission was handled: either the queued
    /// entry was rewritten in place, or an emptied payload released the edit
    /// back to the queue untouched. `false` means the marker has outlived its
    /// message and the normal composer submission should take over, so typed
    /// work is never dropped.
    pub(in crate::app) fn submit_edited_composer_queue_message(
        &mut self,
        edit: ComposerQueueEditInComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let composer_input = self.ensure_composer_input(window, cx);
        if composer_input.update(cx, |input, cx| {
            EntityInputHandler::marked_text_range(input, window, cx).is_some()
        }) {
            return true;
        }
        let raw_text = composer_input.read(cx).value().to_string();
        let (text, attachments) =
            composer_submission_payload(&raw_text, &self.composer_attachments);
        if text.trim().is_empty() && attachments.is_empty() {
            // An emptied payload cancels the edit: the queued message keeps
            // its original content and schedule instead of being destroyed.
            self.composer_queue_edit_in_composer = None;
            self.sync_remote_composer_queue_edit_holds(cx);
            cx.notify();
            return true;
        }
        // A deadline the reader picked while the message sat in the composer
        // wins; otherwise the queued entry keeps the schedule it already
        // carried, so an edit never silently turns a scheduled send into an
        // immediate one.
        let rescheduled_at_ms = match self
            .composer_message_schedule()
            .map(|schedule| schedule.deadline(unix_timestamp_ms()))
            .transpose()
        {
            Ok(at_ms) => at_ms,
            Err(error) => {
                self.agent_error = Some(error.into());
                cx.notify();
                return true;
            }
        };
        let Some(message) = self
            .composer_queue
            .iter_mut()
            .find(|message| message.id == edit.message_id)
        else {
            // The queued entry is already gone (deleted or cleared while the
            // edit sat in the composer); fall through to a normal send.
            self.composer_queue_edit_in_composer = None;
            self.sync_remote_composer_queue_edit_holds(cx);
            cx.notify();
            return false;
        };
        let session_id = message.session_id.clone();
        let mentions = composer_mentions(composer_input.read(cx).tokens());
        message.text = text.clone();
        message.attachments = attachments.clone();
        message.mentions = mentions.clone();
        message.command_invocation = None;
        if let Some(at_ms) = rescheduled_at_ms {
            message.scheduled_at_ms = Some(at_ms);
        }
        composer_input.update(cx, |input, cx| input.set_value("", window, cx));
        self.composer_attachments.clear();
        self.composer_command_entry = None;
        self.clear_suggestions();
        self.reset_composer_rephrase();
        self.composer_queue_edit_in_composer = None;
        self.composer_drafts.consume(session_id.as_str());
        self.sync_composer_draft_to_runtime(session_id.as_str(), cx);
        self.reset_composer_history();
        self.mark_composer_queue_for_recheck(&session_id);
        self.composer_queue_changed();
        self.enqueue_remote_queue_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetQueuedSend {
                session_id: session_id.as_str().to_string(),
                message_id: edit.message_id,
                text,
                attachments,
                mentions,
            },
            cx,
        );
        if let Some(at_ms) = rescheduled_at_ms {
            self.enqueue_remote_queue_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetScheduledSend {
                    session_id: session_id.as_str().to_string(),
                    message_id: edit.message_id,
                    scheduled_at_ms: Some(at_ms),
                },
                cx,
            );
        }
        // Release the edit hold strictly after `SetQueuedSend` / `SetScheduledSend`
        // so the remote authority persists the edited content before evaluating.
        self.sync_remote_composer_queue_edit_holds(cx);
        // A preserved or newly picked deadline still needs its timer armed.
        self.start_message_schedule_timer(window, cx);
        cx.notify();
        true
    }

    /// Remote twin of [`Self::take_composer_message`]: identical payload
    /// assembly without the authority-local command discovery. Manual slash
    /// expansion stays off; catalog commands ride the remote send path.
    pub(in crate::app) fn take_composer_message_remote(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ComposerQueueMessage> {
        let composer_input = self.ensure_composer_input(window, cx);
        let session_id = self.view_session_id.clone()?;
        let Some(selection) = self.view_runtime_selection() else {
            self.agent_error = Some("Runtime selection is not ready".into());
            return None;
        };
        let raw_text = composer_input.read(cx).value().to_string();
        let (text, attachments) =
            composer_submission_payload(&raw_text, &self.composer_attachments);
        if text.trim().is_empty() && attachments.is_empty() {
            return None;
        }
        let scheduled_at_ms = match self
            .composer_message_schedule()
            .map(|schedule| schedule.deadline(unix_timestamp_ms()))
            .transpose()
        {
            Ok(at_ms) => at_ms,
            Err(error) => {
                self.agent_error = Some(error.into());
                cx.notify();
                return None;
            }
        };
        self.composer_queue_serial = self.composer_queue_serial.saturating_add(1).max(1);
        let mentions = composer_input.read(cx).tokens().to_vec();
        let mentions = composer_mentions(&mentions);
        let message = ComposerQueueMessage {
            id: self.composer_queue_serial,
            session_id,
            desired_runtime: selection,
            text,
            attachments,
            command_invocation: None,
            scheduled_at_ms,
            // A remote client's mentions travel the same way; the authority is
            // what resolves them.
            mentions,
            dispatch_key: mint_composer_queue_dispatch_key(),
        };
        composer_input.update(cx, |input, cx| input.set_value("", window, cx));
        self.composer_attachments.clear();
        self.composer_command_entry = None;
        self.clear_suggestions();
        self.reset_composer_rephrase();
        // The message consumed the draft; the store must not hand it back when
        // the session is shown again.
        self.composer_drafts.consume(message.session_id.as_str());
        self.sync_composer_draft_to_runtime(message.session_id.as_str(), cx);
        // The sent message becomes the newest history entry; a walk that was
        // still pointing at the previous timeline is stale from here on.
        self.reset_composer_history();
        Some(message)
    }

    /// Starts a delegation straight from the composer.
    ///
    /// This is the user's direct entry: it does not ask the main Agent to
    /// delegate, and it does not depend on the main Agent following a prompt.
    /// It calls the same domain service the Agent tools call, so the task it
    /// creates is the same kind of record, with the same scope, idempotency and
    /// budget rules. The current session is the parent, because that is who the
    /// user is asking from.
    pub(in crate::app) fn start_immediate_delegation(
        &mut self,
        agent_id: String,
        selection_ref: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(session_id) = self.view_session_id.clone() else {
            return;
        };
        let Some(selection_ref) = vibex_core::VibexUseRef::parse(&selection_ref) else {
            return;
        };
        let composer_input = self.ensure_composer_input(window, cx);
        let content = composer_input.read(cx).content();
        let inline_attachments = self.composer_attachments.clone();
        let (prompt, attachments) =
            composer_submission_payload(content.text(), &inline_attachments);
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() {
            self.agent_error = Some(
                locale::text(
                    "Write the task before delegating it",
                    "请先写下要委派的任务",
                    "請先寫下要委派的任務",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let mentions = composer_mentions(composer_input.read(cx).tokens());
        let mut request = vibex_core::HumanDelegationRequest::new(session_id.clone(), prompt);
        request.title = Some(
            request
                .task
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(vibex_core::VIBEX_USE_TITLE_CHARS)
                .collect(),
        );
        // The chip is the source of truth for a tuned delegation: it carries the
        // option reference *and* the depth, mode and feature values the reader
        // set on it. Reading both from the same place is what keeps the
        // reference and its overrides from disagreeing; a side table keyed by
        // Agent could only hold one configuration no matter how many times the
        // draft named that Agent.
        let chip_selection = self.runtime_catalog.as_deref().and_then(|catalog| {
            composer_mentions(composer_input.read(cx).tokens())
                .into_iter()
                .find(|mention| {
                    mention.kind == vibex_core::VibexUseMentionKind::Agent
                        && mention.agent_id.as_ref().map(AgentId::as_str) == Some(agent_id.as_str())
                })
                .and_then(|mention| delegation_chip_selection(catalog, &mention))
        });
        if let Some(selection) = chip_selection {
            request.runtime_option_ref = Some(vibex_core::VibexUseRef::runtime_option(
                &vibex_desktop_runtime::selection_fingerprint(&selection),
            ));
            request.reasoning_effort = selection.reasoning_effort.clone();
            request.mode_id = selection.mode_id.clone();
            request.config_values = selection.config_values.clone();
        } else {
            request.runtime_option_ref = Some(selection_ref);
        }
        request.attachments = attachments;
        request.context_refs = mentions
            .iter()
            .filter_map(|mention| {
                (mention.kind == vibex_core::VibexUseMentionKind::Session)
                    .then(|| mention.reference.session_id())
                    .flatten()
                    .map(|session_id| vibex_core::TeamContextReference {
                        session_id,
                        from_sequence: None,
                        through_sequence: None,
                    })
            })
            .collect();
        request.mentions = mentions;
        let payload = serde_json::to_string(&request).unwrap_or_default();
        let fingerprint = vibex_desktop_runtime::fingerprint_of(&[&agent_id, &payload]);
        if self
            .composer_delegations
            .get(session_id.as_str())
            .is_some_and(|submission| submission.pending)
        {
            return;
        }
        let submission = self
            .composer_delegations
            .entry(session_id.as_str().to_string())
            .or_insert_with(|| ComposerDelegationSubmission {
                fingerprint: fingerprint.clone(),
                idempotency_key: format!("composer-delegate:{}", RequestId::new().as_str()),
                pending: false,
            });
        if submission.fingerprint != fingerprint {
            submission.fingerprint = fingerprint;
            submission.idempotency_key = format!("composer-delegate:{}", RequestId::new().as_str());
        }
        submission.pending = true;
        let idempotency_key = submission.idempotency_key.clone();
        let authority = self.ui_state.sidebar.active_authority().to_string();
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .delegate_session(
                    MutationRequest::new(request).with_idempotency_key(idempotency_key),
                )
                .await
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                if this.ui_state.sidebar.active_authority() != authority {
                    return;
                }
                if let Some(submission) = this.composer_delegations.get_mut(session_id.as_str()) {
                    submission.pending = false;
                }
                let active = agent_turn_completion_is_active(
                    this.session_generation,
                    generation,
                    this.selected_session_id.as_ref(),
                    &session_id,
                );
                match outcome {
                    Ok(Ok(_)) => {
                        this.composer_delegations.remove(session_id.as_str());
                        if active {
                            let input = this.ensure_composer_input(window, cx);
                            if input.read(cx).content() == content
                                && this.composer_attachments == inline_attachments
                            {
                                input.update(cx, |input, cx| input.set_value("", window, cx));
                                this.composer_attachments.clear();
                                this.composer_command_entry = None;
                                this.composer_drafts.consume(session_id.as_str());
                                this.sync_composer_draft_to_runtime(session_id.as_str(), cx);
                                this.clear_suggestions();
                                this.reset_composer_rephrase();
                            }
                            this.agent_error = None;
                        }
                        this.refresh_delegated_sessions(cx);
                        this.reconcile_sidebar_state();
                        this.publish_sidebar_invalidation();
                    }
                    Ok(Err(error)) if active => {
                        this.agent_error = Some(format!("{}: {}", error.code, error.message))
                    }
                    Err(error) if active => {
                        this.agent_error = Some(format!("Delegation failed: {error}"))
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Sends a typed human message to the selected authority while events
    /// continue to update the optimistic conversation.
    pub(in crate::app) fn dispatch_composer_message_remote(
        &mut self,
        message: ComposerQueueMessage,
        backend: BackendFacade,
        delivery: UserMessageDelivery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session_id = message.session_id.clone();
        let ComposerQueueMessage {
            id: message_id,
            desired_runtime: selection,
            text,
            attachments,
            mentions,
            dispatch_key,
            ..
        } = message;
        self.notification_suppressed_session_ids
            .remove(session_id.as_str());
        let prompt_context = None;
        let reasoning_effort = selection.reasoning_effort.clone();
        let generation = self.session_generation;
        let submitted_session_id = session_id.clone();
        let idempotency_key = dispatch_key;
        let after_sequence = self.session_view_end_sequence(&session_id).unwrap_or(0);
        self.install_optimistic_user_message(OptimisticUserMessage {
            mentions: mentions.clone(),
            session_id: session_id.clone(),
            message_idempotency_key: Some(idempotency_key.clone()),
            item_id: TimelineItemId::new(),
            after_sequence,
            submitted_at_ms: unix_timestamp_ms(),
            text: text.clone(),
            attachments: attachments.clone(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        self.set_session_turn_pending(&session_id, true);
        self.auto_continue_failure_states
            .remove(session_id.as_str());
        let turn_generation = self.begin_session_turn_generation(&session_id);
        if delivery == UserMessageDelivery::Resend {
            self.mark_pending_turn_awaits_running_admission(&session_id);
        }
        if self.auto_continue_enabled(&session_id) {
            self.resume_auto_continue(&session_id, cx);
        }
        if self.view_session_id.as_ref() == Some(&session_id) {
            self.agent_error = None;
        }
        cx.notify();
        let submit_key = idempotency_key.clone();
        let submission_lookup_key = idempotency_key.clone();
        let authority = self.ui_state.sidebar.active_authority().to_string();
        let authority_generation = self.authority_generation;
        let remote_disconnect_guard = self
            .remote_client
            .as_ref()
            .map(|client| client.backend.acquire_disconnect_guard());
        let updated_at_ms_before_send = self.session_updated_at_ms(session_id.as_str());
        let side_chat_parent_session_id = self.side_chat_parent_session_id(&session_id);
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let _remote_disconnect_guard = remote_disconnect_guard;
            let outcome = backend
                .agent()
                .send_message_with_mentions(MutationRequest::new(
                    vibex_core::HumanAgentMessageRequest {
                        mentions,
                        side_chat_parent_session_id,
                        plugin_authoring_id: None,
                        message: SendAgentMessageRequest {
                            session_id: session_id.clone(),
                            message_idempotency_key: idempotency_key,
                            desired_runtime: selection,
                            text,
                            attachments,
                            reasoning_effort,
                            correlation_id: None,
                            delivery,
                            prompt_context,
                            // A person typed this in the composer.
                            provenance: vibex_core::MessageProvenance::HumanInput,
                            mentions: Vec::new(),
                        },
                    },
                ))
                .await
                .map(|_| ());
            let submission = if outcome
                .as_ref()
                .is_err_and(|error| is_remote_rpc_timeout_code(&error.code))
            {
                backend
                    .agent()
                    .agent_message_submission(GetMessageSubmissionRequest {
                        session_id: session_id.clone(),
                        message_idempotency_key: submission_lookup_key,
                    })
                    .await
                    .ok()
            } else {
                None
            };
            let session = backend.agent().open_session(session_id.clone()).await.ok();
            (outcome, session, submission)
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                let timeout_harmless = matches!(
                    &outcome,
                    Ok((Err(error), session, submission))
                        if remote_turn_timeout_is_harmless(
                            &error.code,
                            session.as_ref(),
                            submission.as_ref(),
                        )
                );
                let submission_completed = matches!(
                    &outcome,
                    Ok((Err(_), _, Some(submission)))
                        if timeout_harmless
                            && submission.status == MessageSubmissionStatus::Completed
                );
                let completed = matches!(&outcome, Ok((Ok(_), _, _))) || submission_completed;
                if this.authority_generation != authority_generation {
                    if this.ui_state.sidebar.active_authority() != authority {
                        if completed || !timeout_harmless {
                            this.settle_parked_optimistic_submission(
                                &authority,
                                &submitted_session_id,
                                &submit_key,
                            );
                        }
                        return;
                    }
                    let no_newer_turn_dispatched =
                        this.session_turn_generation(&submitted_session_id) == 0;
                    if completed {
                        this.composer_submission_locators
                            .retain(|locator| locator.message_idempotency_key != submit_key);
                        this.composer_submission_states
                            .retain(|state| state.message_idempotency_key != submit_key);
                        if this
                            .session_view_has_paginated_past(&submitted_session_id, after_sequence)
                        {
                            this.discard_optimistic_user_message(
                                &submitted_session_id,
                                &submit_key,
                            );
                        } else {
                            this.mark_optimistic_user_message_settled(
                                &submitted_session_id,
                                &submit_key,
                            );
                        }
                        if no_newer_turn_dispatched {
                            if let Ok((_, Some(session), _)) = &outcome {
                                this.upsert_session_snapshot(session.clone());
                                this.reconcile_sidebar_state();
                                this.publish_sidebar_invalidation();
                            }
                            this.set_session_turn_pending(&submitted_session_id, false);
                            this.sync_auto_continue_for_session(&submitted_session_id, cx);
                            if this.selected_session_id.as_ref() == Some(&submitted_session_id) {
                                this.refresh_selected_agent_timeline(cx);
                            }
                        }
                    } else if timeout_harmless {
                        if no_newer_turn_dispatched
                            && this.selected_session_id.as_ref() == Some(&submitted_session_id)
                        {
                            this.refresh_selected_agent_timeline(cx);
                        }
                    } else {
                        this.discard_optimistic_user_message(&submitted_session_id, &submit_key);
                        if no_newer_turn_dispatched {
                            this.set_session_turn_pending(&submitted_session_id, false);
                            if this.selected_session_id.as_ref() == Some(&submitted_session_id) {
                                match &outcome {
                                    Ok((Err(error), session, _)) => {
                                        this.report_send_failure(
                                            &submitted_session_id,
                                            updated_at_ms_before_send,
                                            session.as_ref(),
                                            format!("{}: {}", error.code, error.message),
                                        );
                                    }
                                    Err(error) => {
                                        this.agent_error =
                                            Some(format!("Agent action failed: {error}"));
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    cx.notify();
                    return;
                }
                let turn_is_current =
                    this.session_turn_generation(&submitted_session_id) == turn_generation;
                if completed {
                    this.composer_submission_locators
                        .retain(|locator| locator.message_idempotency_key != submit_key);
                    this.composer_submission_states
                        .retain(|state| state.message_idempotency_key != submit_key);
                    // Only discard the optimistic row when the loaded timeline
                    // window has already paginated past the send sequence; a
                    // session switch (A -> B -> A) must keep the optimistic row
                    // until the authoritative `UserMessage` reconciles it.
                    if this.session_view_has_paginated_past(&submitted_session_id, after_sequence) {
                        this.discard_optimistic_user_message(&submitted_session_id, &submit_key);
                    } else {
                        this.mark_optimistic_user_message_settled(
                            &submitted_session_id,
                            &submit_key,
                        );
                    }
                }
                // A remote submission that never landed cannot produce the
                // completion the pre-send queue is waiting on, so it releases the
                // fence instead of stranding every message behind it. When the
                // RPC merely timed out while the remote turn kept running, keep
                // the fence intact so the next queued message waits for the live
                // session state to settle.
                if !completed && !timeout_harmless {
                    this.release_composer_queue_fence(message_id);
                }
                if !turn_is_current {
                    let _ = window;
                    cx.notify();
                    return;
                }
                if let Ok((_, Some(session), _)) = &outcome {
                    this.upsert_session_snapshot(session.clone());
                    this.reconcile_sidebar_state();
                    this.publish_sidebar_invalidation();
                }
                this.set_session_turn_pending(&submitted_session_id, false);
                this.sync_auto_continue_for_session(&submitted_session_id, cx);
                let active = agent_turn_completion_is_active(
                    this.session_generation,
                    generation,
                    this.selected_session_id.as_ref(),
                    &submitted_session_id,
                );
                let viewing_submitted_session =
                    this.selected_session_id.as_ref() == Some(&submitted_session_id);
                if completed || timeout_harmless {
                    if viewing_submitted_session {
                        this.refresh_selected_agent_timeline(cx);
                    }
                } else if active {
                    match &outcome {
                        Ok((Err(error), session, _)) => {
                            this.report_send_failure(
                                &submitted_session_id,
                                updated_at_ms_before_send,
                                session.as_ref(),
                                format!("{}: {}", error.code, error.message),
                            );
                        }
                        Err(error) => {
                            this.agent_error = Some(format!("Agent action failed: {error}"));
                        }
                        _ => {}
                    }
                }
                if completed {
                    this.composer_queue_interrupted_session_ids
                        .remove(submitted_session_id.as_str());
                    this.maybe_dispatch_next_composer_queue_message(
                        Some(&submitted_session_id),
                        ComposerQueueDispatchBehavior::Automatic,
                        window,
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::app) fn agent_session_is_active(&self, session_id: &VibexSessionId) -> bool {
        self.session_turn_pending(session_id)
            || self
                .registered_session(session_id.as_str())
                .is_some_and(|session| {
                    matches!(
                        session.state,
                        AgentSessionState::Running | AgentSessionState::NeedsInput
                    )
                })
    }

    /// Hands one Composer message to its submission path.
    ///
    /// This is the direct-send entry point, where the message may still become
    /// a queued one: the reader typed it into the composer, and a session that
    /// turns out to be busy hands it back to the queue it belongs in. The
    /// pre-send queue's own dispatch has already admitted the head it removed
    /// and enters through [`Self::dispatch_admitted_composer_message`] instead,
    /// so a hand-over the queue reported can never be quietly undone here.
    pub(in crate::app) fn dispatch_composer_message(
        &mut self,
        message: ComposerQueueMessage,
        behavior: ComposerQueueDispatchBehavior,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session_id = message.session_id.clone();
        let session = self.registered_session(session_id.as_str());
        let session_state = session.map(|session| session.state);
        let cached_turn_verdict = session
            .and_then(|session| {
                self.cached_auto_continue_turn_status(&session_id, session.updated_at_ms)
            })
            .and_then(AutoContinueTurnStatus::composer_queue_verdict);
        let waits_for_continuation =
            composer_queue_waits_for_continuation(behavior, session_state, cached_turn_verdict);
        if message
            .scheduled_at_ms
            .is_some_and(|at_ms| at_ms > unix_timestamp_ms())
            || composer_queue_session_blocks_dispatch(
                behavior,
                self.session_turn_pending(&session_id),
                session_state,
            )
            || waits_for_continuation
        {
            let insert_at = self
                .composer_queue
                .iter()
                .position(|queued| queued.session_id == session_id)
                .unwrap_or(self.composer_queue.len());
            let queued_snapshot = message.clone();
            self.composer_queue.insert(insert_at, message);
            self.enqueue_remote_composer_queue_message(&queued_snapshot, cx);
            self.start_message_schedule_timer(window, cx);
            if waits_for_continuation && cached_turn_verdict.is_none() {
                // An unobserved revision is not proof of a normal completion:
                // probe it so a later frame can release the queue once the
                // latest turn is known. Waiting never pauses the queue — only
                // an explicit user interrupt does.
                self.probe_composer_queue_turn_status(&session_id, cx);
            }
            cx.notify();
            return;
        }
        self.dispatch_admitted_composer_message(message, behavior, window, cx);
    }

    /// Submits one Composer message whose admission is already decided.
    ///
    /// The caller owns the wait: a message reaches this path only after the
    /// admission rules of the caller's own entry point have accepted it, so it
    /// is submitted rather than judged a second time. Admission is decided
    /// once, because the two halves cannot be allowed to disagree — a message
    /// handed back after its caller was told it left the queue stays in the
    /// queue while the caller drops the very re-evaluation that would have
    /// retried it.
    pub(in crate::app) fn dispatch_admitted_composer_message(
        &mut self,
        message: ComposerQueueMessage,
        behavior: ComposerQueueDispatchBehavior,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session_id = message.session_id.clone();
        self.auto_continue_failure_states
            .remove(session_id.as_str());
        if self.try_dispatch_bot_composer_message(
            &session_id,
            &message.text,
            &message.attachments,
            Some(message.desired_runtime.clone()),
            cx,
        ) {
            return;
        }
        let delivery = composer_queue_message_delivery(behavior);
        let Some(runtime) = self.local_authority() else {
            let Some(backend) = self.backend.clone() else {
                let insert_at = self
                    .composer_queue
                    .iter()
                    .position(|queued| queued.session_id == session_id)
                    .unwrap_or(self.composer_queue.len());
                self.composer_queue.insert(insert_at, message);
                self.composer_queue_paused_session_ids
                    .insert(session_id.as_str().to_string());
                self.agent_error = Some("Local runtime is not ready".into());
                cx.notify();
                return;
            };
            self.dispatch_composer_message_remote(message, backend, delivery, window, cx);
            return;
        };
        let ComposerQueueMessage {
            id: message_id,
            desired_runtime: selection,
            text,
            attachments,
            command_invocation,
            mentions,
            dispatch_key,
            ..
        } = message;
        self.notification_suppressed_session_ids
            .remove(session_id.as_str());
        let is_command = command_invocation.is_some();
        // The routing note is built at the send boundary from the references
        // the user actually picked, and it rides the prompt rather than the
        // user's message, so the transcript keeps only their own words.
        let prompt_context = None;
        let generation = self.session_generation;
        let submitted_session_id = session_id.clone();
        let idempotency_key = dispatch_key;
        let optimistic_message = (!is_command).then(|| OptimisticUserMessage {
            mentions: mentions.clone(),
            session_id: session_id.clone(),
            message_idempotency_key: Some(idempotency_key.clone()),
            item_id: TimelineItemId::new(),
            after_sequence: self.session_view_end_sequence(&session_id).unwrap_or(0),
            submitted_at_ms: unix_timestamp_ms(),
            text: text.clone(),
            attachments: attachments.clone(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        self.set_session_turn_pending(&session_id, true);
        self.auto_continue_failure_states
            .remove(session_id.as_str());
        let turn_generation = self.begin_session_turn_generation(&session_id);
        if behavior == ComposerQueueDispatchBehavior::AfterInterrupt {
            self.mark_pending_turn_awaits_running_admission(&session_id);
        }
        // The new user turn reactivates the session, so a pause that the user
        // installed while stopping or pausing auto-continue is lifted again —
        // unless the auto-continue preference itself was turned off.
        if self.auto_continue_enabled(&session_id) {
            self.resume_auto_continue(&session_id, cx);
        }
        if let Some(optimistic_message) = optimistic_message {
            self.install_optimistic_user_message(optimistic_message);
        }
        if self.view_session_id.as_ref() == Some(&session_id) {
            self.agent_error = None;
        }
        cx.notify();
        if !is_command {
            // Keep a durable-submission locator so background delivery and terminal
            // failure states remain reconciled even though transient states are hidden.
            self.composer_submission_locators
                .push(ComposerSubmissionLocator {
                    session_id: session_id.clone(),
                    message_idempotency_key: idempotency_key.clone(),
                });
            self.start_submission_poll(window, cx);
        }
        let submit_key = idempotency_key.clone();
        let authority_generation = self.authority_generation;
        let updated_at_ms_before_send = self.session_updated_at_ms(session_id.as_str());
        let reasoning_effort = selection.reasoning_effort.clone();
        let message_backend = self.backend.clone();
        let side_chat_parent_session_id = self.side_chat_parent_session_id(&session_id);
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let outcome = if let Some(invocation) = command_invocation {
                runtime
                    .agent()
                    .manager()
                    .execute_command(AgentCommandExecuteRequest {
                        session_id: session_id.clone(),
                        command_id: invocation.command_id,
                        trigger: invocation.trigger,
                        source_kind: invocation.source_kind,
                        command_text: invocation.command_text,
                        command_name: invocation.command_name,
                        arguments: invocation.arguments,
                        prompt_id: invocation.prompt_id,
                        attachments,
                        // Commands execute against the manager's durable effective
                        // runtime. Do not fence them with a composer snapshot that
                        // may have been superseded by runtime normalization.
                        reasoning_effort: None,
                        correlation_id: None,
                    })
                    .await
                    .map(|_| ())
            } else {
                let backend = message_backend.ok_or_else(|| {
                    vibex_core::VibexError::capability(
                        "backend_unavailable",
                        "the authoritative runtime is unavailable",
                    )
                });
                match backend {
                    Ok(backend) => backend
                        .agent()
                        .send_message_with_mentions(MutationRequest::new(
                            vibex_core::HumanAgentMessageRequest {
                                mentions,
                                side_chat_parent_session_id,
                                plugin_authoring_id: None,
                                message: SendAgentMessageRequest {
                                    session_id: session_id.clone(),
                                    message_idempotency_key: idempotency_key,
                                    desired_runtime: selection,
                                    text,
                                    attachments,
                                    reasoning_effort,
                                    correlation_id: None,
                                    delivery,
                                    prompt_context,
                                    provenance: vibex_core::MessageProvenance::HumanInput,
                                    mentions: Vec::new(),
                                },
                            },
                        ))
                        .await
                        .map(|_| ())
                        .map_err(backend_error_to_vibex),
                    Err(error) => Err(error),
                }
            };
            let session = runtime
                .agent()
                .manager()
                .get_session(&session_id)
                .await
                .ok();
            (outcome, session)
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                let completed = matches!(&outcome, Ok((Ok(_), _)));
                let turn_is_current =
                    this.session_turn_generation(&submitted_session_id) == turn_generation;
                if completed {
                    this.composer_submission_locators
                        .retain(|locator| locator.message_idempotency_key != submit_key);
                    this.composer_submission_states
                        .retain(|state| state.message_idempotency_key != submit_key);
                    this.mark_optimistic_user_message_settled(&submitted_session_id, &submit_key);
                }
                // A submission that never landed, or a command that runs no
                // conversational turn of its own, cannot produce the completion
                // the pre-send queue is waiting on. Releasing the fence here
                // keeps one failed send from stranding every message behind it.
                if !completed || is_command {
                    this.release_composer_queue_fence(message_id);
                }
                // A superseded turn (for example an interrupted predecessor
                // finishing its backend unwind after send-now already handed
                // over the replacement message) must not clear the newer turn's
                // pending flag, overwrite its snapshot, or re-trigger auto-continue.
                if !turn_is_current {
                    cx.notify();
                    return;
                }
                if let Ok((_, Some(session))) = &outcome {
                    this.upsert_session_snapshot(session.clone());
                    this.reconcile_sidebar_state();
                    this.publish_sidebar_invalidation();
                }
                this.set_session_turn_pending(&submitted_session_id, false);
                this.sync_auto_continue_for_session(&submitted_session_id, cx);
                let active = agent_turn_completion_is_active(
                    this.session_generation,
                    generation,
                    this.selected_session_id.as_ref(),
                    &submitted_session_id,
                );
                if active {
                    match &outcome {
                        Ok((Ok(_), _)) => this.refresh_selected_agent_timeline(cx),
                        Ok((Err(error), _))
                            if !is_command
                                && error.code == "message_submission_prompt_dispatch_ambiguous" =>
                        {
                            // The submission poll owns this presentation so the same
                            // delivery issue does not also become a persistent error row.
                        }
                        Ok((Err(error), session)) => {
                            this.report_send_failure(
                                &submitted_session_id,
                                updated_at_ms_before_send,
                                session.as_ref(),
                                format!("{}: {}", error.code, error.message),
                            );
                        }
                        Err(error) => {
                            this.agent_error = Some(format!(
                                "{} failed: {error}",
                                if is_command {
                                    "command execution"
                                } else {
                                    "message submission"
                                }
                            ));
                        }
                    }
                }
                // The steering intent is not this submission's answer. It
                // belongs to the turn a send-now interrupted, and the settled
                // queue re-evaluation spends it once that turn is truly over.
                // Spending it here would hand whatever completion came next the
                // explicit bypass the gesture armed — past the fence, the send
                // mode and the busy check — and one send-now click would walk
                // the whole queue out while a turn still held its session.
                let interrupted = this
                    .composer_queue_interrupted_session_ids
                    .remove(submitted_session_id.as_str());
                if completed || interrupted {
                    this.maybe_dispatch_next_composer_queue_message(
                        Some(&submitted_session_id),
                        if completed {
                            // The submission has durably completed, but the
                            // sidebar session snapshot may still say Running
                            // until its next refresh. The local pending flag
                            // remains the completion fence.
                            ComposerQueueDispatchBehavior::AfterCompletion
                        } else {
                            ComposerQueueDispatchBehavior::Automatic
                        },
                        window,
                        cx,
                    );
                }
                // A failed or cancelled submission only skips this dispatch.
                // The queue stays armed (never paused) and is re-evaluated once
                // a later turn is confirmed to have completed normally.
                cx.notify();
            });
        })
        .detach();
    }

    /// Probes the latest turn outcome when the composer queue is waiting on an
    /// unobserved session revision. The probe caches the answer and marks the
    /// waiting queue for re-evaluation on the next frame, so a normal completion
    /// still advances the queue without user action.
    ///
    /// Returns whether a verdict is on its way. `false` means nothing can judge
    /// the boundary right now, which is what lets the queue fall back to the
    /// session's own state instead of waiting forever.
    pub(in crate::app) fn probe_composer_queue_turn_status(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session_turn_pending(session_id)
            || self
                .composer_queue_steering_dispatches
                .contains_key(session_id.as_str())
        {
            return false;
        }
        let Some(session_updated_at_ms) = self
            .registered_session(session_id.as_str())
            .map(|session| session.updated_at_ms)
        else {
            return false;
        };
        if self
            .cached_auto_continue_turn_status(session_id, session_updated_at_ms)
            .and_then(AutoContinueTurnStatus::composer_queue_verdict)
            .is_some()
        {
            return true;
        }
        self.probe_auto_continue_turn_status(session_id.clone(), session_updated_at_ms, cx)
    }

    /// Dispatches the head of the pre-send queue when it is ready to leave.
    ///
    /// The queue is one ordered list across sessions, so only its first entry is
    /// ever a candidate: a message behind a scheduled one waits for that
    /// schedule to fire and for its turn to end normally, and a message behind
    /// another session's entry waits for that session the same way.
    ///
    /// `origin` names the session whose change asked for this evaluation, and
    /// `behavior` says what that change was. The behavior only reaches the head
    /// when the head belongs to `origin`: a user action aimed at one session
    /// never releases another session's message on that session's terms.
    ///
    /// Returns whether a message was handed to the submission path. Waiting for
    /// an unobserved or abnormal turn boundary never pauses the queue: the
    /// message is only deferred and the queue is re-evaluated once a later turn
    /// is confirmed to have completed normally. The paused state is reserved for
    /// an explicit user interrupt.
    ///
    /// A `true` means the entry really left: the admission decided here is the
    /// one the submission path honors, and a message that comes back anyway
    /// (only a local runtime that is not ready does that) is reported as `false`
    /// so the caller keeps re-evaluating the queue it still holds.
    pub(in crate::app) fn maybe_dispatch_next_composer_queue_message(
        &mut self,
        origin: Option<&VibexSessionId>,
        behavior: ComposerQueueDispatchBehavior,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.remote_authority_dispatches_composer_queue() {
            return false;
        }
        let now_ms = unix_timestamp_ms();
        let Some(index) = message_schedule::next_queue_message_index(&self.composer_queue, |id| {
            self.queue_message_is_being_edited(id)
                || self.in_flight_native_steer_message_ids.contains_key(&id)
        }) else {
            return false;
        };
        let session_id = self.composer_queue[index].session_id.clone();
        let behavior = if origin == Some(&session_id) {
            behavior
        } else {
            ComposerQueueDispatchBehavior::Automatic
        };
        // A schedule is an explicit instruction to send at a future time. It
        // remains automatic even in Manual queue mode, but never interrupts a
        // running turn, resumes a queue the user explicitly paused, or overtakes
        // the entry in front of it.
        let scheduled_at_ms = self.composer_queue[index].scheduled_at_ms;
        let behavior = if scheduled_at_ms.is_some() {
            ComposerQueueDispatchBehavior::Scheduled
        } else {
            behavior
        };
        // A deadline that has not arrived holds the whole queue: the messages
        // behind it are not allowed to overtake it.
        if scheduled_at_ms.is_some_and(|at_ms| at_ms > now_ms) {
            return false;
        }
        if self.registered_session(session_id.as_str()).is_none() {
            self.load_queued_session(session_id, behavior, window, cx);
            return false;
        }
        let session = self.registered_session(session_id.as_str());
        let session_state = session.map(|session| session.state);
        let cached_turn_verdict = session
            .and_then(|session| {
                self.cached_auto_continue_turn_status(&session_id, session.updated_at_ms)
            })
            .and_then(AutoContinueTurnStatus::composer_queue_verdict);
        let waits_for_continuation =
            composer_queue_waits_for_continuation(behavior, session_state, cached_turn_verdict);
        // A deadline is its own instruction: it stays automatic even in Manual
        // queue mode, so the ordinary send-mode gate never applies to it.
        let dispatch_enabled = scheduled_at_ms.is_some()
            || composer_queue_dispatch_enabled(
                &self.composer_queue_manual_session_ids,
                &session_id,
                behavior,
            );
        // An explicit send is the reader's own instruction about one message, and
        // it is the one gesture allowed to overtake the queue — so it is also the
        // one that may leave before the previous message's turn has settled. A
        // scheduled head never carries one of these: its deadline pins it to the
        // queue's own order, which is what keeps it from overtaking the entries in
        // front of it.
        //
        // The fence keeps the queue one-at-a-time behind the turn the last
        // hand-over started, and it is scoped to the session that hand-over
        // belongs to. A turn running in another session has no claim on this
        // message: waiting for it could hold a due schedule for as long as the
        // other Agent runs, and — before the fence was per-session — let one
        // stuck child Agent freeze every session's queue.
        let fence_blocks = !composer_queue_behavior_is_explicit(behavior)
            && self.composer_queue_fence_blocks(&session_id);
        // An unobserved revision is not proof of a normal completion, so the
        // queue asks for a verdict. When nothing can judge the boundary right
        // now, an `Idle` session falls back to its settled state so a missing
        // probe cannot strand the queue — whereas an `Error` session is already
        // known to have stopped abnormally and must keep waiting for recovery
        // or an explicit user send.
        let probe_pending = waits_for_continuation
            && cached_turn_verdict.is_none()
            && self.probe_composer_queue_turn_status(&session_id, cx);
        let waits_for_continuation = waits_for_continuation
            && (cached_turn_verdict.is_some()
                || probe_pending
                || session_state == Some(AgentSessionState::Error));
        if !dispatch_enabled
            || self.agent_action_pending
            || self
                .in_flight_interrupt_sessions
                .contains(session_id.as_str())
            || self.in_flight_native_steer_for_session(&session_id)
            || fence_blocks
            || composer_queue_session_blocks_dispatch(
                behavior,
                self.session_turn_pending(&session_id),
                session_state,
            )
            || waits_for_continuation
            || self
                .composer_queue_paused_session_ids
                .contains(session_id.as_str())
        {
            return false;
        }
        let message_id = self.composer_queue[index].id;
        self.dispatch_explicit_queue_message(message_id, behavior, window, cx)
    }

    /// Removes `message_id` from the queue — wherever it sits — and hands it to
    /// the submission path as the admission the caller already decided.
    ///
    /// The rest of the queue keeps its exact order: the entries a send jumped
    /// stay where they were, waiting for the queue's own rhythm. This is what
    /// makes an explicit send about one message — the head a re-evaluation
    /// admitted, or a row the reader sent now — rather than a reorder of
    /// everything in front of it.
    pub(in crate::app) fn dispatch_explicit_queue_message(
        &mut self,
        message_id: u64,
        behavior: ComposerQueueDispatchBehavior,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self
            .composer_queue
            .iter()
            .position(|queued| queued.id == message_id)
        else {
            return false;
        };
        let message = self.composer_queue.remove(index);
        let session_id = message.session_id.clone();
        self.composer_queue_dispatch_fences.insert(
            session_id.as_str().to_string(),
            ComposerQueueDispatchFence {
                session_id: session_id.clone(),
                message_id,
                awaits_turn: message.command_invocation.is_none(),
            },
        );
        self.publish_sidebar_invalidation();
        self.dispatch_admitted_composer_message(message, behavior, window, cx);
        // The one hand-over the submission path still refuses — a local runtime
        // that is not ready — puts the message back where it was and pauses its
        // session. The queue must not report that as a dispatch: its caller
        // drops the session's re-evaluation on a `true`, and the message would
        // then wait for an event that no longer comes.
        let bounced = self
            .composer_queue
            .iter()
            .position(|queued| queued.id == message_id);
        if let Some(bounced) = bounced {
            let message = self.composer_queue.remove(bounced);
            self.composer_queue
                .insert(index.min(self.composer_queue.len()), message);
            self.release_composer_queue_fence(message_id);
        } else {
            self.composer_queue_synced_remote_message_ids
                .remove(&message_id);
            if self.remote_client.is_some() {
                self.enqueue_remote_queue_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                        session_id: session_id.as_str().to_string(),
                        message_id,
                    },
                    cx,
                );
            }
            self.clear_empty_composer_queue_pause(session_id.as_str());
        }
        // The send left the queue, so its name no longer stands and the
        // persisted queue must not bring the message back on the next launch.
        // The write is throttled, but the entry it would restore already
        // carries the key this hand-over submitted with, so a restart that
        // beats the write replays the same submission instead of sending the
        // message a second time.
        self.composer_queue_changed();
        bounced.is_none()
    }

    /// Whether the pre-send queue is still waiting for the turn of the message it
    /// handed over last in `session_id`.
    ///
    /// The queue advances one message at a time: after an entry leaves it, the
    /// entries behind it wait while that message's turn still occupies its
    /// session. The fence never waits on an asynchronous verdict, so a session
    /// that cannot answer a probe still releases the queue once it settles.
    ///
    /// Only the target session's own fence can hold its next entry. A turn
    /// running in another session used to hold every session's queue, so one
    /// stuck child Agent stopped the reader from sending anywhere.
    pub(in crate::app) fn composer_queue_fence_blocks(&self, session_id: &VibexSessionId) -> bool {
        let Some(fence) = self.composer_queue_dispatch_fences.get(session_id.as_str()) else {
            return false;
        };
        if !fence.awaits_turn {
            return false;
        }
        composer_queue_fence_waits(
            self.session_turn_pending(&fence.session_id),
            self.registered_session(fence.session_id.as_str())
                .map(|session| session.state),
        )
    }

    /// Whether a hand-over into `session_id` still has to wait: a locally armed
    /// dispatch, or a session state the authority has not reported as settled.
    ///
    /// This is the same judgment the dispatch fence makes, and a steering
    /// hand-over obeys it too. An explicit send may jump the queue's order, but
    /// it may not jump into a turn that still occupies its session: dispatching
    /// into the turn it just asked to stop only parks the message behind that
    /// turn, and the reader's next stop would release it again as a turn of its
    /// own.
    pub(in crate::app) fn composer_queue_handover_must_wait(
        &self,
        session_id: &VibexSessionId,
    ) -> bool {
        self.in_flight_interrupt_sessions
            .contains(session_id.as_str())
            || self.in_flight_native_steer_for_session(session_id)
            || composer_queue_fence_waits(
                self.session_turn_pending(session_id),
                self.registered_session(session_id.as_str())
                    .map(|session| session.state),
            )
    }

    pub(in crate::app) fn in_flight_native_steer_for_session(
        &self,
        session_id: &VibexSessionId,
    ) -> bool {
        self.in_flight_native_steer_message_ids
            .values()
            .any(|active_session_id| active_session_id == session_id)
    }

    /// Drops the fence of the handed-over message `message_id`.
    ///
    /// Keyed by message rather than by session: a completion may arrive after a
    /// newer hand-over replaced the entry, and that newer fence must not be
    /// released by the older message's settle.
    pub(in crate::app) fn release_composer_queue_fence(&mut self, message_id: u64) {
        self.composer_queue_dispatch_fences
            .retain(|_, fence| fence.message_id != message_id);
    }

    /// Re-evaluates the pre-send queue after a turn outcome became known.
    ///
    /// The queue is one ordered list, so a settled session releases whichever
    /// entry is now at its head — not necessarily that session's own. A queue
    /// the user paused by interrupting stays paused until they explicitly resume
    /// it; a queue that is still waiting is re-armed so a transient block (action
    /// lock, running turn, unobserved revision) cannot strand it.
    pub(in crate::app) fn flush_composer_queue_dispatches_after_continuation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A send-now that had to interrupt a busy session leaves its hand-over
        // armed until the interrupted turn is truly over. This wake is where
        // that evidence arrives — a settle that reached the workbench — so the
        // intent is spent here, once, with the session's own state proving the
        // turn has ended, and with the message the reader actually sent. The
        // rest of the queue keeps its order and its hold: spending the intent
        // anywhere else would let an unrelated completion inherit the explicit
        // bypass the gesture armed.
        let steering_target =
            self.composer_queue_steering_dispatches
                .iter()
                .find_map(|(session_id, message_id)| {
                    VibexSessionId::parse(session_id.clone())
                        .ok()
                        .filter(|parsed| !self.composer_queue_handover_must_wait(parsed))
                        .map(|parsed| (parsed, *message_id))
                });
        if let Some((session_id, message_id)) = steering_target {
            self.composer_queue_steering_dispatches
                .remove(session_id.as_str());
            self.dispatch_explicit_queue_message(
                message_id,
                ComposerQueueDispatchBehavior::AfterInterrupt,
                window,
                cx,
            );
        }
        let session_ids =
            std::mem::take(&mut self.composer_queue_ready_after_continuation_session_ids);
        if session_ids.is_empty() {
            return;
        }
        let dispatched = self.maybe_dispatch_next_composer_queue_message(
            None,
            ComposerQueueDispatchBehavior::AfterCompletion,
            window,
            cx,
        );
        if !dispatched && !self.composer_queue.is_empty() {
            // The head is still waiting on something — a probe, a running turn, a
            // user pause — and this path is what re-reads it.
            self.composer_queue_ready_after_continuation_session_ids
                .extend(session_ids);
        }
    }

    /// Starts editing a queued message.
    ///
    /// When the composer still holds a draft, editing keeps happening inside
    /// the queue row: the draft is not sacrificed for somebody else's text.
    /// When the composer is completely empty, the queued message is lifted
    /// into the composer itself so the user edits it where they normally
    /// type; sending it from there rewrites the queue entry in place, so it
    /// keeps its position. The queue never has to know which editor is
    /// open, because [`Self::queue_message_is_being_edited`] reports both.
    pub(in crate::app) fn begin_composer_queue_edit(
        &mut self,
        message_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut message) = self
            .composer_queue
            .iter()
            .find(|message| message.id == message_id)
            .cloned()
        else {
            return;
        };
        let clipboard_bucket = self
            .config
            .as_ref()
            .map(|config| config.home_dir.join("clipboard-attachments"));
        for attachment in &mut message.attachments {
            if attachment
                .uri
                .as_deref()
                .is_some_and(vibex_core::is_data_image_uri)
                && let Some(path) =
                    message_attachment_image_file(attachment, clipboard_bucket.as_deref())
            {
                attachment.uri = Some(format!("file://{}", path.to_string_lossy()));
            }
        }
        let composer_input = self.ensure_composer_input(window, cx);
        let composer_free = self.composer_attachments.is_empty()
            && self
                .view_session_id
                .as_ref()
                .and_then(|session_id| self.composer_drafts.get(session_id.as_str()))
                .is_none_or(|draft| draft.is_empty());
        let composer_empty = composer_input.read(cx).value().trim().is_empty();
        if composer_empty && composer_free {
            let (text, attachments, serial) = composer_queue_edit_insertion(
                &message.text,
                &message.attachments,
                self.composer_attachment_serial,
            );
            self.composer_attachment_serial = serial;
            // set_value suppresses its own change event, so the view fields
            // are written here rather than left to the composer's edit path.
            self.composer_attachments = attachments;
            self.composer_queue_edit_in_composer = Some(ComposerQueueEditInComposer { message_id });
            self.composer_queue_editing_id = None;
            self.composer_queue_edit_attachments.clear();
            self.composer_queue_edit_geometry.input_bounds = None;
            composer_input.update(cx, |input, cx| {
                input.set_value(
                    composer_content_with_mentions(&text, &message.mentions),
                    window,
                    cx,
                );
                input.focus(window, cx);
            });
            self.reset_composer_rephrase();
            self.remember_composer_draft(cx);
            self.sync_remote_composer_queue_edit_holds(cx);
            cx.notify();
            return;
        }
        // One message cannot sit in two editors: reopening it in the queue
        // row releases the composer edit. Whatever the composer holds stays
        // behind as an ordinary draft, exactly like the delete path.
        if self
            .composer_queue_edit_in_composer
            .is_some_and(|edit| edit.message_id == message_id)
        {
            self.composer_queue_edit_in_composer = None;
        }
        let (text, attachments, serial) = composer_queue_edit_insertion(
            &message.text,
            &message.attachments,
            self.composer_attachment_serial,
        );
        self.composer_attachment_serial = serial;
        self.composer_queue_editing_id = Some(message_id);
        self.composer_queue_edit_attachments = attachments;
        self.composer_queue_edit_geometry.input_bounds = None;
        self.composer_queue_edit_input.update(cx, |input, cx| {
            input.set_value(
                composer_content_with_mentions(&text, &message.mentions),
                window,
                cx,
            );
            input.focus(window, cx);
        });
        self.sync_remote_composer_queue_edit_holds(cx);
        cx.notify();
    }

    /// Opens the inline goal editor seeded with the live objective.
    ///
    /// Editing stays inside the goal bar: the composer keeps whatever draft the
    /// user was writing, and saving issues a goal control instead of a prompt.
    pub(in crate::app) fn begin_composer_goal_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = current_active_goal(&self.timeline.items) else {
            return;
        };
        let objective = active.goal.objective.clone();
        self.composer_plan.goal_editing = true;
        self.composer_goal_edit_input.update(cx, |input, cx| {
            input.set_value(objective, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn cancel_composer_goal_edit(&mut self, cx: &mut Context<Self>) {
        if !self.composer_plan.goal_editing {
            return;
        }
        self.composer_plan.goal_editing = false;
        cx.notify();
    }

    /// Applies the edited objective through the goal control surface.
    ///
    /// `set` re-objectives the goal on the neutral surface; adapters that spell
    /// it `edit` are honored when they advertise only that verb.
    pub(in crate::app) fn save_composer_goal_edit(&mut self, cx: &mut Context<Self>) {
        if !self.composer_plan.goal_editing {
            return;
        }
        let objective = self
            .composer_goal_edit_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if objective.is_empty() {
            return;
        }
        let Some(active) = current_active_goal(&self.timeline.items) else {
            self.composer_plan.goal_editing = false;
            cx.notify();
            return;
        };
        let action = if active.actions.contains(&GoalAction::Set) {
            GoalAction::Set
        } else if active.actions.contains(&GoalAction::Edit) {
            GoalAction::Edit
        } else {
            return;
        };
        self.composer_plan.goal_editing = false;
        self.control_session_goal(action, Some(objective), cx);
    }

    pub(in crate::app) fn save_composer_queue_edit(&mut self, cx: &mut Context<Self>) {
        let Some(message_id) = self.composer_queue_editing_id else {
            return;
        };
        let raw_text = self.composer_queue_edit_input.read(cx).value().to_string();
        let (text, attachments) =
            composer_submission_payload(&raw_text, &self.composer_queue_edit_attachments);
        let Some(message) = self
            .composer_queue
            .iter_mut()
            .find(|message| message.id == message_id)
        else {
            self.composer_queue_editing_id = None;
            self.composer_queue_edit_attachments.clear();
            self.composer_queue_edit_geometry.input_bounds = None;
            self.sync_remote_composer_queue_edit_holds(cx);
            cx.notify();
            return;
        };
        if text.trim().is_empty() && attachments.is_empty() {
            return;
        }
        let mentions = composer_mentions(self.composer_queue_edit_input.read(cx).tokens());
        message.text = text.clone();
        message.attachments = attachments.clone();
        message.mentions = mentions.clone();
        message.command_invocation = None;
        let session_id = message.session_id.clone();
        self.composer_queue_editing_id = None;
        self.composer_queue_edit_attachments.clear();
        self.composer_queue_edit_geometry.input_bounds = None;
        self.mark_composer_queue_for_recheck(&session_id);
        // An edited scheduled message names its session after the new text.
        self.composer_queue_changed();
        self.enqueue_remote_queue_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetQueuedSend {
                session_id: session_id.as_str().to_string(),
                message_id,
                text,
                attachments,
                mentions,
            },
            cx,
        );
        self.sync_remote_composer_queue_edit_holds(cx);
        cx.notify();
    }

    pub(in crate::app) fn cancel_composer_queue_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(message_id) = self.composer_queue_editing_id.take()
            && let Some(session_id) = self
                .composer_queue
                .iter()
                .find(|message| message.id == message_id)
                .map(|message| message.session_id.clone())
        {
            self.mark_composer_queue_for_recheck(&session_id);
        }
        self.composer_queue_edit_attachments.clear();
        self.composer_queue_edit_geometry.input_bounds = None;
        self.sync_remote_composer_queue_edit_holds(cx);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_composer_queue_attachment_chip(
        view: WeakEntity<Self>,
        message_id: u64,
        attachment_index: usize,
        attachment: &MessageAttachment,
        can_open_in_tab: bool,
        locale: locale::ResolvedLocale,
        font_size: f32,
        pill_height: f32,
        inner_line_height: f32,
        preview_size: (f32, f32),
        cx: &App,
    ) -> AnyElement {
        let parsed_ui_quote = vibex_core::parse_ui_surface_quote_attachment(attachment);
        let composer_attachment = composer_attachment_from_message(
            attachment,
            format!("queue-attachment:{message_id}:{attachment_index}"),
        );
        let is_image = parsed_ui_quote.is_none() && composer_attachment.is_image();
        let is_pasted_text =
            parsed_ui_quote.is_none() && vibex_core::is_pasted_text_attachment(attachment);
        let chip_kind = if parsed_ui_quote.is_some() {
            vibex_ui::inline_token::InlineTokenKind::UiSurface
        } else {
            vibex_ui::inline_token::classify_attachment(attachment)
        };
        let label = if let Some(ref quote) = parsed_ui_quote {
            if quote.title.trim().is_empty() {
                locale::text_for(locale, "UI Card", "智能卡片", "智能卡片").to_string()
            } else {
                quote.title.clone()
            }
        } else if attachment.label.trim().is_empty() {
            if is_image {
                locale::text_for(locale, "Image", "图片", "圖片").to_string()
            } else if is_pasted_text {
                locale::text_for(locale, "Pasted text", "粘贴文本", "貼上文字").to_string()
            } else {
                locale::text_for(locale, "Attachment", "附件", "附件").to_string()
            }
        } else {
            attachment.label.clone()
        };
        let action_verb = if parsed_ui_quote.is_some() {
            locale::text_for(locale, "Reveal UI card", "定位卡片", "定位卡片")
        } else if is_image {
            locale::text_for(locale, "Preview image", "预览图片", "預覽圖片")
        } else if is_pasted_text {
            locale::text_for(
                locale,
                "Preview pasted text",
                "预览粘贴内容",
                "預覽貼上內容",
            )
        } else {
            locale::text_for(locale, "Open attachment", "打开附件", "開啟附件")
        };
        let action_label = format!("{action_verb}: {label}");
        let chip_color = inline_tokens::inline_token_color(chip_kind, cx);
        let chip_bg = chip_color.opacity(0.14);
        let chip_hover_bg = chip_color.opacity(0.22);
        let chip_active_bg = chip_color.opacity(0.28);
        let chip_border = chip_color.opacity(0.32);
        let chip_hover_border = chip_color.opacity(0.50);
        let icon_size = px((font_size * 0.92).clamp(12.0, 14.0));
        let file_icon_kind = (chip_kind == vibex_ui::inline_token::InlineTokenKind::File)
            .then(|| {
                inline_tokens::resolve_file_icon_kind(
                    composer_attachment.path.as_deref(),
                    Some(&label),
                )
            })
            .flatten();

        let chip =
            h_flex()
                .id(format!(
                    "composer-queue-attachment-{message_id}-{attachment_index}"
                ))
                .flex_none()
                .min_w_0()
                .max_w(px(220.0))
                .h(px(pill_height))
                .items_center()
                .gap(px(4.5))
                .overflow_hidden()
                .rounded(px(6.0))
                .border_1()
                .border_color(chip_border)
                .bg(chip_bg)
                .px(px(6.0))
                .text_size(px(font_size))
                .line_height(px(inner_line_height))
                .font_weight(FontWeight(500.0))
                .text_color(chip_color)
                .role(Role::Button)
                .aria_label(action_label.clone())
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    gpui_base::GlobalState::suppress_text_selection(cx);
                })
                .child(div().flex_none().flex().items_center().child(
                    inline_tokens::inline_token_icon(
                        chip_kind,
                        None,
                        None,
                        file_icon_kind,
                        icon_size,
                        chip_color,
                        cx,
                    ),
                ))
                .child(
                    div()
                        .min_w_0()
                        .flex_shrink(1.0)
                        .truncate()
                        .child(label.clone()),
                );

        if let Some(quote) = parsed_ui_quote {
            let surface_id = quote.surface_id.to_string();
            let tooltip_label = action_label;
            chip.cursor_pointer()
                .hover(move |style| style.bg(chip_hover_bg).border_color(chip_hover_border))
                .active(move |style| style.bg(chip_active_bg))
                .tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = view.update(cx, |this, cx| {
                        this.reveal_ui_surface_in_timeline(&surface_id, cx);
                    });
                })
                .into_any_element()
        } else if is_image {
            let preview_attachment = attachment.clone();
            let preview_source = composer_attachment.path.as_ref().map(|path| {
                Arc::<std::path::Path>::from(std::path::PathBuf::from(path).into_boxed_path())
            });
            let (preview_width, preview_height) = preview_size;
            let tooltip_label = action_label;
            let chip = chip
                .cursor_pointer()
                .hover(move |style| style.bg(chip_hover_bg).border_color(chip_hover_border))
                .active(move |style| style.bg(chip_active_bg))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = view.update(cx, |this, cx| {
                        this.open_message_attachment_preview(preview_attachment.clone(), window, cx)
                    });
                });
            if let Some(image_source) = preview_source {
                chip.tooltip(move |window, cx| {
                    let image_source = image_source.clone();
                    Tooltip::element(move |_, _| {
                        div()
                            .max_w(px(
                                preview_width - COMPOSER_IMAGE_HOVER_PREVIEW_PADDING * 2.0
                            ))
                            .max_h(px(
                                preview_height - COMPOSER_IMAGE_HOVER_PREVIEW_PADDING * 2.0
                            ))
                            .overflow_hidden()
                            .rounded(px(9.0))
                            .child(
                                img(image_source.clone())
                                    .max_w_full()
                                    .max_h(px(
                                        preview_height - COMPOSER_IMAGE_HOVER_PREVIEW_PADDING * 2.0
                                    ))
                                    .object_fit(ObjectFit::Contain),
                            )
                    })
                    .m_0()
                    .rounded(px(12.0))
                    .p(px(6.0))
                    .shadow_lg()
                    .build(window, cx)
                })
                .into_any_element()
            } else {
                chip.tooltip(move |window, cx| {
                    Tooltip::new(tooltip_label.clone()).build(window, cx)
                })
                .into_any_element()
            }
        } else if is_pasted_text {
            let preview_attachment = attachment.clone();
            let tooltip_attachment = attachment.clone();
            let tooltip_view = view.clone();
            let tooltip_label = label;
            chip.cursor_pointer()
                .hover(move |style| style.bg(chip_hover_bg).border_color(chip_hover_border))
                .active(move |style| style.bg(chip_active_bg))
                .tooltip(move |window, cx| {
                    let snippet = tooltip_view
                        .update(cx, |this, _| {
                            this.pasted_text_preview_cache
                                .get_or_load_attachment(&tooltip_attachment)
                        })
                        .ok()
                        .flatten();
                    let label_copy = tooltip_label.clone();
                    Tooltip::element(move |_, cx| {
                        crate::pasted_text_preview::render_pasted_text_tooltip_body(
                            &label_copy,
                            snippet.as_ref(),
                            locale,
                            cx,
                        )
                    })
                    .m_0()
                    .rounded(px(12.0))
                    .p_0()
                    .shadow_lg()
                    .build(window, cx)
                })
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = view.update(cx, |this, cx| {
                        this.open_message_pasted_text_preview(
                            preview_attachment.clone(),
                            Some(window),
                            cx,
                        )
                    });
                })
                .into_any_element()
        } else if can_open_in_tab {
            let tab_attachment = composer_attachment;
            let tooltip_label = action_label;
            chip.cursor_pointer()
                .hover(move |style| style.bg(chip_hover_bg).border_color(chip_hover_border))
                .active(move |style| style.bg(chip_active_bg))
                .tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = view.update(cx, |this, cx| {
                        this.open_composer_attachment_in_tab(&tab_attachment, window, cx)
                    });
                })
                .into_any_element()
        } else {
            let tooltip_label = action_label;
            chip.tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
                .into_any_element()
        }
    }

    pub(in crate::app) fn render_composer_queue_inline_content(
        &self,
        message_id: u64,
        text: &str,
        attachments: &[MessageAttachment],
        mentions: &[VibexUseMention],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.resolved_locale();
        let known =
            Arc::<[vibex_ui::inline_token::KnownInlineEntity]>::from(self.known_inline_entities());
        let source = composer_queue_inline_document(text, attachments, mentions, &known, locale);
        let can_open_in_tab: Arc<[bool]> = attachments
            .iter()
            .enumerate()
            .map(|(index, attachment)| {
                let parsed_ui_quote = vibex_core::parse_ui_surface_quote_attachment(attachment);
                let composer_attachment = composer_attachment_from_message(
                    attachment,
                    format!("queue-attachment:{message_id}:{index}"),
                );
                parsed_ui_quote.is_none()
                    && !composer_attachment.is_image()
                    && self
                        .composer_attachment_tab_path(&composer_attachment)
                        .is_some()
            })
            .collect();
        let preview_size = composer_image_hover_preview_max_size(
            self.last_visibility.layout.viewport_width as f32,
            self.last_visibility.layout.viewport_height as f32,
        );
        let plugin = ComposerQueueInlinePlugin::new(
            message_id,
            Arc::from(attachments.to_vec()),
            can_open_in_tab,
            known,
            self.bot_inline_avatars(),
            self.side_chat_parent_titles_map(),
            locale,
            preview_size,
            cx.weak_entity(),
        );
        let parser_revision = plugin.parser_revision();
        let mut text_view = TextView::markdown(
            SharedString::from(format!("composer-queue-text-{message_id}")),
            source,
        )
        .selectable(false)
        .text_sm()
        .line_height(px(COMPOSER_QUEUE_PREVIEW_LINE_HEIGHT))
        .text_color(cx.theme().foreground)
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .markdown_extensions(
            MarkdownExtensions::default()
                .plugin(plugin)
                .parser_revision(parser_revision),
        );
        if let Some(style) = text_view_style(MarkdownPresentation::Agent, cx) {
            text_view = text_view.style(style.with_paragraph_gap(gpui::rems(0.25)));
        }

        // The three-line preview viewport clips long messages; hovering the
        // content lets the wheel scroll the remaining lines into view.
        div()
            .id(format!("composer-queue-content-{message_id}"))
            .w_full()
            .min_w_0()
            .max_h(px(COMPOSER_QUEUE_PREVIEW_MAX_HEIGHT))
            .overflow_hidden()
            .overflow_y_scroll()
            .child(text_view)
            .into_any_element()
    }

    pub(in crate::app) fn delete_composer_queue_message(
        &mut self,
        message_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .composer_queue
            .iter()
            .position(|message| message.id == message_id)
        else {
            return;
        };
        let session_id = self.composer_queue[index].session_id.clone();
        let removed = self.composer_queue.remove(index);
        self.composer_queue_synced_remote_message_ids
            .remove(&message_id);
        self.publish_sidebar_invalidation();
        self.composer_queue_changed();
        self.enqueue_remote_queue_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                session_id: session_id.as_str().to_string(),
                message_id,
            },
            cx,
        );
        if self.composer_queue_editing_id == Some(message_id) {
            self.composer_queue_editing_id = None;
            self.composer_queue_edit_attachments.clear();
            self.composer_queue_edit_geometry.input_bounds = None;
        }
        if self
            .composer_queue_edit_in_composer
            .is_some_and(|edit| edit.message_id == message_id)
        {
            // Deleting the lifted message releases the edit; the composer
            // text stays behind as an ordinary draft the user can still send.
            self.composer_queue_edit_in_composer = None;
        }
        self.sync_remote_composer_queue_edit_holds(cx);
        if !self
            .composer_queue
            .iter()
            .any(|message| message.session_id == session_id)
        {
            self.clear_empty_composer_queue_pause(session_id.as_str());
        } else {
            self.maybe_dispatch_next_composer_queue_message(
                Some(&session_id),
                ComposerQueueDispatchBehavior::Automatic,
                window,
                cx,
            );
        }
        let undo_workbench = cx.weak_entity();
        let undo_session_id = session_id.clone();
        let undo_label = locale::text("Removed queued message", "已移除排队消息", "已移除佇列訊息");
        crate::undo_toast::push_undo_toast::<ComposerQueueUndoNotification>(
            window,
            undo_label,
            move |window, cx| {
                let _ = undo_workbench.update(cx, |this, cx| {
                    this.restore_composer_queue_messages(
                        undo_session_id.clone(),
                        vec![(index, removed.clone())],
                        window,
                        cx,
                    );
                });
            },
            cx,
        );
        cx.notify();
    }

    pub(in crate::app) fn restore_composer_queue_messages(
        &mut self,
        session_id: VibexSessionId,
        mut restored: Vec<(usize, ComposerQueueMessage)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if restored.is_empty() {
            return;
        }
        restored.sort_by_key(|(idx, _)| *idx);
        for (idx, message) in restored {
            if self
                .composer_queue
                .iter()
                .any(|existing| existing.id == message.id)
            {
                continue;
            }
            let target_idx = idx.min(self.composer_queue.len());
            self.composer_queue.insert(target_idx, message);
        }
        self.publish_sidebar_invalidation();
        self.composer_queue_changed();
        self.sync_remote_composer_queue_edit_holds(cx);
        self.maybe_dispatch_next_composer_queue_message(
            Some(&session_id),
            ComposerQueueDispatchBehavior::Automatic,
            window,
            cx,
        );
        cx.notify();
    }

    pub(in crate::app) fn clear_empty_composer_queue_pause(&mut self, session_id: &str) {
        if !self
            .composer_queue
            .iter()
            .any(|message| message.session_id.as_str() == session_id)
        {
            let cleared_pause = self.composer_queue_paused_session_ids.remove(session_id);
            self.composer_queue_ready_after_continuation_session_ids
                .remove(session_id);
            if cleared_pause {
                self.publish_sidebar_invalidation();
            }
        }
    }

    pub(in crate::app) fn move_composer_queue_message_relative(
        &mut self,
        message_id: u64,
        target_id: u64,
        after: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if reorder_composer_queue_message(&mut self.composer_queue, message_id, target_id, after) {
            // The order is part of what the reader persisted: the queue is
            // persisted in the order it is shown in.
            self.composer_queue_changed();
            // Moving a message in front of a schedule is the reader's own
            // instruction about what goes next, so a session that is already
            // settled sends the message now instead of waiting for the deadline
            // that used to stand in front of it. The queue is one ordered list,
            // so this only holds when the message reached its head.
            if let Some(session_id) = self
                .composer_queue
                .iter()
                .find(|message| message.id == message_id)
                .map(|message| message.session_id.clone())
            {
                let session_ids: Vec<u64> = self
                    .composer_queue
                    .iter()
                    .filter(|message| message.session_id == session_id)
                    .map(|message| message.id)
                    .collect();
                let before_message_id = session_ids
                    .iter()
                    .position(|id| *id == message_id)
                    .and_then(|pos| session_ids.get(pos + 1).copied());
                self.enqueue_remote_queue_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::MoveQueuedSend {
                        session_id: session_id.as_str().to_string(),
                        message_id,
                        before_message_id,
                    },
                    cx,
                );
                self.mark_composer_queue_for_recheck(&session_id);
                self.maybe_dispatch_next_composer_queue_message(
                    Some(&session_id),
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                );
            }
            cx.notify();
        }
    }

    pub(in crate::app) fn resume_composer_queue(
        &mut self,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer_queue_edit_paused_session_ids
            .remove(session_id.as_str());
        self.composer_queue_paused_session_ids
            .remove(session_id.as_str());
        self.enqueue_remote_queue_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetQueuePaused {
                session_id: session_id.as_str().to_string(),
                paused: false,
            },
            cx,
        );
        self.maybe_dispatch_next_composer_queue_message(
            Some(&session_id),
            ComposerQueueDispatchBehavior::ForceNext,
            window,
            cx,
        );
        cx.notify();
    }

    /// Sends one queued message immediately, preferring the Agent's native
    /// steering path while a turn is running and falling back to interrupt +
    /// resend when native steering is unavailable or not applicable.
    pub(in crate::app) fn send_queued_message_now(
        &mut self,
        message_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(message) = self
            .composer_queue
            .iter()
            .find(|message| message.id == message_id)
            .cloned()
        else {
            return;
        };
        let session_id = message.session_id.clone();
        if self.remote_authority_dispatches_composer_queue() {
            self.enqueue_remote_queue_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SendQueuedSendNow {
                    session_id: session_id.as_str().to_string(),
                    message_id,
                },
                cx,
            );
            cx.notify();
            return;
        }
        let known_unsupported = self
            .native_steering_unsupported_session_ids
            .contains(session_id.as_str());
        if self.agent_session_is_active(&session_id)
            && message.mentions.is_empty()
            && message.command_invocation.is_none()
            && !known_unsupported
        {
            self.native_steer_composer_queue_message(message_id, window, cx);
        } else {
            self.steer_composer_queue_message(message_id, window, cx);
        }
    }

    /// Sends one queued message now, wherever it sits in the queue.
    ///
    /// Only this message leaves. The entries in front of it keep their order
    /// and keep waiting — a queued row is the reader's instruction about what
    /// to send next, so an explicit send of one entry must not release the
    /// entries it jumped, reorder the queue around it, or lift the hold the
    /// rest of it waits under.
    pub(in crate::app) fn steer_composer_queue_message(
        &mut self,
        message_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self
            .composer_queue
            .iter()
            .find(|message| message.id == message_id)
            .map(|message| message.session_id.clone())
        else {
            return;
        };
        if self.in_flight_native_steer_for_session(&session_id)
            || self
                .in_flight_interrupt_sessions
                .contains(session_id.as_str())
        {
            return;
        }
        // An explicit per-message send clears the deadline: the reader asked
        // for this message now, and the entry must not re-arm its old moment —
        // whether the send lands here or after the busy turn it interrupts
        // settles.
        if let Some(message) = self
            .composer_queue
            .iter_mut()
            .find(|message| message.id == message_id)
        {
            message.scheduled_at_ms = None;
        }
        if self.remote_authority_dispatches_composer_queue() {
            self.enqueue_remote_queue_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SendQueuedSendNow {
                    session_id: session_id.as_str().to_string(),
                    message_id,
                },
                cx,
            );
            cx.notify();
            return;
        }
        if self.agent_session_is_active(&session_id) {
            // The turn in the way has to stop first. The intent remembers
            // WHICH message the reader sent, so the settled queue
            // re-evaluation dispatches that one — not whatever sits at the
            // head by then.
            self.composer_queue_steering_dispatches
                .insert(session_id.as_str().to_string(), message_id);
            self.interrupt_session_by_id_with_queue_behavior(
                session_id,
                ComposerQueueInterruptBehavior::Steer,
                window,
                cx,
            );
        } else {
            self.dispatch_explicit_queue_message(
                message_id,
                ComposerQueueDispatchBehavior::ForceNext,
                window,
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_composer_queue_send_mode(
        &mut self,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let manual =
            composer_queue_auto_send_enabled(&self.composer_queue_manual_session_ids, &session_id);
        if manual {
            self.composer_queue_manual_session_ids
                .insert(session_id.as_str().to_string());
        } else {
            self.composer_queue_manual_session_ids
                .remove(session_id.as_str());
            self.maybe_dispatch_next_composer_queue_message(
                Some(&session_id),
                ComposerQueueDispatchBehavior::Automatic,
                window,
                cx,
            );
        }
        self.enqueue_remote_queue_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetQueueManual {
                session_id: session_id.as_str().to_string(),
                manual,
            },
            cx,
        );
        cx.notify();
    }

    pub(in crate::app) fn clear_composer_queue_with_undo(
        &mut self,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let removed: Vec<(usize, ComposerQueueMessage)> = self
            .composer_queue
            .iter()
            .enumerate()
            .filter(|(_, message)| message.session_id == session_id)
            .map(|(idx, message)| (idx, message.clone()))
            .collect();
        self.clear_composer_queue(session_id.clone(), cx);
        if removed.is_empty() {
            return;
        }
        let count = removed.len();
        let message = match self.resolved_locale() {
            locale::ResolvedLocale::ZhCn => format!("已清空 {count} 条排队消息"),
            locale::ResolvedLocale::ZhTw => format!("已清空 {count} 條佇列訊息"),
            _ if count == 1 => "Cleared 1 queued message".to_string(),
            _ => format!("Cleared {count} queued messages"),
        };
        let undo_workbench = cx.weak_entity();
        crate::undo_toast::push_undo_toast::<ComposerQueueUndoNotification>(
            window,
            message,
            move |window, cx| {
                let _ = undo_workbench.update(cx, |this, cx| {
                    this.restore_composer_queue_messages(
                        session_id.clone(),
                        removed.clone(),
                        window,
                        cx,
                    );
                });
            },
            cx,
        );
    }

    pub(in crate::app) fn clear_composer_queue(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let editing_id = self.composer_queue_editing_id;
        let removed_message_ids: Vec<u64> = self
            .composer_queue
            .iter()
            .filter(|message| message.session_id == session_id)
            .map(|message| message.id)
            .collect();
        self.composer_queue
            .retain(|message| message.session_id != session_id);
        for message_id in &removed_message_ids {
            self.composer_queue_synced_remote_message_ids
                .remove(message_id);
        }
        self.publish_sidebar_invalidation();
        self.composer_queue_changed();
        for message_id in removed_message_ids {
            self.enqueue_remote_queue_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                    session_id: session_id.as_str().to_string(),
                    message_id,
                },
                cx,
            );
        }
        if editing_id.is_some_and(|message_id| {
            !self
                .composer_queue
                .iter()
                .any(|message| message.id == message_id)
        }) {
            self.composer_queue_editing_id = None;
            self.composer_queue_edit_attachments.clear();
            self.composer_queue_edit_geometry.input_bounds = None;
        }
        if self.composer_queue_edit_in_composer.is_some_and(|edit| {
            !self
                .composer_queue
                .iter()
                .any(|message| message.id == edit.message_id)
        }) {
            self.composer_queue_edit_in_composer = None;
        }
        self.composer_queue_drop_target = None;
        self.sync_remote_composer_queue_edit_holds(cx);
        self.composer_queue_paused_session_ids
            .remove(session_id.as_str());
        self.composer_queue_ready_after_continuation_session_ids
            .remove(session_id.as_str());
        self.composer_queue_interrupted_session_ids
            .remove(session_id.as_str());
        self.composer_queue_steering_dispatches
            .remove(session_id.as_str());
        cx.notify();
    }

    pub(in crate::app) fn start_submission_poll(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.submission_poll_task.is_some() {
            return;
        }
        self.submission_poll_task = Some(cx.spawn_in(
            window,
            async move |entity: WeakEntity<Self>, cx| {
                loop {
                    cx.background_executor()
                        .timer(SUBMISSION_POLL_INTERVAL)
                        .await;
                    let Ok(gathered) = entity.update_in(cx, |this, _, _| {
                        if this.composer_submission_locators.is_empty() {
                            return None;
                        }
                        // The submission record lives with whichever runtime
                        // accepted the message, so the poll asks the backend.
                        let backend = this.backend.clone()?;
                        let session_id = this.selected_session_id.clone()?;
                        let locators = this
                            .composer_submission_locators
                            .iter()
                            .filter(|locator| locator.session_id == session_id)
                            .cloned()
                            .collect::<Vec<_>>();
                        Some((backend, locators))
                    }) else {
                        break;
                    };
                    let Some((backend, locators)) = gathered else {
                        let stop = entity
                            .update_in(cx, |this, _, _| {
                                this.composer_submission_locators.is_empty()
                            })
                            .unwrap_or(true);
                        if stop {
                            break;
                        }
                        continue;
                    };
                    if locators.is_empty() {
                        continue;
                    }
                    let Ok(fetch) = entity.update_in(cx, |_, _, cx| {
                        gpui_tokio::Tokio::spawn(cx, async move {
                            let mut states = Vec::new();
                            for locator in locators {
                                if let Ok(state) = backend
                                    .agent()
                                    .agent_message_submission(GetMessageSubmissionRequest {
                                        session_id: locator.session_id.clone(),
                                        message_idempotency_key: locator
                                            .message_idempotency_key
                                            .clone(),
                                    })
                                    .await
                                {
                                    states.push(state);
                                }
                            }
                            states
                        })
                    }) else {
                        break;
                    };
                    let Ok(states) = fetch.await else {
                        continue;
                    };
                    if entity
                        .update_in(cx, |this, window, cx| {
                            this.apply_submission_states(states, window, cx)
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                let _ = entity.update_in(cx, |this, _, _| {
                    this.submission_poll_task = None;
                });
            },
        ));
    }

    pub(in crate::app) fn apply_submission_states(
        &mut self,
        states: Vec<MessageSubmissionState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut completed_session_ids = BTreeSet::new();
        let mut ambiguous_any = false;
        // A submission that ended before it ever reached the provider proves no
        // turn was admitted for its session. The local dispatch flag was armed
        // optimistically, though, and only an authoritative snapshot written
        // after the dispatch is allowed to answer it — a failed or cancelled
        // submission writes no such snapshot. The flag then outlived the
        // message it spoke for and held that session's queue forever.
        let mut unadmitted_session_ids = BTreeSet::new();
        for state in &states {
            // A terminal submission has nothing left to observe. Keeping its
            // locator made the poll re-read the same outcome every half second
            // for the rest of the run and push it back onto the composer, so a
            // row the reader closed returned on the next tick — an unsent
            // message that could never be gotten rid of.
            if state.status.is_terminal() {
                self.composer_submission_locators.retain(|locator| {
                    !(locator.session_id == state.session_id
                        && locator.message_idempotency_key == state.message_idempotency_key)
                });
            }
            if state.dispatched_at_ms.is_none()
                && matches!(
                    state.status,
                    MessageSubmissionStatus::Failed | MessageSubmissionStatus::Cancelled
                )
                && !self
                    .composer_submission_locators
                    .iter()
                    .any(|locator| locator.session_id == state.session_id)
            {
                unadmitted_session_ids.insert(state.session_id.as_str().to_string());
            }
            if state.status == MessageSubmissionStatus::Completed
                || composer_submission_failure_reached_provider(state)
            {
                self.mark_optimistic_user_message_settled(
                    &state.session_id,
                    &state.message_idempotency_key,
                );
            }
            if state.status == MessageSubmissionStatus::Completed {
                completed_session_ids.insert(state.session_id.as_str().to_string());
            }
            ambiguous_any |= state.status == MessageSubmissionStatus::AmbiguousPromptDispatch;
        }
        self.release_unadmitted_turn_flags(&unadmitted_session_ids);
        if ambiguous_any {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Warning,
                    ambiguous_message_submission_notice(),
                )
                .id::<AmbiguousMessageSubmissionNotification>()
                .autohide(true),
                cx,
            );
        }
        let mut visible = states
            .into_iter()
            .filter(|state| {
                !matches!(
                    state.status,
                    MessageSubmissionStatus::Completed
                        | MessageSubmissionStatus::AmbiguousPromptDispatch
                ) && !composer_submission_failure_reached_provider(state)
            })
            .collect::<Vec<_>>();
        visible.sort_by_key(|state| state.submission_sequence);
        if self.composer_submission_states != visible {
            self.composer_submission_states = visible;
            cx.notify();
        }
        let selected_session_completed = self
            .selected_session_id
            .as_ref()
            .is_some_and(|session_id| completed_session_ids.contains(session_id.as_str()));
        if selected_session_completed {
            self.timeline.mark_lagged();
            if self.ui_state.workbench.active_tab == "agent" && !self.new_session_open {
                self.refresh_selected_agent_timeline(cx);
            }
        }
        if !completed_session_ids.is_empty() {
            cx.notify();
        }
    }

    pub(in crate::app) fn dismiss_submission_status(
        &mut self,
        message_idempotency_key: String,
        cx: &mut Context<Self>,
    ) {
        self.composer_submission_locators
            .retain(|locator| locator.message_idempotency_key != message_idempotency_key);
        self.composer_submission_states
            .retain(|state| state.message_idempotency_key != message_idempotency_key);
        cx.notify();
    }

    /// Dismisses an unsent message's status row and the row it painted.
    ///
    /// Dismissing alone left the optimistic user message on the timeline with
    /// nothing behind it: the submission is terminal, so no authoritative row
    /// will ever replace it. Discarding the draft is the other half of the
    /// reader's answer that this message is gone.
    pub(in crate::app) fn discard_failed_submission(
        &mut self,
        session_id: &VibexSessionId,
        message_idempotency_key: String,
        cx: &mut Context<Self>,
    ) {
        // Only this submission's row goes. A newer send in the same session owns
        // a row of its own now, and the gate that used to skip the discard
        // whenever a turn was pending deleted nothing at all in that case — the
        // refused message stayed on the timeline with its bar dismissed.
        self.discard_optimistic_user_message(session_id, &message_idempotency_key);
        self.dismiss_submission_status(message_idempotency_key, cx);
    }

    pub(in crate::app) fn submission_runtime_label(
        &self,
        selection: &SessionRuntimeSelection,
    ) -> String {
        self.runtime_catalog
            .as_ref()
            .and_then(|catalog| {
                catalog.options.iter().find(|option| {
                    option.selection.agent_id == selection.agent_id
                        && option.selection.auth_source == selection.auth_source
                        && option.selection.model == selection.model
                })
            })
            .map(|option| {
                format!(
                    "{} / {} / {}",
                    option.agent_label,
                    runtime_auth_source_selection_label(
                        &selection.auth_source,
                        &option.auth_source_label,
                    ),
                    option.model_label
                )
            })
            .unwrap_or_else(|| {
                format!(
                    "{} / {} / {}",
                    selection.agent_id.as_str(),
                    runtime_auth_source_placeholder_label(&selection.auth_source),
                    runtime_model_selection_label(&selection.model)
                )
            })
    }

    pub(in crate::app) fn render_submission_statuses(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session_id = self.selected_session_id.clone()?;
        let rows = self
            .composer_submission_states
            .iter()
            .filter(|state| state.session_id == session_id)
            // Transient queue/dispatch states are already represented by the
            // pending composer action. Only keep actionable terminal outcomes
            // visible in the composer area.
            .filter(|state| composer_submission_status_is_actionable(state.status))
            // Post-dispatch failures were delivered; the timeline (with
            // auto-continue) owns them, so only genuinely unsent messages
            // surface here.
            .filter(|state| !composer_submission_failure_reached_provider(state))
            .cloned()
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return None;
        }
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(6.0))
                .children(rows.into_iter().map(|state| {
                    let terminal = composer_submission_row_is_terminal(state.status);
                    let label = match state.status {
                        MessageSubmissionStatus::AwaitingRuntime
                        | MessageSubmissionStatus::ReadyToDispatch => {
                            let runtime_label =
                                self.submission_runtime_label(&state.desired_runtime);
                            match self.resolved_locale() {
                                locale::ResolvedLocale::En => {
                                    format!("Queued for {runtime_label}")
                                }
                                locale::ResolvedLocale::ZhCn => {
                                    format!("已排队，目标为 {runtime_label}")
                                }
                                locale::ResolvedLocale::ZhTw => {
                                    format!("已排隊，目標為 {runtime_label}")
                                }
                                _ => {
                                    format!("Queued for {runtime_label}")
                                }
                            }
                        }
                        MessageSubmissionStatus::AboutToPrompt
                        | MessageSubmissionStatus::Dispatched => {
                            locale::text("Sending", "正在发送", "正在傳送").to_string()
                        }
                        _ => locale::text("Message was not sent", "消息未发送", "訊息未傳送")
                            .to_string(),
                    };
                    // "Message was not sent" is the same row for every cause:
                    // a missing workspace, a rejected model id, an Agent that
                    // never started. The durable submission kept the Agent's
                    // own bounded refusal, so show it under that sentence
                    // instead of leaving the reader to guess.
                    let failure_reason = (state.status == MessageSubmissionStatus::Failed)
                        .then(|| {
                            vibex_core::RuntimeSelectionActionableError::refusal_detail(
                                state.error_code.as_deref().unwrap_or_default(),
                                state.error_detail_redacted.as_deref(),
                            )
                        })
                        .flatten()
                        .map(|detail| locale::localize_ui_message(&detail));
                    let dismiss_key = state.message_idempotency_key.clone();
                    let dismiss_session = state.session_id.clone();
                    // A row that only reports "not sent" leaves the reader with
                    // nothing to do about it: the text is gone from the composer
                    // and the durable submission will never be delivered. The
                    // draft is still held in the optimistic message, so it can
                    // be handed back to the composer as an ordinary draft and
                    // sent again under a fresh key.
                    // Only the row that speaks for this submission is
                    // recoverable, so a later send's draft cannot be claimed by
                    // an older failure's Retry button.
                    let recoverable = terminal
                        && self
                            .optimistic_user_message_for_submission(
                                &state.session_id,
                                &state.message_idempotency_key,
                            )
                            .is_some_and(|message| {
                                !message.text.trim().is_empty() || !message.attachments.is_empty()
                            });
                    let recover_key = state.message_idempotency_key.clone();
                    let recover_session = state.session_id.clone();
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .min_h(px(32.0))
                        .items_center()
                        .gap_2()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.7))
                        .bg(cx.theme().muted.opacity(0.25))
                        .px(px(10.0))
                        .py(px(6.0))
                        .text_xs()
                        .child(if terminal {
                            Icon::default()
                                .path("icons/vibex/shield-alert.svg")
                                .size(px(14.0))
                                .text_color(cx.theme().danger)
                                .into_any_element()
                        } else {
                            Spinner::new()
                                .icon(Icon::new(IconName::LoaderCircle))
                                .color(cx.theme().muted_foreground)
                                .xsmall()
                                .into_any_element()
                        })
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .child(div().text_color(cx.theme().muted_foreground).child(label))
                                .when_some(failure_reason, |this, reason| {
                                    this.child(
                                        div()
                                            .whitespace_normal()
                                            .text_color(cx.theme().muted_foreground)
                                            .opacity(0.85)
                                            .child(reason),
                                    )
                                }),
                        )
                        .when(terminal, |this| {
                            this.when(recoverable, |this| {
                                this.child(
                                    Button::new(SharedString::from(format!(
                                        "retry-submission-{}",
                                        state.message_idempotency_key
                                    )))
                                    .xsmall()
                                    .ghost()
                                    .compact()
                                    .label(locale::text("Retry", "重试", "重試"))
                                    .tooltip(locale::text(
                                        "Put this message back in the composer",
                                        "把这条消息放回输入框",
                                        "把這則訊息放回輸入框",
                                    ))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.requeue_failed_submission(
                                            &recover_session,
                                            &recover_key,
                                            window,
                                            cx,
                                        );
                                    })),
                                )
                            })
                            .child(
                                Button::new(SharedString::from(format!(
                                    "dismiss-submission-{}",
                                    state.message_idempotency_key
                                )))
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(24.0))
                                .icon(IconName::Close)
                                .tooltip(locale::text(
                                    "Discard this unsent message",
                                    "丢弃这条未发送的消息",
                                    "丟棄這則未傳送的訊息",
                                ))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.discard_failed_submission(
                                            &dismiss_session,
                                            dismiss_key.clone(),
                                            cx,
                                        )
                                    },
                                )),
                            )
                        })
                        .into_any_element()
                }))
                .into_any_element(),
        )
    }

    /// Hands one unsent message back to the composer as an ordinary draft.
    ///
    /// The durable submission is already terminal, so it will never be
    /// delivered; the text lives only in the optimistic row the failed dispatch
    /// installed. Restoring it — mentions included — is what makes the row's
    /// "not sent" a recoverable state instead of a dead end, and the retry goes
    /// out under a fresh idempotency key because the old one is spent.
    pub(in crate::app) fn requeue_failed_submission(
        &mut self,
        session_id: &VibexSessionId,
        message_idempotency_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(message) = self
            .optimistic_user_message_for_submission(session_id, message_idempotency_key)
            .cloned()
        else {
            self.dismiss_submission_status(message_idempotency_key.to_string(), cx);
            return;
        };
        self.discard_optimistic_user_message(session_id, message_idempotency_key);
        self.dismiss_submission_status(message_idempotency_key.to_string(), cx);
        // The text an unsent message carries may refer to its attachments by
        // marker, so the two have to be rebuilt together: a bare text restore
        // would show `attachment_1_…_vbx` instead of the picture.
        let (text, attachments, serial) = composer_queue_edit_insertion(
            &message.text,
            &message.attachments,
            self.composer_attachment_serial,
        );
        let content = composer_content_with_mentions(&text, &message.mentions);
        if self.selected_session_id.as_ref() != Some(session_id) {
            // The row belongs to a session that is not on screen; the draft is
            // what the reader will find when they go back to it.
            self.composer_attachment_serial = serial;
            self.composer_drafts.save(
                session_id.as_str(),
                ComposerDraft {
                    content,
                    attachments,
                    command_entry: None,
                    attachment_serial: serial,
                    schedule: None,
                },
            );
            self.sync_composer_draft_to_runtime(session_id.as_str(), cx);
            cx.notify();
            return;
        }
        self.composer_attachment_serial = serial;
        let input = self.ensure_composer_input(window, cx);
        input.update(cx, |input, cx| {
            input.set_value(content, window, cx);
            input.focus(window, cx);
        });
        self.composer_attachments = attachments;
        self.composer_command_entry = None;
        self.agent_error = None;
        // The requeued message replaces the draft, so the rephraser's preview
        // and Undo no longer describe what the composer holds.
        self.reset_composer_rephrase();
        self.remember_composer_draft(cx);
        cx.notify();
    }

    pub(in crate::app) fn sync_inline_composer_attachments(&mut self, new_session: bool, cx: &App) {
        // InputState owns undo/redo history for the marker text. Keep attachment
        // metadata while editing so undoing a deletion can restore its overlay;
        // submission and draft persistence filter metadata against current text.
        let _ = (new_session, cx);
    }

    pub(in crate::app) fn add_user_message_edit_path(
        &mut self,
        path: &std::path::Path,
        label: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let serial = self.composer_attachment_serial.saturating_add(1);
        self.composer_attachment_serial = serial;
        let Some(edit) = self.view.inline_user_message_edit.as_mut() else {
            return false;
        };
        let label = label.unwrap_or_else(|| {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment")
                .to_string()
        });
        let marker = inline_composer_attachment_marker(serial);
        edit.attachments.push(InlineComposerAttachment {
            attachment: ComposerAttachment {
                id: format!("attachment:{serial}"),
                label,
                path: Some(path.to_string_lossy().into_owned()),
                mime_type: attachment_mime_type(path),
            },
            marker: marker.clone(),
        });
        self.user_message_edit_input.update(cx, |input, cx| {
            input.replace(inline_composer_attachment_insertion(&marker), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
        true
    }

    pub(in crate::app) fn add_user_message_edit_image(
        &mut self,
        image: &Image,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.persist_composer_image(image) {
            Ok(path) => self.add_user_message_edit_path(
                &path,
                Some(format!(
                    "{}.{}",
                    locale::text("Pasted image", "粘贴的图片", "貼上的圖片"),
                    image.format().extension()
                )),
                window,
                cx,
            ),
            Err(error) => {
                self.agent_error = Some(format!("clipboard image capture failed: {error}"));
                cx.notify();
                false
            }
        }
    }

    pub(in crate::app) fn add_user_message_edit_pasted_text(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Ok(path) = self.persist_composer_pasted_text(text) else {
            return false;
        };
        self.pasted_text_preview_cache.insert_for_path(&path, text);
        let label =
            crate::pasted_text_preview::pasted_text_attachment_label(text, self.resolved_locale());
        let serial = self.composer_attachment_serial.saturating_add(1);
        self.composer_attachment_serial = serial;
        let Some(edit) = self.view.inline_user_message_edit.as_mut() else {
            return false;
        };
        let marker = inline_composer_attachment_marker(serial);
        edit.attachments.push(InlineComposerAttachment {
            attachment: ComposerAttachment {
                id: format!("attachment:{serial}"),
                label,
                path: Some(path.to_string_lossy().into_owned()),
                mime_type: Some(vibex_core::PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string()),
            },
            marker: marker.clone(),
        });
        self.user_message_edit_input.update(cx, |input, cx| {
            input.replace(inline_composer_attachment_insertion(&marker), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
        true
    }

    pub(in crate::app) fn add_user_message_edit_clipboard(
        &mut self,
        clipboard: VibexMessageClipboard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !clipboard.is_supported() {
            return false;
        }
        let clipboard_bucket = self
            .config
            .as_ref()
            .map(|config| config.home_dir.join("clipboard-attachments"));
        let Some((insertion, attachments, serial)) = vibex_message_composer_insertion_in(
            &clipboard.text,
            &clipboard.attachments,
            self.composer_attachment_serial,
            clipboard_bucket.as_deref(),
        ) else {
            return false;
        };
        self.composer_attachment_serial = serial;
        let Some(edit) = self.view.inline_user_message_edit.as_mut() else {
            return false;
        };
        edit.attachments.extend(attachments);
        self.user_message_edit_input.update(cx, |input, cx| {
            insert_composer_content(
                input,
                composer_content_with_mentions(&insertion, &clipboard.mentions),
                window,
                cx,
            );
            input.focus(window, cx);
        });
        cx.notify();
        true
    }

    /// Adds one file attachment to the queued-message editor at the caret.
    ///
    /// Mirrors [`Self::add_user_message_edit_path`]: the marker joins the same
    /// buffer the queue edit renders, so the chip overlay and backspace removal
    /// apply without any queue-specific rendering.
    pub(in crate::app) fn add_composer_queue_edit_path(
        &mut self,
        path: &std::path::Path,
        label: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.composer_queue_editing_id.is_none() {
            return false;
        }
        let serial = self.composer_attachment_serial.saturating_add(1);
        self.composer_attachment_serial = serial;
        let label = label.unwrap_or_else(|| {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment")
                .to_string()
        });
        let marker = inline_composer_attachment_marker(serial);
        self.composer_queue_edit_attachments
            .push(InlineComposerAttachment {
                attachment: ComposerAttachment {
                    id: format!("attachment:{serial}"),
                    label,
                    path: Some(path.to_string_lossy().into_owned()),
                    mime_type: attachment_mime_type(path),
                },
                marker: marker.clone(),
            });
        self.composer_queue_edit_input.update(cx, |input, cx| {
            input.replace(inline_composer_attachment_insertion(&marker), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
        true
    }

    pub(in crate::app) fn add_composer_queue_edit_image(
        &mut self,
        image: &Image,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.persist_composer_image(image) {
            Ok(path) => self.add_composer_queue_edit_path(
                &path,
                Some(format!(
                    "{}.{}",
                    locale::text("Pasted image", "粘贴的图片", "貼上的圖片"),
                    image.format().extension()
                )),
                window,
                cx,
            ),
            Err(error) => {
                self.agent_error = Some(format!("clipboard image capture failed: {error}"));
                cx.notify();
                false
            }
        }
    }

    pub(in crate::app) fn add_composer_queue_edit_pasted_text(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.composer_queue_editing_id.is_none() {
            return false;
        }
        let Ok(path) = self.persist_composer_pasted_text(text) else {
            return false;
        };
        self.pasted_text_preview_cache.insert_for_path(&path, text);
        let label =
            crate::pasted_text_preview::pasted_text_attachment_label(text, self.resolved_locale());
        let serial = self.composer_attachment_serial.saturating_add(1);
        self.composer_attachment_serial = serial;
        let marker = inline_composer_attachment_marker(serial);
        self.composer_queue_edit_attachments
            .push(InlineComposerAttachment {
                attachment: ComposerAttachment {
                    id: format!("attachment:{serial}"),
                    label,
                    path: Some(path.to_string_lossy().into_owned()),
                    mime_type: Some(vibex_core::PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string()),
                },
                marker: marker.clone(),
            });
        self.composer_queue_edit_input.update(cx, |input, cx| {
            input.replace(inline_composer_attachment_insertion(&marker), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
        true
    }
}

const COMPOSER_QUEUE_INLINE_PLUGIN_NAME: &str = "vibex-composer-queue-inline";
const COMPOSER_QUEUE_ATTACHMENT_URL_PREFIX: &str = "vibex-queue-attachment:";

/// Builds a literal-escaped Markdown source for one pre-send queued message,
/// keeping inline attachments at their exact `inline_text_offset` positions and
/// annotating `@mentions`, `@files`, `/commands`, and other inline tokens so
/// `TextView` flows text and chips together on the same lines as the composer.
pub(in crate::app) fn composer_queue_inline_document(
    text: &str,
    attachments: &[MessageAttachment],
    mentions: &[VibexUseMention],
    known: &[vibex_ui::inline_token::KnownInlineEntity],
    locale: locale::ResolvedLocale,
) -> String {
    let mut source = String::with_capacity(text.len() + attachments.len() * 32);
    let mut used_attachments = vec![false; attachments.len()];
    let segments = user_message_inline_segment_refs(text, attachments);

    for (segment_index, segment) in segments.iter().enumerate() {
        match segment {
            UserMessageInlineSegmentRef::Text(value) => {
                if value.is_empty() {
                    continue;
                }
                let rendered = vibex_ui::inline_token::render_escaped_markdown_with_tokens(
                    value, mentions, known,
                );
                source.push_str(&rendered);
            }
            UserMessageInlineSegmentRef::Attachment {
                index: attachment_index,
                attachment,
            } => {
                if used_attachments
                    .get(*attachment_index)
                    .copied()
                    .unwrap_or(true)
                {
                    continue;
                }
                used_attachments[*attachment_index] = true;

                let parsed_ui_quote = vibex_core::parse_ui_surface_quote_attachment(attachment);
                let label = if let Some(quote) = parsed_ui_quote {
                    if quote.title.trim().is_empty() {
                        locale::text_for(locale, "UI Card", "智能卡片", "智能卡片").to_string()
                    } else {
                        quote.title
                    }
                } else if attachment.label.trim().is_empty() {
                    if message_attachment_is_image(attachment) {
                        locale::text_for(locale, "Image", "图片", "圖片").to_string()
                    } else {
                        locale::text_for(locale, "Attachment", "附件", "附件").to_string()
                    }
                } else {
                    attachment.label.clone()
                };
                let sanitized_label = label.replace(['\r', '\n'], " ");
                if sanitized_label.trim().is_empty() {
                    continue;
                }

                if source
                    .chars()
                    .next_back()
                    .is_some_and(|character| !character.is_whitespace())
                {
                    source.push(' ');
                }
                source.push('[');
                source.push_str(&escape_markdown_literal(&sanitized_label));
                source.push_str("](");
                source.push_str(COMPOSER_QUEUE_ATTACHMENT_URL_PREFIX);
                source.push_str(&attachment_index.to_string());
                source.push(')');

                let next_needs_space =
                    segments
                        .get(segment_index + 1)
                        .is_some_and(|next| match next {
                            UserMessageInlineSegmentRef::Text(value) => value
                                .chars()
                                .next()
                                .is_some_and(|character| !character.is_whitespace()),
                            UserMessageInlineSegmentRef::Attachment { .. } => true,
                        });
                if next_needs_space {
                    source.push(' ');
                }
            }
        }
    }

    source
}

enum ParsedQueueInline {
    Attachment { index: usize },
    Token(vibex_ui::inline_token::InlineToken),
}

struct ComposerQueueInlinePlugin {
    message_id: u64,
    attachments: Arc<[MessageAttachment]>,
    can_open_in_tab: Arc<[bool]>,
    known: Arc<[vibex_ui::inline_token::KnownInlineEntity]>,
    bot_avatars: Arc<BTreeMap<String, vibex_core::BotAvatar>>,
    side_chat_parent_titles: Arc<BTreeMap<String, Option<String>>>,
    locale: locale::ResolvedLocale,
    preview_size: (f32, f32),
    view: WeakEntity<VibexWorkbench>,
    parser_revision: u64,
}

impl ComposerQueueInlinePlugin {
    #[allow(clippy::too_many_arguments)]
    fn new(
        message_id: u64,
        attachments: Arc<[MessageAttachment]>,
        can_open_in_tab: Arc<[bool]>,
        known: Arc<[vibex_ui::inline_token::KnownInlineEntity]>,
        bot_avatars: Arc<BTreeMap<String, vibex_core::BotAvatar>>,
        side_chat_parent_titles: Arc<BTreeMap<String, Option<String>>>,
        locale: locale::ResolvedLocale,
        preview_size: (f32, f32),
        view: WeakEntity<VibexWorkbench>,
    ) -> Self {
        use std::hash::{Hash as _, Hasher as _};

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        COMPOSER_QUEUE_INLINE_PLUGIN_NAME.hash(&mut hasher);
        message_id.hash(&mut hasher);
        attachments.len().hash(&mut hasher);
        for (index, attachment) in attachments.iter().enumerate() {
            attachment.label.hash(&mut hasher);
            attachment.mime_type.hash(&mut hasher);
            attachment.uri.hash(&mut hasher);
            can_open_in_tab.get(index).copied().hash(&mut hasher);
        }
        known.len().hash(&mut hasher);
        for entity in known.iter() {
            entity.kind.as_str().hash(&mut hasher);
            entity.target.hash(&mut hasher);
        }
        bot_avatars.len().hash(&mut hasher);
        for (bot_id, avatar) in bot_avatars.iter() {
            bot_id.hash(&mut hasher);
            avatar.revision.hash(&mut hasher);
        }
        side_chat_parent_titles.len().hash(&mut hasher);
        for (side_id, parent_title) in side_chat_parent_titles.iter() {
            side_id.hash(&mut hasher);
            parent_title.hash(&mut hasher);
        }
        Self {
            message_id,
            attachments,
            can_open_in_tab,
            known,
            bot_avatars,
            side_chat_parent_titles,
            locale,
            preview_size,
            view,
            parser_revision: hasher.finish(),
        }
    }

    fn parser_revision(&self) -> u64 {
        self.parser_revision
    }

    fn resolve_bot_avatar(
        &self,
        token: &vibex_ui::inline_token::InlineToken,
    ) -> Option<&vibex_core::BotAvatar> {
        if token.kind != vibex_ui::inline_token::InlineTokenKind::Bot {
            return None;
        }
        if let Some(bot_id) = queue_inline_bot_id_from_target(&token.target)
            && let Some(avatar) = self.bot_avatars.get(bot_id)
        {
            return Some(avatar);
        }
        let clean_label = token.label.trim().trim_start_matches('@').trim();
        if clean_label.is_empty() {
            return None;
        }
        self.known
            .iter()
            .find(|entity| {
                entity.kind == vibex_ui::inline_token::InlineTokenKind::Bot
                    && entity.name.trim() == clean_label
            })
            .and_then(|entity| queue_inline_bot_id_from_target(&entity.target))
            .and_then(|bot_id| self.bot_avatars.get(bot_id))
    }
}

impl gpui_base::text::MarkdownPlugin for ComposerQueueInlinePlugin {
    fn name(&self) -> &str {
        COMPOSER_QUEUE_INLINE_PLUGIN_NAME
    }

    fn parse(
        &self,
        node: &gpui_base::text::markdown_ast::Node,
        cx: &gpui_base::text::MarkdownParseContext<'_>,
    ) -> Option<gpui_base::text::MarkdownNode> {
        let gpui_base::text::markdown_ast::Node::Link(link) = node else {
            return None;
        };
        let link_text = queue_mdast_plain_text(node);
        let markdown = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| format!("[{link_text}]({})", link.url));

        if let Some(rest) = link.url.strip_prefix(COMPOSER_QUEUE_ATTACHMENT_URL_PREFIX)
            && let Ok(index) = rest.parse::<usize>()
            && index < self.attachments.len()
        {
            let label = if link_text.trim().is_empty() {
                self.attachments[index].label.clone()
            } else {
                link_text
            };
            return Some(
                gpui_base::text::MarkdownNode::new(
                    COMPOSER_QUEUE_INLINE_PLUGIN_NAME,
                    ParsedQueueInline::Attachment { index },
                )
                .text(label.clone())
                .markdown(markdown)
                .accessibility_label(label),
            );
        }

        let token = vibex_ui::inline_token::decode_inline_token_url(&link.url, &link_text)?;
        let label = token.label.clone();
        Some(
            gpui_base::text::MarkdownNode::new(
                COMPOSER_QUEUE_INLINE_PLUGIN_NAME,
                ParsedQueueInline::Token(token),
            )
            .text(label.clone())
            .markdown(markdown)
            .accessibility_label(label),
        )
    }

    fn render_inline(
        &self,
        node: &gpui_base::text::MarkdownNode,
        context: &gpui_base::text::InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<gpui_base::text::InlineElement> {
        let parsed = node.data::<ParsedQueueInline>()?;
        let font_size = f32::from(context.font_size()).max(11.0);
        let line_height = f32::from(context.line_height()).max(font_size * 1.25);
        let pill_height = (line_height - 1.0).max(font_size * 1.38).min(line_height);
        let inner_line_height = (pill_height - 2.0).max(font_size);
        // Center the pill inside the surrounding line box using the same
        // shaped baseline that `TextView`'s inline flow uses, so pills align
        // on the text baseline and never inflate a 21px line box.
        let body_line = window.text_system().shape_line(
            " ".into(),
            context.font_size(),
            &[context.text_style().to_run(1)],
            None,
        );
        let body_baseline =
            (line_height - f32::from(body_line.ascent) - f32::from(body_line.descent)) * 0.5
                + f32::from(body_line.ascent);
        let top_inset = ((line_height - pill_height) * 0.5).max(0.0);
        let baseline = (body_baseline - top_inset).clamp(0.0, pill_height);

        match parsed {
            ParsedQueueInline::Attachment { index } => {
                let attachment = self.attachments.get(*index)?;
                let can_open_in_tab = self.can_open_in_tab.get(*index).copied().unwrap_or(false);
                let element = VibexWorkbench::render_composer_queue_attachment_chip(
                    self.view.clone(),
                    self.message_id,
                    *index,
                    attachment,
                    can_open_in_tab,
                    self.locale,
                    font_size,
                    pill_height,
                    inner_line_height,
                    self.preview_size,
                    cx,
                );
                Some(gpui_base::text::InlineElement::new(element).with_baseline(px(baseline)))
            }
            ParsedQueueInline::Token(token) => {
                let kind = token.kind;
                let bot_avatar = self.resolve_bot_avatar(token);
                let file_icon_kind = (kind == vibex_ui::inline_token::InlineTokenKind::File)
                    .then(|| {
                        inline_tokens::resolve_file_icon_kind(
                            Some(token.target.as_str()),
                            Some(token.label.as_str()),
                        )
                    })
                    .flatten();
                let color = inline_tokens::resolved_inline_token_color(kind, bot_avatar, cx);
                let bg = color.opacity(0.14);
                let hover_bg = color.opacity(0.22);
                let active_bg = color.opacity(0.28);
                let border = color.opacity(0.32);
                let hover_border = color.opacity(0.50);
                let icon_size = if bot_avatar.is_some() {
                    px((font_size * 1.05).clamp(13.0, 16.0).min(inner_line_height))
                } else {
                    px((font_size * 0.92).clamp(12.0, 14.0))
                };

                let range_key = match node.source_range() {
                    Some(range) => format!("{}-{}", range.start, range.end),
                    None => format!("node-{:x}", std::ptr::from_ref(node) as usize),
                };
                let id = SharedString::from(format!(
                    "composer-queue-token-{}-{range_key}-{}",
                    self.message_id,
                    kind.as_str()
                ));

                let side_chat_display = (kind == vibex_ui::inline_token::InlineTokenKind::Session)
                    .then(|| {
                        let known_entry = queue_inline_session_id_from_target(&token.target)
                            .and_then(|sid| self.side_chat_parent_titles.get(sid));
                        let parsed_label =
                            vibex_ui::inline_token::split_side_chat_mention_label(&token.label);
                        if known_entry.is_none() && parsed_label.is_none() {
                            return None;
                        }
                        let (side_tag, label_parent) = match parsed_label {
                            Some((tag, parent)) => (tag.to_string(), parent.map(str::to_string)),
                            None => (token.label.trim().to_string(), None),
                        };
                        let full_parent = known_entry
                            .and_then(|title| title.as_deref())
                            .map(str::trim)
                            .filter(|title| !title.is_empty())
                            .map(str::to_string);
                        let display_parent = label_parent.or_else(|| {
                            full_parent.as_deref().and_then(|title| {
                                let short = vibex_ui::inline_token::truncate_side_chat_parent_title(
                                    title,
                                    vibex_ui::inline_token::SIDE_CHAT_PARENT_TITLE_MAX_COLS,
                                );
                                (!short.is_empty()).then_some(short)
                            })
                        });
                        let tooltip_parent = full_parent.or_else(|| display_parent.clone());
                        Some((side_tag, display_parent, tooltip_parent))
                    })
                    .flatten();

                let tooltip_label = if let Some((_, _, ref tooltip_parent)) = side_chat_display {
                    let verb =
                        locale::text_for(self.locale, "Open side chat", "打开侧聊", "開啟側聊");
                    match tooltip_parent {
                        Some(parent) => format!("{verb}: {parent}"),
                        None => verb.to_string(),
                    }
                } else {
                    inline_tokens::inline_token_tooltip(kind, &token.label, self.locale)
                };

                let label_el = if let Some((side_tag, display_parent, _)) = side_chat_display {
                    h_flex()
                        .min_w_0()
                        .flex_shrink(1.0)
                        .items_center()
                        .gap(px(4.0))
                        .child(div().flex_none().child(side_tag))
                        .when_some(display_parent, |this, parent| {
                            this.child(
                                div()
                                    .min_w_0()
                                    .flex_shrink(1.0)
                                    .truncate()
                                    .font_weight(FontWeight(400.0))
                                    .text_color(color.opacity(0.72))
                                    .child(format!("· {parent}")),
                            )
                        })
                        .into_any_element()
                } else if kind == vibex_ui::inline_token::InlineTokenKind::File
                    && let Some((name_part, line_suffix)) =
                        queue_split_file_chip_line_suffix(&token.label)
                {
                    h_flex()
                        .min_w_0()
                        .flex_shrink(1.0)
                        .items_center()
                        .child(
                            div()
                                .min_w_0()
                                .flex_shrink(1.0)
                                .truncate()
                                .child(name_part.to_string()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight(400.0))
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(":{line_suffix}")),
                        )
                        .into_any_element()
                } else {
                    div()
                        .min_w_0()
                        .flex_shrink(1.0)
                        .truncate()
                        .child(token.label.clone())
                        .into_any_element()
                };

                let actionable = kind.is_actionable();
                let click_token = token.clone();
                let view = self.view.clone();
                let chip = h_flex()
                    .id(ElementId::Name(id))
                    .flex_none()
                    .min_w_0()
                    .max_w(px(220.0))
                    .h(px(pill_height))
                    .items_center()
                    .gap(px(4.5))
                    .overflow_hidden()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .px(px(6.0))
                    .text_size(px(font_size))
                    .line_height(px(inner_line_height))
                    .font_weight(FontWeight(500.0))
                    .text_color(color)
                    .role(Role::Button)
                    .aria_label(tooltip_label.clone())
                    .tooltip(move |window, cx| {
                        Tooltip::new(tooltip_label.clone()).build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        gpui_base::GlobalState::suppress_text_selection(cx);
                    })
                    .when(actionable, |this| {
                        this.cursor_pointer()
                            .hover(move |style| style.bg(hover_bg).border_color(hover_border))
                            .active(move |style| style.bg(active_bg))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                let _ = view.update(cx, |this, cx| {
                                    this.activate_inline_token(click_token.clone(), window, cx);
                                });
                            })
                    })
                    .child(div().flex_none().flex().items_center().child(
                        inline_tokens::inline_token_icon(
                            kind,
                            token.agent_identity.as_deref(),
                            bot_avatar,
                            file_icon_kind,
                            icon_size,
                            color,
                            cx,
                        ),
                    ))
                    .child(label_el);

                Some(
                    gpui_base::text::InlineElement::new(chip.into_any_element())
                        .with_baseline(px(baseline)),
                )
            }
        }
    }
}

fn queue_inline_bot_id_from_target(target: &str) -> Option<&str> {
    let trimmed = target.trim();
    if let Some(rest) = trimmed.strip_prefix("vibex://bot/") {
        let id = rest.split(['?', '#']).next().unwrap_or(rest).trim();
        return (!id.is_empty()).then_some(id);
    }
    if let Some(rest) = trimmed.strip_prefix("reference:bot:") {
        let id = rest.trim();
        return (!id.is_empty()).then_some(id);
    }
    (!trimmed.is_empty()).then_some(trimmed)
}

fn queue_inline_session_id_from_target(target: &str) -> Option<&str> {
    let trimmed = target.trim();
    if let Some(rest) = trimmed.strip_prefix("vibex://session/") {
        let id = rest.split(['?', '#']).next().unwrap_or(rest).trim();
        return (!id.is_empty()).then_some(id);
    }
    if let Some(rest) = trimmed.strip_prefix("reference:session:") {
        let id = rest.trim();
        return (!id.is_empty()).then_some(id);
    }
    None
}

fn queue_split_file_chip_line_suffix(label: &str) -> Option<(&str, &str)> {
    let (name, suffix) = label.rsplit_once(':')?;
    if name.is_empty() || suffix.is_empty() {
        return None;
    }
    let valid_suffix = suffix
        .chars()
        .all(|ch| ch.is_ascii_digit() || ch == '-' || ch == '\u{2013}')
        && suffix.chars().any(|ch| ch.is_ascii_digit());
    valid_suffix.then_some((name, suffix))
}

fn queue_mdast_plain_text(node: &gpui_base::text::markdown_ast::Node) -> String {
    let mut out = String::new();
    collect_queue_mdast_text(node, &mut out);
    out
}

fn collect_queue_mdast_text(node: &gpui_base::text::markdown_ast::Node, out: &mut String) {
    use gpui_base::text::markdown_ast::Node as MarkdownAst;

    match node {
        MarkdownAst::Text(text) => out.push_str(&text.value),
        MarkdownAst::InlineCode(code) => out.push_str(&code.value),
        MarkdownAst::Image(image) => out.push_str(&image.alt),
        MarkdownAst::Link(link) => {
            for child in &link.children {
                collect_queue_mdast_text(child, out);
            }
        }
        MarkdownAst::Strong(strong) => {
            for child in &strong.children {
                collect_queue_mdast_text(child, out);
            }
        }
        MarkdownAst::Emphasis(emphasis) => {
            for child in &emphasis.children {
                collect_queue_mdast_text(child, out);
            }
        }
        MarkdownAst::Delete(delete) => {
            for child in &delete.children {
                collect_queue_mdast_text(child, out);
            }
        }
        _ => {}
    }
}
