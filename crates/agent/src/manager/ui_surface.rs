use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use tokio::time::{Duration, timeout};
use vibex_core::{
    CorrelationId, DismissUiSurfaceRequest, IntelligentUiMode, MessageProvenance,
    ReadUiSurfaceHtmlRequest, ReadUiSurfaceHtmlResponse, ReadUiSurfaceSnapshotRequest,
    ReadUiSurfaceSnapshotResponse, SendAgentMessageRequest, SetUiSurfacePinnedRequest,
    SubmitUiSurfaceRequest, TimelineItem, TimelinePayload, TimelineRedactionState, TimelineSource,
    UI_SURFACE_MAX_HTML_HEIGHT_PX, UI_SURFACE_MIN_HTML_HEIGHT_PX, UiHtmlSurfaceMeta,
    UiInteractionMode, UiMcpAppCsp, UiResolutionKind, UiSurfaceActionPayload, UiSurfaceId,
    UiSurfaceMode, UiSurfacePayload, UiSurfaceStatus, UserMessageDelivery, VibexError, VibexResult,
    VibexSessionId, canonicalize_ui_spec, canonicalize_ui_subtitle, canonicalize_ui_title,
    render_fallback_markdown, summarize_ui_surface_action, validate_ui_surface_values,
};
use vibex_db::{
    AgentSessionRuntimeRepository, SessionRepository, UiSurfaceRecord, UiSurfaceRepository,
    UiSurfaceRevisionUpdate, UiSurfaceSettleCasRequest, UiSurfaceSettleOutcome,
};

use super::AgentManager;

/// Default wait timeout when a blocking UI surface tool call does not specify one (10 minutes).
pub const DEFAULT_UI_SURFACE_WAIT_TIMEOUT_MS: u64 = 10 * 60 * 1000;
/// Upper bound on blocking wait timeout (30 minutes).
pub const MAX_UI_SURFACE_WAIT_TIMEOUT_MS: u64 = 30 * 60 * 1000;
/// Lower bound on blocking wait timeout (1 second).
pub const MIN_UI_SURFACE_WAIT_TIMEOUT_MS: u64 = 1000;
/// Default preferred viewport height for HTML surfaces when omitted.
pub const UI_SURFACE_DEFAULT_HTML_HEIGHT_PX: u32 = 420;
/// Strict offline Content-Security-Policy enforced for Tier-2 sandboxed HTML documents.
pub const UI_SURFACE_STRICT_CSP_HEADER: &str = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

impl AgentManager {
    /// Set the runtime-wide Intelligent UI mode.
    pub fn set_intelligent_ui_mode(&self, mode: IntelligentUiMode) {
        self.intelligent_ui_mode
            .store(mode.to_u8(), Ordering::Relaxed);
    }

    /// Read the runtime-wide Intelligent UI mode.
    pub fn intelligent_ui_mode(&self) -> IntelligentUiMode {
        IntelligentUiMode::from_u8(self.intelligent_ui_mode.load(Ordering::Relaxed))
    }

    /// Create and persist a new declarative UI surface on a session timeline.
    pub fn render_ui_surface(
        &self,
        session_id: &VibexSessionId,
        title: &str,
        subtitle: Option<&str>,
        interaction: UiInteractionMode,
        spec_json: &Value,
        fallback_markdown: Option<&str>,
    ) -> VibexResult<(UiSurfaceRecord, TimelineItem)> {
        let (record, item, _) = self.render_ui_surface_with_waiter(
            session_id,
            title,
            subtitle,
            interaction,
            spec_json,
            fallback_markdown,
            false,
        )?;
        Ok((record, item))
    }

    /// Create and persist a new UI surface, optionally registering a blocking
    /// waiter before the timeline broadcast is emitted so concurrent submits
    /// cannot race with waiter registration.
    #[allow(clippy::too_many_arguments)]
    pub fn render_ui_surface_with_waiter(
        &self,
        session_id: &VibexSessionId,
        title: &str,
        subtitle: Option<&str>,
        interaction: UiInteractionMode,
        spec_json: &Value,
        fallback_markdown: Option<&str>,
        register_waiter: bool,
    ) -> VibexResult<(
        UiSurfaceRecord,
        TimelineItem,
        Option<oneshot::Receiver<UiSurfaceActionPayload>>,
    )> {
        if !self.intelligent_ui_mode().is_tier1_enabled() {
            return Err(VibexError::capability(
                "intelligent_ui_disabled",
                "Intelligent UI is disabled in settings",
            ));
        }

        let canonical_title = canonicalize_ui_title(title)?;
        let canonical_subtitle = canonicalize_ui_subtitle(subtitle)?;
        let canonical_spec = canonicalize_ui_spec(spec_json)?;
        let fallback_md = fallback_markdown
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| {
                render_fallback_markdown(
                    &canonical_title,
                    canonical_subtitle.as_deref(),
                    &canonical_spec,
                )
            });

        let mut conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;

        let surface_id = UiSurfaceId::new();
        let waiter = if register_waiter && interaction == UiInteractionMode::Blocking {
            Some(self.register_ui_surface_waiter(&surface_id))
        } else {
            None
        };

        let status = match interaction {
            UiInteractionMode::Blocking => UiSurfaceStatus::Waiting,
            UiInteractionMode::Passive => UiSurfaceStatus::Active,
        };
        let payload = UiSurfacePayload {
            surface_id: surface_id.clone(),
            revision: 1,
            mode: UiSurfaceMode::Spec,
            interaction,
            status,
            title: canonical_title,
            subtitle: canonical_subtitle,
            origin_label: "Agent UI".to_string(),
            spec: Some(canonical_spec),
            html_meta: None,
            fallback_markdown: fallback_md,
            pinned: false,
        };

        let item = match self.append_timeline_item(
            &mut conn,
            &session.id,
            TimelineSource::Agent,
            TimelinePayload::UiSurface(payload.clone()),
            None,
            None,
            TimelineRedactionState::None,
        ) {
            Ok(item) => item,
            Err(err) => {
                if waiter.is_some() {
                    self.clear_ui_surface_waiter(&surface_id);
                }
                return Err(err);
            }
        };
        let record = match UiSurfaceRepository::insert_surface(
            &mut conn,
            &session.id,
            None,
            Some(&item.id),
            &payload,
        ) {
            Ok(record) => record,
            Err(err) => {
                if waiter.is_some() {
                    self.clear_ui_surface_waiter(&surface_id);
                }
                return Err(err);
            }
        };

        if interaction == UiInteractionMode::Blocking {
            SessionRepository::update_state(
                &conn,
                &session.id,
                vibex_core::AgentSessionState::NeedsInput,
            )?;
        }

        Ok((record, item, waiter))
    }

    /// Update an existing UI surface in place, incrementing its revision and
    /// publishing a fresh `TimelinePayload::UiSurface` event.
    #[allow(clippy::too_many_arguments)]
    pub fn update_ui_surface(
        &self,
        session_id: &VibexSessionId,
        surface_id: &UiSurfaceId,
        title: Option<&str>,
        subtitle: Option<Option<&str>>,
        spec_json: Option<&Value>,
        fallback_markdown: Option<&str>,
        status: Option<UiSurfaceStatus>,
    ) -> VibexResult<(UiSurfaceRecord, TimelineItem)> {
        if !self.intelligent_ui_mode().is_tier1_enabled() {
            return Err(VibexError::capability(
                "intelligent_ui_disabled",
                "Intelligent UI is disabled in settings",
            ));
        }

        let mut conn = self.open_migrated()?;
        let existing = UiSurfaceRepository::get_surface(&conn, surface_id)?.ok_or_else(|| {
            VibexError::validation(
                "ui_surface_not_found",
                format!("UI surface `{surface_id}` was not found"),
            )
        })?;
        if existing.session_id != *session_id {
            return Err(VibexError::validation(
                "ui_surface_session_mismatch",
                "UI surface does not belong to this session",
            ));
        }
        if matches!(
            existing.status,
            UiSurfaceStatus::Settled | UiSurfaceStatus::Dismissed
        ) {
            return Err(VibexError::validation(
                "ui_surface_already_settled",
                "cannot update a UI surface that is already settled or dismissed",
            ));
        }

        let canonical_title = title.map(canonicalize_ui_title).transpose()?;
        let canonical_subtitle = match subtitle {
            Some(inner) => Some(canonicalize_ui_subtitle(inner)?),
            None => None,
        };
        let canonical_spec = spec_json.map(canonicalize_ui_spec).transpose()?;

        let effective_title = canonical_title.as_deref().unwrap_or(&existing.title);
        let effective_subtitle = match &canonical_subtitle {
            Some(value) => value.as_deref(),
            None => existing.subtitle.as_deref(),
        };
        let next_fallback = match fallback_markdown.map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => Some(explicit.to_string()),
            None => canonical_spec
                .as_ref()
                .map(|doc| render_fallback_markdown(effective_title, effective_subtitle, doc)),
        };

        let updated = UiSurfaceRepository::update_surface_revision(
            &mut conn,
            UiSurfaceRevisionUpdate {
                surface_id: surface_id.clone(),
                title: canonical_title,
                subtitle: canonical_subtitle,
                spec: canonical_spec,
                html_meta: None,
                fallback_markdown: next_fallback,
                status,
            },
        )?;

        let item = self.append_timeline_item(
            &mut conn,
            session_id,
            TimelineSource::Agent,
            TimelinePayload::UiSurface(updated.to_payload()),
            None,
            None,
            TimelineRedactionState::None,
        )?;

        Ok((updated, item))
    }

    /// Registers a waiter channel for a blocking UI surface before returning
    /// control to the tool call future.
    pub fn register_ui_surface_waiter(
        &self,
        surface_id: &UiSurfaceId,
    ) -> oneshot::Receiver<UiSurfaceActionPayload> {
        let (tx, rx) = oneshot::channel();
        let mut waiters = self
            .ui_surface_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        waiters.insert(surface_id.clone(), tx);
        rx
    }

    /// Removes a waiter if the caller timed out or cancelled before settlement.
    pub fn clear_ui_surface_waiter(&self, surface_id: &UiSurfaceId) {
        let mut waiters = self
            .ui_surface_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        waiters.remove(surface_id);
    }

    /// Waits for a blocking UI surface to be submitted or dismissed, up to `timeout_ms`.
    pub async fn wait_ui_surface(
        &self,
        surface_id: &UiSurfaceId,
        timeout_ms: u64,
        rx: oneshot::Receiver<UiSurfaceActionPayload>,
    ) -> Option<UiSurfaceActionPayload> {
        let bounded = timeout_ms.clamp(
            MIN_UI_SURFACE_WAIT_TIMEOUT_MS,
            MAX_UI_SURFACE_WAIT_TIMEOUT_MS,
        );
        match timeout(Duration::from_millis(bounded), rx).await {
            Ok(Ok(action)) => Some(action),
            Ok(Err(_)) => None,
            Err(_) => {
                self.clear_ui_surface_waiter(surface_id);
                None
            }
        }
    }

    fn wake_ui_surface_waiter(&self, action: &UiSurfaceActionPayload) {
        let sender = self
            .ui_surface_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&action.surface_id);
        if let Some(tx) = sender {
            let _ = tx.send(action.clone());
        }
    }

    /// Submit a user's form values or action button press on a UI surface.
    pub async fn submit_ui_surface(
        &self,
        request: SubmitUiSurfaceRequest,
    ) -> VibexResult<TimelineItem> {
        let surface_lock = self.ui_surface_lock(request.surface_id.as_str())?;
        let _guard = surface_lock.lock().await;

        let mut conn = self.open_migrated()?;
        let existing =
            UiSurfaceRepository::get_surface(&conn, &request.surface_id)?.ok_or_else(|| {
                VibexError::validation(
                    "ui_surface_not_found",
                    format!("UI surface `{}` was not found", request.surface_id),
                )
            })?;
        if existing.session_id != request.session_id {
            return Err(VibexError::validation(
                "ui_surface_session_mismatch",
                "UI surface does not belong to this session",
            ));
        }

        if let Some(spec) = existing.spec.as_ref() {
            validate_ui_surface_values(spec, &request.values)?;
        }

        let resolution_kind = match existing.interaction {
            UiInteractionMode::Blocking => UiResolutionKind::Submit,
            UiInteractionMode::Passive => UiResolutionKind::Action,
        };
        let summary = summarize_ui_surface_action(
            resolution_kind,
            request.label.as_deref().or(request.action_id.as_deref()),
            &request.values,
            None,
        );

        let expected_revision = (request.revision > 0).then_some(request.revision);
        let cas = UiSurfaceRepository::settle_surface_cas(
            &mut conn,
            UiSurfaceSettleCasRequest {
                surface_id: request.surface_id.clone(),
                expected_revision,
                next_status: UiSurfaceStatus::Settled,
                resolution_kind,
                action_id: request.action_id.clone(),
                values: request.values.clone(),
                summary: summary.clone(),
                resolved_by_device_id: request.actor_device_id.clone(),
            },
        )?;

        let record = match cas {
            UiSurfaceSettleOutcome::Settled(record) => record,
            UiSurfaceSettleOutcome::NotFound => {
                return Err(VibexError::validation(
                    "ui_surface_not_found",
                    "UI surface was not found",
                ));
            }
            UiSurfaceSettleOutcome::RevisionMismatch { current } => {
                return Err(VibexError::validation(
                    "ui_surface_revision_mismatch",
                    format!(
                        "UI surface has moved to revision {}, reload before submitting",
                        current.revision
                    ),
                ));
            }
            UiSurfaceSettleOutcome::AlreadySettled(_) => {
                return Err(VibexError::validation(
                    "ui_surface_already_settled",
                    "UI surface has already been settled",
                ));
            }
        };

        let action_payload = UiSurfaceActionPayload {
            surface_id: record.id.clone(),
            revision: record.revision,
            action: resolution_kind,
            action_id: request.action_id.clone(),
            label: request.label.clone(),
            values: request.values.clone(),
            reason: None,
            summary: summary.clone(),
            actor_device_id: record.resolved_by_device_id.clone(),
        };

        let item = self.append_timeline_item(
            &mut conn,
            &request.session_id,
            TimelineSource::User,
            TimelinePayload::UiSurfaceAction(action_payload.clone()),
            None,
            None,
            TimelineRedactionState::None,
        )?;

        self.settle_after_user_input_resolution(&conn, &request.session_id)?;
        let passive_runtime_selection = if existing.interaction == UiInteractionMode::Passive {
            AgentSessionRuntimeRepository::get_runtime_state(&conn, &request.session_id)?.and_then(
                |state| {
                    state
                        .desired_runtime_selection
                        .or(state.effective_runtime_selection)
                },
            )
        } else {
            None
        };
        drop(conn);

        self.wake_ui_surface_waiter(&action_payload);

        // For passive surfaces without a waiting tool call, enqueue a structured
        // user turn when the submission coordinator is available so button clicks
        // naturally continue the conversation.
        if let Some(desired_runtime) = passive_runtime_selection
            && self
                .message_submission
                .get()
                .and_then(Weak::upgrade)
                .is_some()
        {
            let _ = self.submit_message_in_background(SendAgentMessageRequest {
                session_id: request.session_id.clone(),
                message_idempotency_key: format!("ui_action_{}_{}", record.id, item.sequence),
                desired_runtime,
                text: format!("[UI Action: {}] {}", existing.title, summary),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: Some(CorrelationId::new()),
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: MessageProvenance::default(),
            });
        }

        Ok(item)
    }

    /// Dismiss an active or waiting UI surface without submitting values.
    pub async fn dismiss_ui_surface(
        &self,
        request: DismissUiSurfaceRequest,
    ) -> VibexResult<TimelineItem> {
        let surface_lock = self.ui_surface_lock(request.surface_id.as_str())?;
        let _guard = surface_lock.lock().await;

        let mut conn = self.open_migrated()?;
        let existing =
            UiSurfaceRepository::get_surface(&conn, &request.surface_id)?.ok_or_else(|| {
                VibexError::validation(
                    "ui_surface_not_found",
                    format!("UI surface `{}` was not found", request.surface_id),
                )
            })?;
        if existing.session_id != request.session_id {
            return Err(VibexError::validation(
                "ui_surface_session_mismatch",
                "UI surface does not belong to this session",
            ));
        }

        let reason = request
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let summary = summarize_ui_surface_action(
            UiResolutionKind::Dismiss,
            None,
            &Default::default(),
            reason.as_deref(),
        );

        let expected_revision = (request.revision > 0).then_some(request.revision);
        let cas = UiSurfaceRepository::settle_surface_cas(
            &mut conn,
            UiSurfaceSettleCasRequest {
                surface_id: request.surface_id.clone(),
                expected_revision,
                next_status: UiSurfaceStatus::Dismissed,
                resolution_kind: UiResolutionKind::Dismiss,
                action_id: None,
                values: Default::default(),
                summary: summary.clone(),
                resolved_by_device_id: request.actor_device_id.clone(),
            },
        )?;

        let record = match cas {
            UiSurfaceSettleOutcome::Settled(record) => record,
            UiSurfaceSettleOutcome::NotFound => {
                return Err(VibexError::validation(
                    "ui_surface_not_found",
                    "UI surface was not found",
                ));
            }
            UiSurfaceSettleOutcome::RevisionMismatch { current } => {
                return Err(VibexError::validation(
                    "ui_surface_revision_mismatch",
                    format!(
                        "UI surface has moved to revision {}, reload before dismissing",
                        current.revision
                    ),
                ));
            }
            UiSurfaceSettleOutcome::AlreadySettled(_) => {
                return Err(VibexError::validation(
                    "ui_surface_already_settled",
                    "UI surface has already been settled",
                ));
            }
        };

        let action_payload = UiSurfaceActionPayload {
            surface_id: record.id.clone(),
            revision: record.revision,
            action: UiResolutionKind::Dismiss,
            action_id: None,
            label: None,
            values: Default::default(),
            reason,
            summary,
            actor_device_id: record.resolved_by_device_id.clone(),
        };

        let item = self.append_timeline_item(
            &mut conn,
            &request.session_id,
            TimelineSource::User,
            TimelinePayload::UiSurfaceAction(action_payload.clone()),
            None,
            None,
            TimelineRedactionState::None,
        )?;

        self.settle_after_user_input_resolution(&conn, &request.session_id)?;
        drop(conn);

        self.wake_ui_surface_waiter(&action_payload);

        Ok(item)
    }

    /// Dismisses all currently waiting UI surfaces in `session_id` (e.g., when
    /// the user sends a direct Composer message instead of filling the form) and
    /// unblocks any waiting tool calls.
    pub fn dismiss_waiting_ui_surfaces_for_session(
        &self,
        session_id: &VibexSessionId,
        reason: &str,
    ) -> VibexResult<Vec<TimelineItem>> {
        let mut conn = self.open_migrated()?;
        let dismissed = UiSurfaceRepository::dismiss_waiting_surfaces_for_session(
            &mut conn, session_id, reason,
        )?;
        if dismissed.is_empty() {
            return Ok(Vec::new());
        }

        let summary = summarize_ui_surface_action(
            UiResolutionKind::Dismiss,
            None,
            &Default::default(),
            Some(reason),
        );
        let mut items = Vec::with_capacity(dismissed.len());
        let mut actions = Vec::with_capacity(dismissed.len());
        for record in dismissed {
            let action_payload = UiSurfaceActionPayload {
                surface_id: record.id.clone(),
                revision: record.revision,
                action: UiResolutionKind::Dismiss,
                action_id: None,
                label: None,
                values: Default::default(),
                reason: Some(reason.to_string()),
                summary: summary.clone(),
                actor_device_id: None,
            };
            let item = self.append_timeline_item(
                &mut conn,
                session_id,
                TimelineSource::System,
                TimelinePayload::UiSurfaceAction(action_payload.clone()),
                None,
                None,
                TimelineRedactionState::None,
            )?;
            items.push(item);
            actions.push(action_payload);
        }

        self.settle_after_user_input_resolution(&conn, session_id)?;
        drop(conn);

        for action in &actions {
            self.wake_ui_surface_waiter(action);
        }

        Ok(items)
    }

    /// Directory holding content-addressed HTML and PNG artifacts for Tier-2 UI surfaces.
    pub fn ui_surface_blob_dir(&self) -> PathBuf {
        self.db_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("ui-surfaces")
    }

    /// Scratch directory for temporary headless snapshot rendering (never `/tmp`).
    pub fn ui_surface_scratch_dir(&self) -> PathBuf {
        self.ui_surface_blob_dir().join("scratch")
    }

    fn store_ui_surface_blob(&self, ext: &str, bytes: &[u8]) -> VibexResult<String> {
        let dir = self.ui_surface_blob_dir();
        std::fs::create_dir_all(&dir).map_err(|err| {
            VibexError::storage(
                "ui_surface_blob_dir_failed",
                format!("failed to create ui-surfaces artifact directory: {err}"),
            )
        })?;
        let digest = Sha256::digest(bytes);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let artifact_id = format!("{hex}.{ext}");
        let target = dir.join(&artifact_id);
        if !target.exists() {
            let tmp = dir.join(format!(".{artifact_id}.tmp-{}", std::process::id()));
            std::fs::write(&tmp, bytes).map_err(|err| {
                VibexError::storage(
                    "ui_surface_blob_write_failed",
                    format!("failed to write ui-surface artifact: {err}"),
                )
            })?;
            std::fs::rename(&tmp, &target).map_err(|err| {
                let _ = std::fs::remove_file(&tmp);
                VibexError::storage(
                    "ui_surface_blob_commit_failed",
                    format!("failed to commit ui-surface artifact: {err}"),
                )
            })?;
        }
        Ok(artifact_id)
    }

    fn load_ui_surface_blob(&self, artifact_id: &str) -> VibexResult<Vec<u8>> {
        if artifact_id.is_empty()
            || artifact_id.contains('/')
            || artifact_id.contains('\\')
            || artifact_id.contains("..")
            || artifact_id.starts_with('.')
        {
            return Err(VibexError::validation(
                "ui_surface_invalid_artifact_id",
                "invalid UI surface artifact identifier",
            ));
        }
        let path = self.ui_surface_blob_dir().join(artifact_id);
        std::fs::read(&path).map_err(|err| {
            VibexError::storage(
                "ui_surface_artifact_missing",
                format!("failed to read UI surface artifact `{artifact_id}`: {err}"),
            )
        })
    }

    /// Persists a sandboxed HTML UI surface (Tier-2) along with its optional PNG
    /// snapshot artifact and emits a `TimelinePayload::UiSurface` timeline item.
    #[allow(clippy::too_many_arguments)]
    pub fn render_html_ui_surface(
        &self,
        session_id: &VibexSessionId,
        surface_id: UiSurfaceId,
        title: &str,
        subtitle: Option<&str>,
        sandboxed_html: &str,
        fallback_markdown: &str,
        preferred_height_px: Option<u32>,
        snapshot_png: Option<(&[u8], u32, u32)>,
    ) -> VibexResult<(UiSurfaceRecord, TimelineItem)> {
        if !self.intelligent_ui_mode().is_tier2_enabled() {
            return Err(VibexError::capability(
                "intelligent_ui_html_disabled",
                "Sandboxed HTML UI surfaces are disabled in settings",
            ));
        }
        let canonical_title = canonicalize_ui_title(title)?;
        let canonical_subtitle = canonicalize_ui_subtitle(subtitle)?;
        let fallback_md = fallback_markdown.trim();
        if fallback_md.is_empty() {
            return Err(VibexError::validation(
                "ui_html_fallback_required",
                "fallbackMarkdown is required for HTML surfaces",
            ));
        }

        let html_artifact_id = self.store_ui_surface_blob("html", sandboxed_html.as_bytes())?;
        let (snapshot_artifact_id, snapshot_width, snapshot_height) = match snapshot_png {
            Some((png_bytes, w, h)) => {
                let id = self.store_ui_surface_blob("png", png_bytes)?;
                (Some(id), Some(w), Some(h))
            }
            None => (None, None, None),
        };

        let clamped_height = preferred_height_px
            .map(|h| h.clamp(UI_SURFACE_MIN_HTML_HEIGHT_PX, UI_SURFACE_MAX_HTML_HEIGHT_PX))
            .unwrap_or(UI_SURFACE_DEFAULT_HTML_HEIGHT_PX);
        let html_meta = UiHtmlSurfaceMeta {
            artifact_id: Some(html_artifact_id),
            snapshot_artifact_id,
            preferred_height_px: Some(clamped_height),
            resource_uri: None,
            snapshot_width,
            snapshot_height,
            ..Default::default()
        };

        let mut conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;

        let payload = UiSurfacePayload {
            surface_id,
            revision: 1,
            mode: UiSurfaceMode::Html,
            interaction: UiInteractionMode::Passive,
            status: UiSurfaceStatus::Active,
            title: canonical_title,
            subtitle: canonical_subtitle,
            origin_label: "Agent Canvas".to_string(),
            spec: None,
            html_meta: Some(html_meta),
            fallback_markdown: fallback_md.to_string(),
            pinned: false,
        };

        let item = self.append_timeline_item(
            &mut conn,
            &session.id,
            TimelineSource::Agent,
            TimelinePayload::UiSurface(payload.clone()),
            None,
            None,
            TimelineRedactionState::None,
        )?;
        let record = UiSurfaceRepository::insert_surface(
            &mut conn,
            &session.id,
            None,
            Some(&item.id),
            &payload,
        )?;

        Ok((record, item))
    }

    /// Persists an MCP App (`UiSurfaceMode::McpApp`) surface fetched from a
    /// `ui://` resource and inserts its timeline entry card with clear
    /// `MCP · <server_name>` origin attribution.
    #[allow(clippy::too_many_arguments)]
    pub fn render_mcp_app_surface(
        &self,
        session_id: &VibexSessionId,
        surface_id: UiSurfaceId,
        server_id: &str,
        server_name: &str,
        tool_name: &str,
        resource_uri: &str,
        title: &str,
        subtitle: Option<&str>,
        sandboxed_html: &str,
        mcp_csp: Option<UiMcpAppCsp>,
        fallback_markdown: &str,
        preferred_height_px: Option<u32>,
        snapshot_png: Option<(&[u8], u32, u32)>,
    ) -> VibexResult<(UiSurfaceRecord, TimelineItem)> {
        if !self.intelligent_ui_mode().is_tier2_enabled() {
            return Err(VibexError::capability(
                "intelligent_ui_mcp_apps_disabled",
                "MCP Apps UI surfaces require Intelligent UI mode to be set to Full",
            ));
        }

        let canonical_title = canonicalize_ui_title(title)?;
        let canonical_subtitle = canonicalize_ui_subtitle(subtitle)?;
        let fallback_md = fallback_markdown.trim();
        let fallback_text = if fallback_md.is_empty() {
            format!("**{canonical_title}**\n\nMCP App from `{server_name}` (`{resource_uri}`).")
        } else {
            fallback_md.to_string()
        };

        let html_artifact_id = self.store_ui_surface_blob("html", sandboxed_html.as_bytes())?;
        let (snapshot_artifact_id, snapshot_width, snapshot_height) = match snapshot_png {
            Some((png_bytes, w, h)) => {
                let id = self.store_ui_surface_blob("png", png_bytes)?;
                (Some(id), Some(w), Some(h))
            }
            None => (None, None, None),
        };

        let clamped_height = preferred_height_px
            .map(|h| h.clamp(UI_SURFACE_MIN_HTML_HEIGHT_PX, UI_SURFACE_MAX_HTML_HEIGHT_PX))
            .unwrap_or(UI_SURFACE_DEFAULT_HTML_HEIGHT_PX);
        let server_display = server_name.trim();
        let origin_label = if server_display.is_empty() {
            "MCP App".to_string()
        } else {
            format!("MCP · {server_display}")
        };
        let html_meta = UiHtmlSurfaceMeta {
            artifact_id: Some(html_artifact_id),
            snapshot_artifact_id,
            preferred_height_px: Some(clamped_height),
            resource_uri: Some(resource_uri.to_string()),
            snapshot_width,
            snapshot_height,
            mcp_server_id: Some(server_id.to_string()),
            mcp_server_name: Some(server_display.to_string()),
            mcp_tool_name: Some(tool_name.to_string()),
            mcp_csp,
        };

        let mut conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;

        let payload = UiSurfacePayload {
            surface_id,
            revision: 1,
            mode: UiSurfaceMode::McpApp,
            interaction: UiInteractionMode::Passive,
            status: UiSurfaceStatus::Active,
            title: canonical_title,
            subtitle: canonical_subtitle,
            origin_label,
            spec: None,
            html_meta: Some(html_meta),
            fallback_markdown: fallback_text,
            pinned: false,
        };

        let item = self.append_timeline_item(
            &mut conn,
            &session.id,
            TimelineSource::Agent,
            TimelinePayload::UiSurface(payload.clone()),
            None,
            None,
            TimelineRedactionState::None,
        )?;
        let record = UiSurfaceRepository::insert_surface(
            &mut conn,
            &session.id,
            None,
            Some(&item.id),
            &payload,
        )?;

        Ok((record, item))
    }

    /// Toggles the persisted `pinned` state (Saved View) of a UI surface and
    /// publishes an updated `TimelinePayload::UiSurface` item so every desktop,
    /// mobile, and terminal client stays in sync across reconnects and restarts.
    pub fn set_ui_surface_pinned(
        &self,
        request: SetUiSurfacePinnedRequest,
    ) -> VibexResult<TimelineItem> {
        let mut conn = self.open_migrated()?;
        let existing =
            UiSurfaceRepository::get_surface(&conn, &request.surface_id)?.ok_or_else(|| {
                VibexError::validation(
                    "ui_surface_not_found",
                    format!("UI surface `{}` was not found", request.surface_id),
                )
            })?;
        if existing.session_id != request.session_id {
            return Err(VibexError::validation(
                "ui_surface_session_mismatch",
                "UI surface does not belong to this session",
            ));
        }

        let updated =
            UiSurfaceRepository::set_pinned(&mut conn, &request.surface_id, request.pinned)?
                .ok_or_else(|| {
                    VibexError::validation("ui_surface_not_found", "UI surface was not found")
                })?;

        let item = self.append_timeline_item(
            &mut conn,
            &request.session_id,
            TimelineSource::User,
            TimelinePayload::UiSurface(updated.to_payload()),
            None,
            None,
            TimelineRedactionState::None,
        )?;
        Ok(item)
    }

    /// Lists all pinned UI surfaces for a session in most-recently-pinned order.
    pub fn list_pinned_ui_surfaces(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Vec<UiSurfaceRecord>> {
        let conn = self.open_migrated()?;
        UiSurfaceRepository::list_pinned_surfaces(&conn, session_id)
    }

    /// Reads the authoritative persisted record for a single UI surface.
    pub fn get_ui_surface_record(
        &self,
        surface_id: &UiSurfaceId,
    ) -> VibexResult<Option<UiSurfaceRecord>> {
        let conn = self.open_migrated()?;
        UiSurfaceRepository::get_surface(&conn, surface_id)
    }

    /// Updates an existing Tier-2 HTML UI surface in place with a fresh revision,
    /// new HTML blob, and optional refreshed PNG snapshot.
    #[allow(clippy::too_many_arguments)]
    pub fn update_html_ui_surface(
        &self,
        session_id: &VibexSessionId,
        surface_id: &UiSurfaceId,
        title: Option<&str>,
        subtitle: Option<Option<&str>>,
        sandboxed_html: &str,
        fallback_markdown: Option<&str>,
        preferred_height_px: Option<u32>,
        snapshot_png: Option<(&[u8], u32, u32)>,
        status: Option<UiSurfaceStatus>,
    ) -> VibexResult<(UiSurfaceRecord, TimelineItem)> {
        if !self.intelligent_ui_mode().is_tier2_enabled() {
            return Err(VibexError::capability(
                "intelligent_ui_html_disabled",
                "Sandboxed HTML UI surfaces are disabled in settings",
            ));
        }

        let mut conn = self.open_migrated()?;
        let existing = UiSurfaceRepository::get_surface(&conn, surface_id)?.ok_or_else(|| {
            VibexError::validation(
                "ui_surface_not_found",
                format!("UI surface `{surface_id}` was not found"),
            )
        })?;
        if existing.session_id != *session_id {
            return Err(VibexError::validation(
                "ui_surface_session_mismatch",
                "UI surface does not belong to this session",
            ));
        }
        if !matches!(existing.mode, UiSurfaceMode::Html | UiSurfaceMode::McpApp) {
            return Err(VibexError::validation(
                "ui_surface_mode_mismatch",
                "cannot update a declarative spec UI surface with HTML content",
            ));
        }

        let canonical_title = title.map(canonicalize_ui_title).transpose()?;
        let canonical_subtitle = match subtitle {
            Some(inner) => Some(canonicalize_ui_subtitle(inner)?),
            None => None,
        };
        let next_fallback = fallback_markdown
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let html_artifact_id = self.store_ui_surface_blob("html", sandboxed_html.as_bytes())?;
        let (snapshot_artifact_id, snapshot_width, snapshot_height) = match snapshot_png {
            Some((png_bytes, w, h)) => {
                let id = self.store_ui_surface_blob("png", png_bytes)?;
                (Some(id), Some(w), Some(h))
            }
            None => (None, None, None),
        };
        let next_height = preferred_height_px
            .map(|h| h.clamp(UI_SURFACE_MIN_HTML_HEIGHT_PX, UI_SURFACE_MAX_HTML_HEIGHT_PX))
            .or_else(|| {
                existing
                    .html_meta
                    .as_ref()
                    .and_then(|m| m.preferred_height_px)
            })
            .unwrap_or(UI_SURFACE_DEFAULT_HTML_HEIGHT_PX);

        let existing_meta = existing.html_meta.clone().unwrap_or_default();
        let html_meta = UiHtmlSurfaceMeta {
            artifact_id: Some(html_artifact_id),
            snapshot_artifact_id,
            preferred_height_px: Some(next_height),
            snapshot_width,
            snapshot_height,
            ..existing_meta
        };

        let updated = UiSurfaceRepository::update_surface_revision(
            &mut conn,
            UiSurfaceRevisionUpdate {
                surface_id: surface_id.clone(),
                title: canonical_title,
                subtitle: canonical_subtitle,
                spec: None,
                html_meta: Some(html_meta),
                fallback_markdown: next_fallback,
                status,
            },
        )?;

        let item = self.append_timeline_item(
            &mut conn,
            session_id,
            TimelineSource::Agent,
            TimelinePayload::UiSurface(updated.to_payload()),
            None,
            None,
            TimelineRedactionState::None,
        )?;

        Ok((updated, item))
    }

    /// Loads the sandboxed HTML document for a Tier-2 UI surface on demand.
    pub fn read_ui_surface_html(
        &self,
        request: ReadUiSurfaceHtmlRequest,
    ) -> VibexResult<ReadUiSurfaceHtmlResponse> {
        let conn = self.open_migrated()?;
        let record =
            UiSurfaceRepository::get_surface(&conn, &request.surface_id)?.ok_or_else(|| {
                VibexError::validation(
                    "ui_surface_not_found",
                    format!("UI surface `{}` was not found", request.surface_id),
                )
            })?;
        if record.session_id != request.session_id {
            return Err(VibexError::validation(
                "ui_surface_session_mismatch",
                "UI surface does not belong to this session",
            ));
        }
        let html_meta = record.html_meta.as_ref().ok_or_else(|| {
            VibexError::validation(
                "ui_surface_not_html",
                "UI surface does not carry an HTML payload",
            )
        })?;
        let artifact_id = html_meta.artifact_id.as_deref().ok_or_else(|| {
            VibexError::validation(
                "ui_surface_html_unavailable",
                "UI surface HTML artifact is unavailable",
            )
        })?;
        let bytes = self.load_ui_surface_blob(artifact_id)?;
        let mut html = String::from_utf8(bytes).map_err(|err| {
            VibexError::storage(
                "ui_surface_html_utf8_invalid",
                format!("stored UI surface HTML is not valid UTF-8: {err}"),
            )
        })?;
        if let Some(dark_mode) = request.dark_mode {
            let target = if dark_mode {
                r#"data-vibex-theme="dark""#
            } else {
                r#"data-vibex-theme="light""#
            };
            html = html
                .replacen(r#"data-vibex-theme="light""#, target, 1)
                .replacen(r#"data-vibex-theme="dark""#, target, 1);
        }
        let csp = extract_meta_csp_content(&html)
            .unwrap_or_else(|| UI_SURFACE_STRICT_CSP_HEADER.to_string());
        Ok(ReadUiSurfaceHtmlResponse {
            surface_id: record.id,
            revision: record.revision,
            title: record.title,
            origin_label: record.origin_label,
            preferred_height_px: html_meta
                .preferred_height_px
                .unwrap_or(UI_SURFACE_DEFAULT_HTML_HEIGHT_PX),
            html,
            csp,
            fallback_markdown: record.fallback_markdown,
        })
    }

    /// Loads the PNG snapshot preview for a Tier-2 UI surface on demand.
    pub fn read_ui_surface_snapshot(
        &self,
        request: ReadUiSurfaceSnapshotRequest,
    ) -> VibexResult<ReadUiSurfaceSnapshotResponse> {
        let conn = self.open_migrated()?;
        let record =
            UiSurfaceRepository::get_surface(&conn, &request.surface_id)?.ok_or_else(|| {
                VibexError::validation(
                    "ui_surface_not_found",
                    format!("UI surface `{}` was not found", request.surface_id),
                )
            })?;
        if record.session_id != request.session_id {
            return Err(VibexError::validation(
                "ui_surface_session_mismatch",
                "UI surface does not belong to this session",
            ));
        }
        let html_meta = record.html_meta.as_ref().ok_or_else(|| {
            VibexError::validation(
                "ui_surface_not_html",
                "UI surface does not carry an HTML payload",
            )
        })?;
        let snapshot_id = html_meta.snapshot_artifact_id.as_deref().ok_or_else(|| {
            VibexError::validation(
                "ui_surface_snapshot_unavailable",
                "no PNG snapshot is available for this UI surface",
            )
        })?;
        let png_bytes = self.load_ui_surface_blob(snapshot_id)?;
        Ok(ReadUiSurfaceSnapshotResponse {
            surface_id: record.id,
            revision: record.revision,
            mime_type: "image/png".to_string(),
            width: html_meta.snapshot_width.unwrap_or(0),
            height: html_meta.snapshot_height.unwrap_or(0),
            png_base64: BASE64_STANDARD.encode(&png_bytes),
            fallback_markdown: record.fallback_markdown,
        })
    }

    /// Reads the raw PNG bytes for an HTML surface snapshot (used by local IM / runtime bridges).
    pub fn read_ui_surface_snapshot_bytes(
        &self,
        session_id: &VibexSessionId,
        surface_id: &UiSurfaceId,
    ) -> VibexResult<Option<Vec<u8>>> {
        let conn = self.open_migrated()?;
        let Some(record) = UiSurfaceRepository::get_surface(&conn, surface_id)? else {
            return Ok(None);
        };
        if record.session_id != *session_id {
            return Ok(None);
        }
        let Some(snapshot_id) = record
            .html_meta
            .as_ref()
            .and_then(|meta| meta.snapshot_artifact_id.as_deref())
        else {
            return Ok(None);
        };
        match self.load_ui_surface_blob(snapshot_id) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(_) => Ok(None),
        }
    }

    fn ui_surface_lock(&self, surface_id: &str) -> VibexResult<Arc<AsyncMutex<()>>> {
        let mut locks = self.ui_surface_locks.lock().map_err(|_| {
            VibexError::process(
                "agent_ui_surface_lock_poisoned",
                "Agent UI surface lock is unavailable",
            )
        })?;
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(surface_id).and_then(Weak::upgrade) {
            return Ok(lock);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(surface_id.to_string(), Arc::downgrade(&lock));
        Ok(lock)
    }
}

fn extract_meta_csp_content(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let needle = "http-equiv=\"content-security-policy\"";
    let start = lower.find(needle)?;
    let rest = &html[start + needle.len()..];
    let tag_end = rest.find('>')?;
    let tag_rest = &rest[..tag_end];
    let content_pos = tag_rest.to_ascii_lowercase().find("content=\"")?;
    let after_quote = &tag_rest[content_pos + "content=\"".len()..];
    let end_quote = after_quote.find('"')?;
    let value = after_quote[..end_quote].trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;
    use vibex_core::{
        AgentId, AgentSession, AgentSessionSafety, AgentSessionState, IntelligentUiMode,
        SubmitUiSurfaceRequest, UiInteractionMode, UiResolutionKind, UiSurfaceStatus,
        VibexSessionId, WorkspaceMode, unix_timestamp_ms,
    };
    use vibex_db::{SessionRepository, WorkspaceRepository};

    use super::AgentManager;

    fn setup_manager_with_session() -> (tempfile::TempDir, AgentManager, VibexSessionId) {
        let dir = tempfile::tempdir().unwrap();
        let workspace_root = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let manager = AgentManager::new(dir.path().join("ui-surface.db")).unwrap();
        let conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "ui surface test".to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("claude").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        let session_id = session.id.clone();
        SessionRepository::insert(&conn, &session).unwrap();
        (dir, manager, session_id)
    }

    fn sample_spec() -> serde_json::Value {
        json!({
            "version": 1,
            "root": {
                "id": "root",
                "type": "stack",
                "children": [
                    {
                        "id": "env",
                        "type": "select",
                        "state_key": "env",
                        "label": "Target Environment",
                        "required": true,
                        "options": [
                            { "value": "staging", "label": "Staging" },
                            { "value": "prod", "label": "Production" }
                        ]
                    },
                    {
                        "id": "deploy",
                        "type": "button",
                        "action_id": "deploy",
                        "label": "Deploy",
                        "kind": "primary",
                        "submit": true
                    }
                ]
            }
        })
    }

    #[tokio::test]
    async fn blocking_surface_lifecycle_update_cas_and_duplicate_guard() {
        let (_dir, manager, session_id) = setup_manager_with_session();

        // 1. Mode gating rejects rendering when Off.
        manager.set_intelligent_ui_mode(IntelligentUiMode::Off);
        let disabled = manager.render_ui_surface(
            &session_id,
            "Deploy",
            None,
            UiInteractionMode::Passive,
            &sample_spec(),
            None,
        );
        assert!(disabled.is_err());
        manager.set_intelligent_ui_mode(IntelligentUiMode::default());

        // 2. Blocking render creates revision 1 in Waiting status and returns waiter.
        let (record, _item, waiter) = manager
            .render_ui_surface_with_waiter(
                &session_id,
                "Choose Deploy Target",
                None,
                UiInteractionMode::Blocking,
                &sample_spec(),
                None,
                true,
            )
            .unwrap();
        assert_eq!(record.revision, 1);
        assert_eq!(record.status, UiSurfaceStatus::Waiting);
        let mut waiter = waiter.expect("blocking waiter registered");

        // 3. Updating increments revision to 2.
        let (updated, _) = manager
            .update_ui_surface(
                &session_id,
                &record.id,
                Some("Choose Deploy Target (Updated)"),
                None,
                None,
                None,
                None,
            )
            .unwrap();
        assert_eq!(updated.revision, 2);

        // 4. Stale revision submit is rejected.
        let mut values = BTreeMap::new();
        values.insert("env".to_string(), json!("staging"));
        let stale = manager
            .submit_ui_surface(SubmitUiSurfaceRequest {
                session_id: session_id.clone(),
                surface_id: record.id.clone(),
                revision: 1,
                action_id: Some("deploy".to_string()),
                label: Some("Deploy".to_string()),
                values: values.clone(),
                actor_device_id: None,
            })
            .await;
        assert!(stale.is_err());

        // 5. Matching revision submit succeeds and wakes waiter.
        let submitted = manager
            .submit_ui_surface(SubmitUiSurfaceRequest {
                session_id: session_id.clone(),
                surface_id: record.id.clone(),
                revision: 2,
                action_id: Some("deploy".to_string()),
                label: Some("Deploy".to_string()),
                values: values.clone(),
                actor_device_id: None,
            })
            .await
            .unwrap();
        assert!(matches!(
            submitted.payload,
            vibex_core::TimelinePayload::UiSurfaceAction(ref action)
                if action.action == UiResolutionKind::Submit
        ));
        let woken = waiter.try_recv().expect("waiter woken by submit");
        assert_eq!(woken.values.get("env"), Some(&json!("staging")));

        // 6. Second submit on already-settled surface is rejected.
        let duplicate = manager
            .submit_ui_surface(SubmitUiSurfaceRequest {
                session_id: session_id.clone(),
                surface_id: record.id.clone(),
                revision: 2,
                action_id: Some("deploy".to_string()),
                label: Some("Deploy".to_string()),
                values,
                actor_device_id: None,
            })
            .await;
        assert!(duplicate.is_err());
    }

    #[tokio::test]
    async fn auto_dismiss_wakes_waiting_surfaces_on_session() {
        let (_dir, manager, session_id) = setup_manager_with_session();
        let (record, _item, waiter) = manager
            .render_ui_surface_with_waiter(
                &session_id,
                "Quick Choice",
                None,
                UiInteractionMode::Blocking,
                &sample_spec(),
                None,
                true,
            )
            .unwrap();
        let mut waiter = waiter.expect("waiter registered");

        let dismissed = manager
            .dismiss_waiting_ui_surfaces_for_session(&session_id, "user sent new message")
            .unwrap();
        assert_eq!(dismissed.len(), 1);
        let woken = waiter.try_recv().expect("waiter woken by auto-dismiss");
        assert_eq!(woken.surface_id, record.id);
        assert_eq!(woken.action, UiResolutionKind::Dismiss);
    }

    #[test]
    fn html_surface_render_update_and_on_demand_reads() {
        use super::{
            BASE64_STANDARD, ReadUiSurfaceHtmlRequest, ReadUiSurfaceSnapshotRequest, UiSurfaceId,
            UiSurfaceMode,
        };
        use base64::Engine as _;

        let (_dir, manager, session_id) = setup_manager_with_session();
        manager.set_intelligent_ui_mode(IntelligentUiMode::Full);

        let fake_png = b"\x89PNG\r\n\x1a\nfake-png-bytes";
        let (record, _item) = manager
            .render_html_ui_surface(
                &session_id,
                UiSurfaceId::new(),
                "Latency Chart",
                Some("P50/P99 breakdown"),
                r#"<!doctype html><html data-vibex-theme="light"><body><h1>V1</h1></body></html>"#,
                "Latency P50=12ms, P99=48ms",
                Some(460),
                Some((fake_png, 800, 460)),
            )
            .unwrap();
        assert_eq!(record.mode, UiSurfaceMode::Html);
        assert_eq!(record.revision, 1);

        let html_resp = manager
            .read_ui_surface_html(ReadUiSurfaceHtmlRequest {
                session_id: session_id.clone(),
                surface_id: record.id.clone(),
                revision: None,
                dark_mode: Some(true),
            })
            .unwrap();
        assert_eq!(html_resp.revision, 1);
        assert!(html_resp.html.contains(r#"data-vibex-theme="dark""#));
        assert_eq!(html_resp.preferred_height_px, 460);
        assert!(html_resp.csp.contains("default-src 'none'"));

        let snap_resp = manager
            .read_ui_surface_snapshot(ReadUiSurfaceSnapshotRequest {
                session_id: session_id.clone(),
                surface_id: record.id.clone(),
                revision: None,
            })
            .unwrap();
        assert_eq!(snap_resp.width, 800);
        assert_eq!(snap_resp.height, 460);
        assert_eq!(
            BASE64_STANDARD.decode(&snap_resp.png_base64).unwrap(),
            fake_png
        );

        let (updated, _item2) = manager
            .update_html_ui_surface(
                &session_id,
                &record.id,
                Some("Latency Chart v2"),
                None,
                r#"<!doctype html><html data-vibex-theme="light"><body><h1>V2</h1></body></html>"#,
                Some("Latency P50=10ms, P99=41ms"),
                Some(520),
                Some((b"\x89PNG\r\n\x1a\nv2", 900, 520)),
                None,
            )
            .unwrap();
        assert_eq!(updated.revision, 2);

        let html_v2 = manager
            .read_ui_surface_html(ReadUiSurfaceHtmlRequest {
                session_id: session_id.clone(),
                surface_id: record.id.clone(),
                revision: None,
                dark_mode: Some(false),
            })
            .unwrap();
        assert_eq!(html_v2.revision, 2);
        assert!(html_v2.html.contains("V2"));
        assert_eq!(html_v2.preferred_height_px, 520);
    }
}
