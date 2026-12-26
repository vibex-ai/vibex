use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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

/// Maximum UI surface blob size read from disk (16 MiB).
const MAX_UI_SURFACE_BLOB_BYTES: usize = 16 * 1024 * 1024;

#[cfg(unix)]
const fn unix_o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(target_os = "android", target_arch = "riscv64"))]
    {
        0x0040_0000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )),
        not(all(target_os = "android", target_arch = "riscv64"))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}

static NEXT_UI_BLOB_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn ui_surface_blob_is_present(target: &Path, bytes: &[u8]) -> bool {
    std::fs::symlink_metadata(target)
        .is_ok_and(|meta| meta.file_type().is_file() && (bytes.is_empty() || meta.len() > 0))
}

fn create_unique_ui_blob_temp(
    target: &Path,
    artifact_id: &str,
) -> std::io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = NEXT_UI_BLOB_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = target.with_file_name(format!(".{artifact_id}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(err) = file.set_permissions(std::fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = std::fs::remove_file(&candidate);
                        return Err(err);
                    }
                }
                return Ok((candidate, file));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary UI surface blob for {}",
            target.display()
        ),
    ))
}

#[cfg(not(windows))]
fn rename_ui_blob_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
fn rename_ui_blob_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0u64;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if std::fs::symlink_metadata(to).is_ok_and(|meta| meta.is_dir()) {
                    return Err(err);
                }
                let retryable = matches!(
                    err.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) || err.raw_os_error() == Some(32);
                if !retryable || attempt >= 32 {
                    return Err(err);
                }
                if err.kind() == std::io::ErrorKind::AlreadyExists {
                    let _ = std::fs::remove_file(to);
                }
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(attempt.min(10)));
            }
        }
    }
}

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

        if interaction == UiInteractionMode::Blocking
            && let Err(err) = SessionRepository::update_state(
                &conn,
                &session.id,
                vibex_core::AgentSessionState::NeedsInput,
            )
        {
            if waiter.is_some() {
                self.clear_ui_surface_waiter(&surface_id);
            }
            return Err(err);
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
        struct WaiterCleanupGuard<'a> {
            manager: &'a AgentManager,
            surface_id: UiSurfaceId,
            active: bool,
        }

        impl Drop for WaiterCleanupGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    self.manager.clear_ui_surface_waiter(&self.surface_id);
                }
            }
        }

        let bounded = timeout_ms.clamp(
            MIN_UI_SURFACE_WAIT_TIMEOUT_MS,
            MAX_UI_SURFACE_WAIT_TIMEOUT_MS,
        );
        let mut guard = WaiterCleanupGuard {
            manager: self,
            surface_id: surface_id.clone(),
            active: true,
        };
        match timeout(Duration::from_millis(bounded), rx).await {
            Ok(Ok(action)) => {
                guard.active = false;
                Some(action)
            }
            Ok(Err(_)) => {
                guard.active = false;
                None
            }
            Err(_) => {
                // `guard` removes any remaining waiter entry on drop.
                None
            }
        }
    }

    fn wake_ui_surface_waiter(&self, action: &UiSurfaceActionPayload) -> bool {
        let sender = self
            .ui_surface_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&action.surface_id);
        match sender {
            Some(tx) => tx.send(action.clone()).is_ok(),
            None => false,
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
        let fallback_runtime_selection =
            AgentSessionRuntimeRepository::get_runtime_state(&conn, &request.session_id)?.and_then(
                |state| {
                    state
                        .desired_runtime_selection
                        .or(state.effective_runtime_selection)
                },
            );
        drop(conn);

        let delivered_to_waiter = self.wake_ui_surface_waiter(&action_payload);

        // Enqueue a structured follow-up user turn when no live blocking tool
        // waiter received the submission: passive surfaces always continue via
        // a follow-up turn, and blocking surfaces degrade to the same path if
        // the original tool call waiter timed out, disconnected, or was lost
        // across a restart.
        let should_enqueue_followup = existing.interaction == UiInteractionMode::Passive
            || (existing.interaction == UiInteractionMode::Blocking && !delivered_to_waiter);
        if should_enqueue_followup
            && let Some(desired_runtime) = fallback_runtime_selection
            && self
                .message_submission
                .get()
                .and_then(Weak::upgrade)
                .is_some()
            && let Err(err) = self.submit_message_in_background(SendAgentMessageRequest {
                session_id: request.session_id.clone(),
                message_idempotency_key: format!("ui_action_{}_{}", record.id, item.sequence),
                desired_runtime,
                text: format_ui_surface_followup_text(&existing.title, &action_payload),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: Some(CorrelationId::new()),
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: MessageProvenance::human_input(),
            })
        {
            tracing::warn!(
                target: "vibex_agent",
                session_id = %request.session_id,
                surface_id = %record.id,
                error_code = %err.code,
                error = %err.message,
                "failed to enqueue background follow-up message for UI surface submission"
            );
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

        let _ = self.wake_ui_surface_waiter(&action_payload);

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
            let _ = self.wake_ui_surface_waiter(action);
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
        if ext.is_empty() || ext.len() > 16 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(VibexError::validation(
                "ui_surface_invalid_blob_extension",
                "UI surface blob extension must be 1-16 ASCII alphanumeric characters",
            ));
        }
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
        if !ui_surface_blob_is_present(&target, bytes) {
            let (tmp, mut file) =
                create_unique_ui_blob_temp(&target, &artifact_id).map_err(|err| {
                    VibexError::storage(
                        "ui_surface_blob_write_failed",
                        format!("failed to create temporary ui-surface artifact: {err}"),
                    )
                })?;
            let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
            drop(file);
            if let Err(err) = write_result {
                let _ = std::fs::remove_file(&tmp);
                return Err(VibexError::storage(
                    "ui_surface_blob_write_failed",
                    format!("failed to write ui-surface artifact: {err}"),
                ));
            }
            if let Err(err) = rename_ui_blob_replacing(&tmp, &target) {
                let _ = std::fs::remove_file(&tmp);
                if !ui_surface_blob_is_present(&target, bytes) {
                    return Err(VibexError::storage(
                        "ui_surface_blob_commit_failed",
                        format!("failed to commit ui-surface artifact: {err}"),
                    ));
                }
            }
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
        let read_err = |detail: String| {
            VibexError::storage(
                "ui_surface_artifact_missing",
                format!("failed to read UI surface artifact `{artifact_id}`: {detail}"),
            )
        };
        let lstat = std::fs::symlink_metadata(&path).map_err(|err| read_err(err.to_string()))?;
        if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
            return Err(read_err(
                "refusing symlink or non-regular artifact".to_string(),
            ));
        }
        if lstat.len() > MAX_UI_SURFACE_BLOB_BYTES as u64 {
            return Err(read_err(format!(
                "artifact exceeds {MAX_UI_SURFACE_BLOB_BYTES}-byte limit"
            )));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(unix_o_nofollow_flag());
        }
        let file = options
            .open(&path)
            .map_err(|err| read_err(err.to_string()))?;
        let fstat = file.metadata().map_err(|err| read_err(err.to_string()))?;
        if !fstat.file_type().is_file() {
            return Err(read_err("refusing non-regular artifact".to_string()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if lstat.dev() != fstat.dev() || lstat.ino() != fstat.ino() {
                return Err(read_err("artifact changed while opening".to_string()));
            }
        }
        if fstat.len() > MAX_UI_SURFACE_BLOB_BYTES as u64 {
            return Err(read_err(format!(
                "artifact exceeds {MAX_UI_SURFACE_BLOB_BYTES}-byte limit"
            )));
        }
        let cap = usize::try_from(fstat.len())
            .unwrap_or(0)
            .min(MAX_UI_SURFACE_BLOB_BYTES);
        let mut bytes = Vec::with_capacity(cap);
        file.take((MAX_UI_SURFACE_BLOB_BYTES as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|err| read_err(err.to_string()))?;
        if bytes.len() > MAX_UI_SURFACE_BLOB_BYTES {
            return Err(read_err(format!(
                "artifact exceeds {MAX_UI_SURFACE_BLOB_BYTES}-byte limit"
            )));
        }
        Ok(bytes)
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
        let mut locks = self
            .ui_surface_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(surface_id).and_then(Weak::upgrade) {
            return Ok(lock);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(surface_id.to_string(), Arc::downgrade(&lock));
        Ok(lock)
    }
}

fn format_ui_surface_followup_text(title: &str, action: &UiSurfaceActionPayload) -> String {
    let mut text = format!("[UI Action: {title}] {}", action.summary);
    if let Some(action_id) = action
        .action_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        text.push_str("\nactionId: ");
        text.push_str(action_id);
    }
    if !action.values.is_empty()
        && let Ok(values_json) = serde_json::to_string(&action.values)
    {
        text.push_str("\nvalues: ");
        text.push_str(&values_json);
    }
    text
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
    use std::sync::Arc;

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

    struct FallbackTestFixture {
        _dir: tempfile::TempDir,
        manager: Arc<AgentManager>,
        _dispatcher: Arc<dyn crate::MessageDispatchExecutor>,
        _coordinator: Arc<crate::MessageSubmissionCoordinator>,
        session_id: VibexSessionId,
        dispatched: Arc<std::sync::Mutex<Vec<vibex_core::SendAgentMessageRequest>>>,
        dispatched_notify: Arc<tokio::sync::Notify>,
    }

    fn setup_manager_with_background_submission() -> FallbackTestFixture {
        use std::sync::Mutex;

        use async_trait::async_trait;
        use vibex_core::{
            AcpAdapterId, AgentSessionRuntimeSelectionState, BindingState, MessageSubmissionId,
            NativeStateHomeId, ProviderKind, ProviderProfileId, RuntimeBinding, RuntimeBindingId,
            SendAgentMessageRequest, SessionRuntimeConfigState, SessionRuntimeSelection,
            SessionRuntimeSelectionStatus, SetDesiredAgentSessionRuntimeRequest,
            SwitchAgentSessionRuntimeResponse, TimelineItem, TimelinePayload,
            TimelineRedactionState, TimelineSource, TransportKind, UserMessagePayload, VibexResult,
        };
        use vibex_db::{AgentSessionRuntimeRepository, TimelineRepository};

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("ui-surface-fallback.db");
        let workspace_root = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let mut conn = manager.open_migrated().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let agent_id = AgentId::parse("claude").unwrap();
        let adapter_id = AcpAdapterId::parse("claude-acp").unwrap();
        let provider_profile_id =
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "ui surface fallback test".to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: agent_id.clone(),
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

        let selection =
            SessionRuntimeSelection::provider(agent_id.clone(), provider_profile_id, "test-model");
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: session_id.clone(),
            agent_id,
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id,
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "claude-acp@1".to_string(),
            native_session_id: Some("native-ui-surface".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "ui-surface-fallback-test".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        drop(conn);

        struct StaticRuntimeSelection {
            selection: SessionRuntimeSelection,
            binding_id: RuntimeBindingId,
        }

        #[async_trait]
        impl crate::MessageRuntimeSelection for StaticRuntimeSelection {
            fn get_selection_state(
                &self,
                _session_id: &VibexSessionId,
            ) -> VibexResult<AgentSessionRuntimeSelectionState> {
                Ok(AgentSessionRuntimeSelectionState {
                    desired: self.selection.clone(),
                    effective: self.selection.clone(),
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: Some(self.binding_id.clone()),
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                })
            }

            async fn resolve_desired_runtime(
                &self,
                _session_id: &VibexSessionId,
                desired: &SessionRuntimeSelection,
            ) -> VibexResult<SessionRuntimeSelection> {
                Ok(desired.clone())
            }

            async fn set_desired_runtime(
                &self,
                _request: SetDesiredAgentSessionRuntimeRequest,
            ) -> VibexResult<AgentSessionRuntimeSelectionState> {
                unreachable!("runtime already ready")
            }

            async fn force_fresh_runtime(
                &self,
                _session_id: &VibexSessionId,
                _idempotency_key: String,
                _target: SessionRuntimeSelection,
            ) -> VibexResult<SwitchAgentSessionRuntimeResponse> {
                unreachable!("runtime already ready")
            }

            async fn initialize_session_runtime(
                &self,
                _session_id: &VibexSessionId,
                _desired: SessionRuntimeSelection,
            ) -> VibexResult<()> {
                Ok(())
            }
        }

        struct CapturingDispatcher {
            db_path: std::path::PathBuf,
            dispatched: Arc<Mutex<Vec<SendAgentMessageRequest>>>,
            dispatched_notify: Arc<tokio::sync::Notify>,
        }

        #[async_trait]
        impl crate::MessageDispatchExecutor for CapturingDispatcher {
            async fn dispatch_message(
                &self,
                _submission_id: MessageSubmissionId,
                request: SendAgentMessageRequest,
            ) -> VibexResult<Vec<TimelineItem>> {
                let mut conn = vibex_db::open_database(&self.db_path)?;
                let user = TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: request.text.clone(),
                        attachments: request.attachments.clone(),
                        mentions: request.mentions.clone(),
                        delivery: request.delivery,
                        provenance: request.provenance.clone(),
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                self.dispatched.lock().unwrap().push(request);
                self.dispatched_notify.notify_waiters();
                Ok(vec![user])
            }
        }

        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let dispatched_notify = Arc::new(tokio::sync::Notify::new());
        let runtime_selection: Arc<dyn crate::MessageRuntimeSelection> =
            Arc::new(StaticRuntimeSelection {
                selection,
                binding_id: binding.binding_id,
            });
        let dispatcher: Arc<dyn crate::MessageDispatchExecutor> = Arc::new(CapturingDispatcher {
            db_path: db_path.clone(),
            dispatched: dispatched.clone(),
            dispatched_notify: dispatched_notify.clone(),
        });
        let coordinator = Arc::new(
            crate::MessageSubmissionCoordinator::new(
                &db_path,
                runtime_selection,
                Arc::downgrade(&dispatcher),
                crate::MessageSubmissionCoordinatorConfig {
                    poll_interval: std::time::Duration::from_millis(5),
                    fallback_poll_interval: std::time::Duration::from_millis(5),
                },
            )
            .unwrap(),
        );
        manager
            .install_message_submission_coordinator(&coordinator)
            .unwrap();

        FallbackTestFixture {
            _dir: dir,
            manager,
            _dispatcher: dispatcher,
            _coordinator: coordinator,
            session_id,
            dispatched,
            dispatched_notify,
        }
    }

    fn multi_field_spec() -> serde_json::Value {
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
                        "label": "Environment",
                        "required": true,
                        "options": [
                            { "value": "staging", "label": "Staging" },
                            { "value": "prod", "label": "Production" }
                        ]
                    },
                    {
                        "id": "region",
                        "type": "text_input",
                        "state_key": "region",
                        "label": "Region",
                        "required": true
                    },
                    {
                        "id": "replicas",
                        "type": "number_input",
                        "state_key": "replicas",
                        "label": "Replicas",
                        "required": true
                    },
                    {
                        "id": "canary",
                        "type": "switch",
                        "state_key": "canary",
                        "label": "Canary"
                    },
                    {
                        "id": "notes",
                        "type": "text_input",
                        "state_key": "notes",
                        "label": "Notes"
                    },
                    {
                        "id": "confirm",
                        "type": "button",
                        "action_id": "confirm_deploy",
                        "label": "Confirm Deploy",
                        "kind": "primary",
                        "submit": true
                    }
                ]
            }
        })
    }

    async fn wait_for_dispatched_count(
        dispatched: &std::sync::Mutex<Vec<vibex_core::SendAgentMessageRequest>>,
        notify: &tokio::sync::Notify,
        expected: usize,
    ) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if dispatched.lock().unwrap().len() >= expected {
                return;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for {expected} background message(s); got {}",
                dispatched.lock().unwrap().len()
            );
            let _ = tokio::time::timeout(remaining, notify.notified()).await;
        }
    }

    #[tokio::test]
    async fn blocking_surface_live_waiter_delivers_without_duplicate_background_message() {
        let fixture = setup_manager_with_background_submission();
        let (record, _item, waiter) = fixture
            .manager
            .render_ui_surface_with_waiter(
                &fixture.session_id,
                "Deploy Approval",
                None,
                UiInteractionMode::Blocking,
                &sample_spec(),
                None,
                true,
            )
            .unwrap();
        let mut rx = waiter.expect("blocking waiter registered");

        let mut values = BTreeMap::new();
        values.insert("env".to_string(), json!("staging"));
        fixture
            .manager
            .submit_ui_surface(SubmitUiSurfaceRequest {
                session_id: fixture.session_id.clone(),
                surface_id: record.id.clone(),
                revision: 1,
                action_id: Some("deploy".to_string()),
                label: Some("Deploy".to_string()),
                values,
                actor_device_id: None,
            })
            .await
            .unwrap();

        let woken = rx.try_recv().expect("live waiter should receive action");
        assert_eq!(woken.surface_id, record.id);
        assert_eq!(woken.values.get("env"), Some(&json!("staging")));

        // Give the coordinator a chance to run if anything had been enqueued.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            fixture.dispatched.lock().unwrap().is_empty(),
            "live blocking waiter must not trigger a duplicate background message"
        );
    }

    #[tokio::test]
    async fn blocking_surface_dropped_receiver_falls_back_to_background_message() {
        let fixture = setup_manager_with_background_submission();
        let (record, _item, waiter) = fixture
            .manager
            .render_ui_surface_with_waiter(
                &fixture.session_id,
                "Deploy Approval",
                None,
                UiInteractionMode::Blocking,
                &sample_spec(),
                None,
                true,
            )
            .unwrap();
        let rx = waiter.expect("blocking waiter registered");
        // Simulate MCP client hard timeout / disconnect closing the receiver.
        drop(rx);

        let mut values = BTreeMap::new();
        values.insert("env".to_string(), json!("prod"));
        fixture
            .manager
            .submit_ui_surface(SubmitUiSurfaceRequest {
                session_id: fixture.session_id.clone(),
                surface_id: record.id.clone(),
                revision: 1,
                action_id: Some("deploy".to_string()),
                label: Some("Deploy".to_string()),
                values,
                actor_device_id: None,
            })
            .await
            .unwrap();

        wait_for_dispatched_count(&fixture.dispatched, &fixture.dispatched_notify, 1).await;
        let dispatched = fixture.dispatched.lock().unwrap();
        assert_eq!(dispatched.len(), 1);
        assert_eq!(
            dispatched[0].provenance,
            vibex_core::MessageProvenance::HumanInput
        );
        assert!(
            dispatched[0]
                .text
                .starts_with("[UI Action: Deploy Approval]")
        );
        assert!(dispatched[0].text.contains("actionId: deploy"));
        assert!(dispatched[0].text.contains(r#"values: {"env":"prod"}"#));
        assert!(
            !fixture
                .manager
                .ui_surface_waiters
                .lock()
                .unwrap()
                .contains_key(&record.id)
        );
    }

    #[tokio::test]
    async fn blocking_surface_missing_waiter_falls_back_to_background_message() {
        let fixture = setup_manager_with_background_submission();
        // No waiter registered simulates a process restart between render and submit.
        let (record, _item) = fixture
            .manager
            .render_ui_surface(
                &fixture.session_id,
                "Post-Restart Confirmation",
                None,
                UiInteractionMode::Blocking,
                &sample_spec(),
                None,
            )
            .unwrap();

        let mut values = BTreeMap::new();
        values.insert("env".to_string(), json!("staging"));
        fixture
            .manager
            .submit_ui_surface(SubmitUiSurfaceRequest {
                session_id: fixture.session_id.clone(),
                surface_id: record.id.clone(),
                revision: 1,
                action_id: Some("deploy".to_string()),
                label: Some("Deploy".to_string()),
                values,
                actor_device_id: None,
            })
            .await
            .unwrap();

        wait_for_dispatched_count(&fixture.dispatched, &fixture.dispatched_notify, 1).await;
        let dispatched = fixture.dispatched.lock().unwrap();
        assert_eq!(dispatched.len(), 1);
        assert_eq!(
            dispatched[0].provenance,
            vibex_core::MessageProvenance::HumanInput
        );
        assert!(
            dispatched[0]
                .text
                .starts_with("[UI Action: Post-Restart Confirmation]")
        );
        assert!(dispatched[0].text.contains(r#"values: {"env":"staging"}"#));
    }

    #[tokio::test]
    async fn wait_ui_surface_drop_cleans_up_waiter_and_allows_background_fallback() {
        let fixture = setup_manager_with_background_submission();
        let (record, _item, waiter) = fixture
            .manager
            .render_ui_surface_with_waiter(
                &fixture.session_id,
                "Cancellable Form",
                None,
                UiInteractionMode::Blocking,
                &sample_spec(),
                None,
                true,
            )
            .unwrap();
        let rx = waiter.expect("blocking waiter registered");
        assert!(
            fixture
                .manager
                .ui_surface_waiters
                .lock()
                .unwrap()
                .contains_key(&record.id)
        );

        // Cancel the waiting future before timeout (simulating MCP client disconnect).
        let cancelled = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            fixture.manager.wait_ui_surface(&record.id, 60_000, rx),
        )
        .await;
        assert!(
            cancelled.is_err(),
            "outer timeout should cancel wait_ui_surface"
        );
        assert!(
            !fixture
                .manager
                .ui_surface_waiters
                .lock()
                .unwrap()
                .contains_key(&record.id),
            "dropping wait_ui_surface must remove stale entry from ui_surface_waiters"
        );

        // Subsequent user submit must automatically fall back to background follow-up.
        let mut values = BTreeMap::new();
        values.insert("env".to_string(), json!("prod"));
        fixture
            .manager
            .submit_ui_surface(SubmitUiSurfaceRequest {
                session_id: fixture.session_id.clone(),
                surface_id: record.id.clone(),
                revision: 1,
                action_id: Some("deploy".to_string()),
                label: Some("Deploy".to_string()),
                values,
                actor_device_id: None,
            })
            .await
            .unwrap();

        wait_for_dispatched_count(&fixture.dispatched, &fixture.dispatched_notify, 1).await;
        let dispatched = fixture.dispatched.lock().unwrap();
        assert_eq!(dispatched.len(), 1);
        assert_eq!(
            dispatched[0].provenance,
            vibex_core::MessageProvenance::HumanInput
        );
    }

    #[tokio::test]
    async fn background_followup_preserves_more_than_three_fields_while_keeping_concise_summary() {
        let fixture = setup_manager_with_background_submission();
        let (record, _item, waiter) = fixture
            .manager
            .render_ui_surface_with_waiter(
                &fixture.session_id,
                "Release Parameters",
                None,
                UiInteractionMode::Blocking,
                &multi_field_spec(),
                None,
                true,
            )
            .unwrap();
        drop(waiter);

        let mut values = BTreeMap::new();
        values.insert("env".to_string(), json!("prod"));
        values.insert("region".to_string(), json!("us-east-1"));
        values.insert("replicas".to_string(), json!(4));
        values.insert("canary".to_string(), json!(true));
        values.insert("notes".to_string(), json!("rollout after freeze"));

        let timeline_item = fixture
            .manager
            .submit_ui_surface(SubmitUiSurfaceRequest {
                session_id: fixture.session_id.clone(),
                surface_id: record.id.clone(),
                revision: 1,
                action_id: Some("confirm_deploy".to_string()),
                label: Some("Confirm Deploy".to_string()),
                values: values.clone(),
                actor_device_id: None,
            })
            .await
            .unwrap();

        // Timeline summary remains concise (+2 more for 5 fields).
        let timeline_summary = match timeline_item.payload {
            vibex_core::TimelinePayload::UiSurfaceAction(action) => action.summary,
            other => panic!("expected UiSurfaceAction timeline item, got {other:?}"),
        };
        assert!(
            timeline_summary.contains("+2 more"),
            "timeline summary should stay concise, got: {timeline_summary}"
        );

        // Background follow-up carries every single field in full JSON without truncation.
        wait_for_dispatched_count(&fixture.dispatched, &fixture.dispatched_notify, 1).await;
        let dispatched = fixture.dispatched.lock().unwrap();
        assert_eq!(dispatched.len(), 1);
        assert_eq!(
            dispatched[0].provenance,
            vibex_core::MessageProvenance::HumanInput
        );
        let text = &dispatched[0].text;
        assert!(text.starts_with(&format!(
            "[UI Action: Release Parameters] {timeline_summary}"
        )));
        assert!(text.contains("\nactionId: confirm_deploy"));
        let values_line = text
            .lines()
            .find_map(|line| line.strip_prefix("values: "))
            .expect("background follow-up must include full values JSON line");
        let parsed: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(values_line).expect("values payload must be valid JSON");
        assert_eq!(parsed, values);
    }

    #[test]
    fn store_ui_surface_blob_rejects_invalid_extensions() {
        let (_dir, manager, _session_id) = setup_manager_with_session();
        let payload = b"\x89PNG\r\n\x1a\nvalid-bytes";

        for invalid in [
            "",
            "../png",
            "png/evil",
            "a.b",
            ".png",
            "png\\evil",
            "0123456789abcdef0",
        ] {
            let err = manager
                .store_ui_surface_blob(invalid, payload)
                .expect_err(&format!("expected extension `{invalid}` to be rejected"));
            assert_eq!(
                err.code, "ui_surface_invalid_blob_extension",
                "unexpected error code for extension `{invalid}`"
            );
        }

        assert!(
            !manager.ui_surface_blob_dir().exists(),
            "rejected extensions must not create blob directory or files"
        );
    }

    #[test]
    fn store_ui_surface_blob_concurrent_identical_writes_never_collide() {
        use std::sync::Barrier;

        let (_dir, manager, _session_id) = setup_manager_with_session();
        let manager = Arc::new(manager);
        let thread_count = 16usize;
        let rounds = 4usize;

        for round in 0..rounds {
            let mut raw = b"\x89PNG\r\n\x1a\nconcurrent-ui-surface-payload-round-".to_vec();
            raw.extend_from_slice(round.to_string().as_bytes());
            let payload = Arc::new(raw);
            let barrier = Arc::new(Barrier::new(thread_count));
            let mut handles = Vec::with_capacity(thread_count);

            for _ in 0..thread_count {
                let manager = Arc::clone(&manager);
                let payload = Arc::clone(&payload);
                let barrier = Arc::clone(&barrier);
                handles.push(std::thread::spawn(move || {
                    barrier.wait();
                    manager.store_ui_surface_blob("png", &payload)
                }));
            }

            let mut artifact_ids = Vec::with_capacity(thread_count);
            for handle in handles {
                let id = handle
                    .join()
                    .expect("worker thread panicked")
                    .expect("concurrent store_ui_surface_blob should succeed");
                artifact_ids.push(id);
            }

            let expected_id = &artifact_ids[0];
            assert!(
                artifact_ids.iter().all(|id| id == expected_id),
                "all concurrent writers must return the identical content-addressed artifact_id"
            );
            let loaded = manager
                .load_ui_surface_blob(expected_id)
                .expect("stored blob should round-trip through load_ui_surface_blob");
            assert_eq!(loaded.as_slice(), payload.as_slice());
        }

        let entries: Vec<String> = std::fs::read_dir(manager.ui_surface_blob_dir())
            .expect("blob dir should exist")
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !entries
                .iter()
                .any(|name| name.contains(".tmp-") || name.starts_with('.')),
            "no temporary files may remain in ui_surface_blob_dir: {entries:?}"
        );
        assert_eq!(
            entries.len(),
            rounds,
            "expected exactly one committed blob per distinct payload: {entries:?}"
        );
    }

    #[test]
    fn store_ui_surface_blob_cleans_up_temp_file_on_rename_error() {
        use sha2::{Digest, Sha256};

        let (_dir, manager, _session_id) = setup_manager_with_session();
        let payload = b"\x89PNG\r\n\x1a\nrename-failure-payload";
        let digest = Sha256::digest(payload);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let blocking_dir = manager.ui_surface_blob_dir().join(format!("{hex}.png"));
        std::fs::create_dir_all(&blocking_dir).unwrap();

        let err = manager
            .store_ui_surface_blob("png", payload)
            .expect_err("renaming blob over an existing directory must fail");
        assert_eq!(err.code, "ui_surface_blob_commit_failed");

        let leftover_temps: Vec<String> = std::fs::read_dir(manager.ui_surface_blob_dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| {
                name.contains(".tmp-") || name.contains(".tmp.") || name.starts_with('.')
            })
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "failed rename must clean up temp files: {leftover_temps:?}"
        );
    }

    #[test]
    fn store_ui_surface_blob_repairs_zero_byte_file_enforces_0600_and_avoids_symlink_traversal() {
        use sha2::{Digest, Sha256};

        #[cfg_attr(not(unix), allow(unused_variables))]
        let (dir, manager, _session_id) = setup_manager_with_session();
        let payload = b"\x89PNG\r\n\x1a\nrepaired-ui-surface-payload";
        let digest = Sha256::digest(payload);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let artifact_id = format!("{hex}.png");
        let blob_dir = manager.ui_surface_blob_dir();
        let target = blob_dir.join(&artifact_id);

        // Pre-populate a 0-byte truncated artifact (simulating a prior crash).
        std::fs::create_dir_all(&blob_dir).unwrap();
        std::fs::write(&target, b"").unwrap();
        assert_eq!(std::fs::metadata(&target).unwrap().len(), 0);

        let stored_id = manager
            .store_ui_surface_blob("png", payload)
            .expect("0-byte truncated artifact must be repaired");
        assert_eq!(stored_id, artifact_id);
        assert_eq!(
            manager.load_ui_surface_blob(&stored_id).unwrap().as_slice(),
            payload
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "stored UI surface blob must have 0600 mode");
        }

        // Symlink at target path is replaced atomically without modifying the symlink target.
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            let sentinel = dir.path().join("sentinel-blob.png");
            std::fs::write(&sentinel, b"sentinel-untouched").unwrap();
            std::fs::remove_file(&target).unwrap();
            symlink(&sentinel, &target).unwrap();

            let stored_id = manager
                .store_ui_surface_blob("png", payload)
                .expect("symlinked artifact path must be atomically replaced");
            assert_eq!(stored_id, artifact_id);
            assert_eq!(
                std::fs::read(&sentinel).unwrap().as_slice(),
                b"sentinel-untouched"
            );
            let meta = std::fs::symlink_metadata(&target).unwrap();
            assert!(meta.file_type().is_file() && !meta.file_type().is_symlink());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            assert_eq!(
                manager.load_ui_surface_blob(&stored_id).unwrap().as_slice(),
                payload
            );
        }

        let leftover_temps: Vec<String> = std::fs::read_dir(&blob_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| {
                name.contains(".tmp-") || name.contains(".tmp.") || name.starts_with('.')
            })
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "no temporary files may remain in ui_surface_blob_dir: {leftover_temps:?}"
        );
    }

    #[test]
    fn load_ui_surface_blob_rejects_symlinks_directories_and_oversized_files() {
        #[cfg_attr(not(unix), allow(unused_variables))]
        let (dir, manager, _session_id) = setup_manager_with_session();
        let blob_dir = manager.ui_surface_blob_dir();
        std::fs::create_dir_all(&blob_dir).unwrap();

        // Directory is rejected.
        let dir_artifact = "dir-blob.html";
        std::fs::create_dir(blob_dir.join(dir_artifact)).unwrap();
        let dir_err = manager.load_ui_surface_blob(dir_artifact).unwrap_err();
        assert_eq!(dir_err.code, "ui_surface_artifact_missing");

        // Oversized (> 16 MiB) sparse regular file is rejected.
        let huge_artifact = "huge-blob.html";
        let huge_file = std::fs::File::create(blob_dir.join(huge_artifact)).unwrap();
        huge_file
            .set_len((super::MAX_UI_SURFACE_BLOB_BYTES as u64) + 1)
            .unwrap();
        drop(huge_file);
        let huge_err = manager.load_ui_surface_blob(huge_artifact).unwrap_err();
        assert_eq!(huge_err.code, "ui_surface_artifact_missing");

        // Symlink to an external regular file is rejected.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let secret = dir.path().join("outside.html");
            std::fs::write(&secret, b"<h1>secret</h1>").unwrap();
            let link_artifact = "link-blob.html";
            symlink(&secret, blob_dir.join(link_artifact)).unwrap();
            let link_err = manager.load_ui_surface_blob(link_artifact).unwrap_err();
            assert_eq!(link_err.code, "ui_surface_artifact_missing");
        }
    }

    #[test]
    fn ui_surface_lock_recovers_from_poisoned_mutex() {
        let (_dir, manager, _session_id) = setup_manager_with_session();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = manager.ui_surface_locks.lock().unwrap();
            panic!("simulate panic while holding ui_surface_locks");
        }));
        assert!(manager.ui_surface_locks.is_poisoned());

        let first = manager
            .ui_surface_lock("surface-recovered")
            .expect("ui_surface_lock must recover poisoned mutex");
        let second = manager
            .ui_surface_lock("surface-recovered")
            .expect("second ui_surface_lock lookup must reuse recovered entry");
        assert!(Arc::ptr_eq(&first, &second));
    }
}
