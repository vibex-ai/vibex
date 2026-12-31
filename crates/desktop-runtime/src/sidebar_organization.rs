//! Bridge between the remote service and the running Desktop shell for the
//! sidebar tree.
//!
//! The sidebar organization lives in the Desktop's UI state, which the shell
//! holds in memory and persists on its own schedule. Serving compact clients
//! from the file behind the shell's back would let the two writers clobber each
//! other, so requests are forwarded to the shell instead: it answers from the
//! same state it renders, and applies changes exactly as a local drag would.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use sha2::{Digest as _, Sha256};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use vibex_core::{
    AgentAuthContextId, AgentSessionState, FetchTimelineRequest, GroupPresentationCommand,
    GroupPresentationReply, HumanAgentMessageRequest, MessageAttachment, MessageProvenance,
    ProjectRecord, RemoteSidebarItemKind, RemoteSidebarOrganizationMutation,
    RemoteSidebarOrganizationSnapshot, RequestId, SendAgentMessageRequest, SessionGroupId,
    SessionRuntimeSelection, SteerAgentMessageRequest, SteerMessageOutcome, TimelinePayload,
    UserMessageDelivery, VibexError, VibexResult, VibexSessionId, VibexUsePresentationCapability,
    VibexUseUnavailableReason, WorkspaceRecord, latest_timeline_turn_ended_normally,
    unix_timestamp_ms,
};
use vibex_desktop_model::{
    ComposerQueueEntry, SidebarMutationOutcome, SidebarOrganizationView, UiStateStore,
};
use vibex_remote::{RemoteGateway, RemoteSidebarOrganizationSource};

use crate::events::DesktopEvent;
use crate::vibex_use::VibexUseService;

/// How long a compact client waits for the Desktop shell to answer before the
/// request is reported as unavailable. The shell answers on its next frame, so
/// exceeding this means it is wedged rather than busy.
const SHELL_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);

type Reply = oneshot::Sender<VibexResult<RemoteSidebarOrganizationSnapshot>>;

/// A request forwarded to the Desktop shell. The shell owns the reply channel
/// and must answer, including on rejection, so callers never hang.
pub enum SidebarOrganizationRequest {
    Snapshot {
        reply: Reply,
    },
    Mutate {
        mutation: Box<RemoteSidebarOrganizationMutation>,
        expected_revision: Option<u64>,
        reply: Reply,
    },
}

impl SidebarOrganizationRequest {
    /// Answers the request. Dropping the reply channel instead is also safe —
    /// the caller then reports the shell as unavailable.
    pub fn respond(self, outcome: VibexResult<RemoteSidebarOrganizationSnapshot>) {
        let reply = match self {
            Self::Snapshot { reply } => reply,
            Self::Mutate { reply, .. } => reply,
        };
        let _ = reply.send(outcome);
    }
}

#[derive(Default)]
pub struct SidebarOrganizationBridge {
    sender: Mutex<Option<mpsc::UnboundedSender<SidebarOrganizationRequest>>>,
    ui_state_path: Option<PathBuf>,
    db_pool: Option<vibex_db::DbConnectionPool>,
}

fn shell_unavailable() -> VibexError {
    VibexError::capability(
        "remote_sidebar_organization_shell_unavailable",
        "the desktop shell is not answering, so its sidebar layout is unavailable",
    )
}

fn sidebar_state_error(error: vibex_desktop_model::UiStateError) -> VibexError {
    VibexError::storage("sidebar_organization_unreadable", error.to_string())
}

fn complete_workspace_order(
    view: &mut SidebarOrganizationView,
    workspaces: &[(ProjectRecord, WorkspaceRecord)],
) {
    for (project, workspace) in workspaces {
        let order = view
            .workspace_order
            .entry(project.id.as_str().to_string())
            .or_default();
        if !order.iter().any(|id| id == workspace.id.as_str()) {
            order.push(workspace.id.as_str().to_string());
        }
    }
}

#[derive(Default)]
struct HeadlessQueueState {
    manual_initialized: bool,
    manual_session_ids: BTreeSet<String>,
    paused_session_ids: BTreeSet<String>,
    unread_session_ids: BTreeSet<String>,
    completion_watermarks: BTreeMap<String, i64>,
    in_flight_sessions: BTreeSet<String>,
    steering_dispatches: BTreeMap<String, u64>,
    interrupting_for_steer: BTreeSet<String>,
}

fn session_display_state_suppresses_unread(state: AgentSessionState) -> bool {
    matches!(
        state,
        AgentSessionState::Running
            | AgentSessionState::Initializing
            | AgentSessionState::NeedsInput
            | AgentSessionState::Error
    )
}

impl HeadlessQueueState {
    fn sync_from_loaded(
        &mut self,
        state: &vibex_desktop_model::DesktopUiStateV1,
        view: &mut SidebarOrganizationView,
    ) {
        if !self.manual_initialized {
            self.manual_session_ids = view.manual_queue_session_ids.clone();
            self.manual_initialized = true;
        }
        let queued_sessions: BTreeSet<&str> = state
            .composer
            .queue
            .iter()
            .map(|entry| entry.session_id.as_str())
            .collect();
        self.paused_session_ids
            .retain(|session_id| queued_sessions.contains(session_id.as_str()));
        view.manual_queue_session_ids = self.manual_session_ids.clone();
        view.paused_queue_session_ids = self.paused_session_ids.clone();
        view.unread_session_ids = self.unread_session_ids.clone();
        view.refresh_revision();
    }

    fn apply_view_flags(&mut self, view: &SidebarOrganizationView) {
        self.manual_initialized = true;
        self.manual_session_ids = view.manual_queue_session_ids.clone();
        self.paused_session_ids = view.paused_queue_session_ids.clone();
        self.unread_session_ids = view.unread_session_ids.clone();
    }

    fn clear_empty_pause(&mut self, queue: &[ComposerQueueEntry], session_id: &str) {
        if !queue.iter().any(|entry| entry.session_id == session_id) {
            self.paused_session_ids.remove(session_id);
        }
    }
}

enum HeadlessQueueAction {
    Evaluate,
    SendNow { session_id: String, message_id: u64 },
}

fn build_headless_sidebar_view(
    state: &vibex_desktop_model::DesktopUiStateV1,
    workspaces: &[(ProjectRecord, WorkspaceRecord)],
    queue_state: &mut HeadlessQueueState,
) -> SidebarOrganizationView {
    let mut view = SidebarOrganizationView::from_desktop_ui_state(state);
    complete_workspace_order(&mut view, workspaces);
    queue_state.sync_from_loaded(state, &mut view);
    view
}

fn load_headless_sidebar_view(
    store: &UiStateStore,
    workspaces: &[(ProjectRecord, WorkspaceRecord)],
    queue_state: &mut HeadlessQueueState,
) -> VibexResult<(
    vibex_desktop_model::DesktopUiStateV1,
    SidebarOrganizationView,
)> {
    let loaded = store.load_read_only().map_err(sidebar_state_error)?;
    let view = build_headless_sidebar_view(&loaded.state, workspaces, queue_state);
    Ok((loaded.state, view))
}

fn headless_mutation_requires_session_list(mutation: &RemoteSidebarOrganizationMutation) -> bool {
    match mutation {
        RemoteSidebarOrganizationMutation::SetFolderCollapsed { .. }
        | RemoteSidebarOrganizationMutation::ArchiveFolder { .. }
        | RemoteSidebarOrganizationMutation::SetProjectCollapsed { .. }
        | RemoteSidebarOrganizationMutation::SetWorkspaceCollapsed { .. }
        | RemoteSidebarOrganizationMutation::MoveWorkspaces { .. }
        | RemoteSidebarOrganizationMutation::SetGroupCollapsed { .. }
        | RemoteSidebarOrganizationMutation::ArchiveGroup { .. }
        | RemoteSidebarOrganizationMutation::SetScheduledSend { .. }
        | RemoteSidebarOrganizationMutation::SetQueuedSend { .. }
        | RemoteSidebarOrganizationMutation::RemoveQueuedSend { .. }
        | RemoteSidebarOrganizationMutation::SetQueuePaused { .. }
        | RemoteSidebarOrganizationMutation::SetQueueManual { .. }
        | RemoteSidebarOrganizationMutation::EnqueueQueuedSend { .. }
        | RemoteSidebarOrganizationMutation::EnqueueScheduledSend { .. }
        | RemoteSidebarOrganizationMutation::MoveQueuedSend { .. }
        | RemoteSidebarOrganizationMutation::SendQueuedSendNow { .. }
        | RemoteSidebarOrganizationMutation::SetSessionsUnread { .. } => false,
        RemoteSidebarOrganizationMutation::MoveItems {
            items,
            anchor,
            project_id: None,
            ..
        } if !items.is_empty()
            && items
                .iter()
                .all(|item| item.kind == RemoteSidebarItemKind::Project)
            && anchor
                .as_ref()
                .is_none_or(|anchor| anchor.kind == RemoteSidebarItemKind::Project) =>
        {
            false
        }
        _ => true,
    }
}

const MAX_QUEUED_INLINE_IMAGE_BYTES: usize = 32 * 1024 * 1024;
static CLIPBOARD_IMAGE_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn extension_for_inline_image_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some("ico"),
        "image/tiff" => Some("tiff"),
        "image/svg+xml" => Some("svg"),
        "image/avif" => Some("avif"),
        _ => None,
    }
}

fn create_unique_private_clipboard_temp(
    bucket: &Path,
    hex: &str,
    extension: &str,
) -> std::io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = CLIPBOARD_IMAGE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = bucket.join(format!(
            ".clipboard-image-{hex}.{extension}.tmp.{pid}.{seq}"
        ));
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
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary clipboard image file",
    ))
}

fn rename_clipboard_image_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_clipboard_image_atomically(
    bucket: &Path,
    destination: &Path,
    hex: &str,
    extension: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    let (tmp_path, mut file) = create_unique_private_clipboard_temp(bucket, hex, extension)?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    if let Err(error) = rename_clipboard_image_replacing(&tmp_path, destination) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    Ok(())
}

fn file_uri_from_local_path(path: &Path) -> Option<String> {
    let absolute = if path.is_absolute() {
        Cow::Borrowed(path)
    } else if let Ok(cwd) = std::env::current_dir() {
        Cow::Owned(cwd.join(path))
    } else {
        Cow::Owned(fs::canonicalize(path).ok()?)
    };
    url::Url::from_file_path(absolute.as_ref())
        .ok()
        .map(String::from)
}

fn persist_inline_data_image(home_dir: &Path, uri: &str) -> Option<(PathBuf, String)> {
    let trimmed = uri.trim();
    if trimmed.len() < 11 || !trimmed[..11].eq_ignore_ascii_case("data:image/") {
        return None;
    }
    let (header, encoded) = trimmed.split_once(',')?;
    let (mime_part, encoding) = header.split_once(';')?;
    if !encoding.eq_ignore_ascii_case("base64") {
        return None;
    }
    let mime = mime_part.get(5..)?.trim().to_ascii_lowercase();
    let extension = extension_for_inline_image_mime(&mime)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    if bytes.is_empty() || bytes.len() > MAX_QUEUED_INLINE_IMAGE_BYTES {
        return None;
    }
    let bucket = home_dir.join("clipboard-attachments");
    fs::create_dir_all(&bucket).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&bucket, fs::Permissions::from_mode(0o700)).ok()?;
    }
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    let destination = bucket.join(format!("clipboard-image-{hex}.{extension}"));
    let already_persisted = fs::symlink_metadata(&destination)
        .ok()
        .is_some_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64);
    if !already_persisted {
        write_clipboard_image_atomically(&bucket, &destination, &hex, extension, &bytes).ok()?;
    }
    Some((destination, mime))
}

fn persist_inline_data_pasted_text(home_dir: &Path, uri: &str) -> Option<(PathBuf, String)> {
    let text = vibex_core::decode_data_pasted_text_uri(uri)?;
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > vibex_core::MAX_PASTED_TEXT_ATTACHMENT_BYTES {
        return None;
    }
    let bucket = home_dir.join("clipboard-attachments");
    fs::create_dir_all(&bucket).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&bucket, fs::Permissions::from_mode(0o700)).ok()?;
    }
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    let destination = bucket.join(format!("clipboard-paste-{hex}.txt"));
    let already_persisted = fs::symlink_metadata(&destination)
        .ok()
        .is_some_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64);
    if !already_persisted {
        write_clipboard_image_atomically(&bucket, &destination, &hex, "txt", bytes).ok()?;
    }
    Some((
        destination,
        vibex_core::PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string(),
    ))
}

/// Persists inline `data:image/...;base64,...` and pasted-text `data:` attachments into the host's
/// `<home_dir>/clipboard-attachments/` bucket and rewrites their URIs to
/// `file://...`.
///
/// Keeping queued images on disk under the host home keeps
/// `desktop-ui-state.json` and `RemoteSidebarOrganizationSnapshot` compact,
/// prevents base64 blobs from bloating sidebar sync frames, and ensures every
/// dispatch path (local host, remote Desktop, headless server, or another
/// client) can read the exact image bytes from the authoritative host.
pub fn materialize_data_image_attachments(home_dir: &Path, attachments: &mut [MessageAttachment]) {
    for attachment in attachments.iter_mut() {
        let Some(uri) = attachment.uri.as_deref() else {
            continue;
        };
        let Some((path, mime)) = persist_inline_data_image(home_dir, uri)
            .or_else(|| persist_inline_data_pasted_text(home_dir, uri))
        else {
            continue;
        };
        let Some(file_uri) = file_uri_from_local_path(&path) else {
            continue;
        };
        attachment.uri = Some(file_uri);
        if attachment
            .mime_type
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
        {
            attachment.mime_type = Some(mime);
        }
    }
}

/// Materializes inline `data:image/...;base64,...` attachments carried by
/// queued/scheduled/edited sidebar mutations into `<home_dir>/clipboard-attachments/`.
pub fn materialize_sidebar_mutation_data_image_attachments(
    home_dir: &Path,
    mutation: &mut RemoteSidebarOrganizationMutation,
) {
    match mutation {
        RemoteSidebarOrganizationMutation::EnqueueQueuedSend { attachments, .. }
        | RemoteSidebarOrganizationMutation::EnqueueScheduledSend { attachments, .. }
        | RemoteSidebarOrganizationMutation::SetQueuedSend { attachments, .. } => {
            materialize_data_image_attachments(home_dir, attachments);
        }
        _ => {}
    }
}

async fn resolve_headless_queued_runtime(
    session_id: &str,
    desired_runtime: Option<&SessionRuntimeSelection>,
    agent: &crate::AgentHandle,
    state: &vibex_desktop_model::DesktopUiStateV1,
) -> Option<SessionRuntimeSelection> {
    if let Some(runtime) = desired_runtime {
        return Some(runtime.clone());
    }
    let local_default_runtime = state
        .composer
        .runtime_preferences_for(vibex_desktop_model::SidebarUiState::LOCAL_AUTHORITY)
        .default_runtime_selection;
    if let Ok(parsed) = VibexSessionId::parse(session_id) {
        if let Ok(selection) = agent.runtime_selection().get_selection_state(&parsed) {
            return Some(selection.desired);
        }
        if let Some(default_runtime) = local_default_runtime.clone() {
            return Some(default_runtime);
        }
        if let Ok(session) = agent.manager().get_session(&parsed).await {
            return Some(SessionRuntimeSelection::agent_default(
                session.agent_id,
                AgentAuthContextId::new(),
            ));
        }
    }
    local_default_runtime
}

fn insert_headless_queue_entry(queue: &mut Vec<ComposerQueueEntry>, entry: ComposerQueueEntry) {
    let insert_at = queue
        .iter()
        .position(|existing| existing.session_id == entry.session_id)
        .map(|first| {
            queue[first..]
                .iter()
                .position(|existing| existing.session_id != entry.session_id)
                .map_or(queue.len(), |offset| first + offset)
        })
        .unwrap_or(queue.len());
    queue.insert(insert_at, entry);
}

async fn apply_headless_sidebar_mutation(
    ui_state_path: &PathBuf,
    agent: &crate::AgentHandle,
    workspace: &crate::WorkspaceHandle,
    gateway: &RemoteGateway,
    queue_state: &mut HeadlessQueueState,
    mut mutation: RemoteSidebarOrganizationMutation,
    expected_revision: Option<u64>,
) -> VibexResult<(
    RemoteSidebarOrganizationSnapshot,
    Option<HeadlessQueueAction>,
)> {
    if let Some(home_dir) = ui_state_path.parent() {
        materialize_sidebar_mutation_data_image_attachments(home_dir, &mut mutation);
    }
    let store = UiStateStore::new(ui_state_path);
    let workspaces = workspace.list().unwrap_or_default();
    let (mut state, mut view) = load_headless_sidebar_view(&store, &workspaces, queue_state)?;
    if expected_revision.is_some_and(|revision| revision != view.revision) {
        return Err(VibexError::validation(
            "remote_sidebar_organization_stale_revision",
            "the sidebar changed since this client rendered it",
        ));
    }
    let sessions = if headless_mutation_requires_session_list(&mutation) {
        agent.list_sessions(false).await?
    } else {
        Vec::new()
    };
    if matches!(
        mutation,
        RemoteSidebarOrganizationMutation::MoveItems { .. }
    ) {
        let mut seen_projects = BTreeSet::new();
        let ordered_project_ids = workspaces
            .iter()
            .filter_map(|(project, _)| {
                let id = project.id.as_str().to_string();
                seen_projects.insert(id.clone()).then_some(id)
            })
            .collect::<Vec<_>>();
        let ordered_session_ids = sessions
            .iter()
            .map(|session| session.id.as_str().to_string())
            .collect::<Vec<_>>();
        view.seed_missing_placements(&ordered_project_ids, &ordered_session_ids);
    }
    let session_projects = sessions
        .iter()
        .map(|session| {
            (
                session.id.as_str().to_string(),
                session.project_id.as_str().to_string(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let session_workspaces = sessions
        .iter()
        .map(|session| {
            (
                session.id.as_str().to_string(),
                session.workspace_id.as_str().to_string(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let folder_id = RequestId::new().to_string();
    let group_id = RequestId::new().to_string();
    let changed = match view.apply_remote(
        &mutation,
        &session_projects,
        &session_workspaces,
        &folder_id,
        &group_id,
    ) {
        Ok(SidebarMutationOutcome::Applied(effect)) => {
            if effect.scheduled
                && let RemoteSidebarOrganizationMutation::SetScheduledSend {
                    session_id,
                    message_id,
                    scheduled_at_ms,
                } = &mutation
            {
                vibex_desktop_model::set_queued_send_schedule(
                    &mut state.composer.queue,
                    session_id,
                    *message_id,
                    *scheduled_at_ms,
                );
            }
            true
        }
        Ok(SidebarMutationOutcome::AlreadyApplied) => false,
        Err(rejection) => {
            return Err(VibexError::validation(
                rejection.stable_code(),
                rejection.message(),
            ));
        }
    };
    if !changed {
        return Ok((view.to_remote(), None));
    }
    let mut follow_up: Option<HeadlessQueueAction> = None;
    match &mutation {
        RemoteSidebarOrganizationMutation::RemoveQueuedSend {
            session_id,
            message_id,
        } => {
            state
                .composer
                .queue
                .retain(|entry| !(entry.session_id == *session_id && entry.id == *message_id));
            queue_state.clear_empty_pause(&state.composer.queue, session_id);
            follow_up = Some(HeadlessQueueAction::Evaluate);
        }
        RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
            session_id,
            text,
            attachments,
            mentions,
            desired_runtime,
        } => {
            let Some(desired_runtime) = resolve_headless_queued_runtime(
                session_id,
                desired_runtime.as_ref(),
                agent,
                &state,
            )
            .await
            else {
                return Err(VibexError::validation(
                    "composer_queue_runtime_unavailable",
                    "the session's runtime selection is not ready to queue a message",
                ));
            };
            let id = state
                .composer
                .queue
                .iter()
                .map(|entry| entry.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            insert_headless_queue_entry(
                &mut state.composer.queue,
                ComposerQueueEntry {
                    id,
                    session_id: session_id.clone(),
                    desired_runtime,
                    text: text.clone(),
                    attachments: attachments.clone(),
                    mentions: mentions.clone(),
                    command: None,
                    scheduled_at_ms: None,
                    dispatch_key: Some(format!("queued:{}", RequestId::new().as_str())),
                },
            );
            follow_up = Some(HeadlessQueueAction::Evaluate);
        }
        RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
            session_id,
            text,
            attachments,
            mentions,
            scheduled_at_ms,
            desired_runtime,
        } => {
            let Some(desired_runtime) = resolve_headless_queued_runtime(
                session_id,
                desired_runtime.as_ref(),
                agent,
                &state,
            )
            .await
            else {
                return Err(VibexError::validation(
                    "composer_queue_runtime_unavailable",
                    "the session's runtime selection is not ready to schedule a message",
                ));
            };
            let id = state
                .composer
                .queue
                .iter()
                .map(|entry| entry.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            state.composer.queue.push(ComposerQueueEntry {
                id,
                session_id: session_id.clone(),
                desired_runtime,
                text: text.clone(),
                attachments: attachments.clone(),
                mentions: mentions.clone(),
                command: None,
                scheduled_at_ms: Some(*scheduled_at_ms),
                dispatch_key: Some(format!("queued:{}", RequestId::new().as_str())),
            });
            follow_up = Some(HeadlessQueueAction::Evaluate);
        }
        RemoteSidebarOrganizationMutation::SetScheduledSend { .. } => {
            follow_up = Some(HeadlessQueueAction::Evaluate);
        }
        RemoteSidebarOrganizationMutation::MoveQueuedSend {
            session_id,
            message_id,
            before_message_id,
        } => {
            vibex_desktop_model::move_queued_send_relative(
                &mut state.composer.queue,
                session_id,
                *message_id,
                *before_message_id,
            );
            follow_up = Some(HeadlessQueueAction::Evaluate);
        }
        RemoteSidebarOrganizationMutation::SetQueuePaused { paused, .. } => {
            if !*paused {
                follow_up = Some(HeadlessQueueAction::Evaluate);
            }
        }
        RemoteSidebarOrganizationMutation::SetQueueManual { manual, .. } => {
            if !*manual {
                follow_up = Some(HeadlessQueueAction::Evaluate);
            }
        }
        RemoteSidebarOrganizationMutation::SendQueuedSendNow {
            session_id,
            message_id,
        } => {
            follow_up = Some(HeadlessQueueAction::SendNow {
                session_id: session_id.clone(),
                message_id: *message_id,
            });
        }
        _ => {}
    }
    queue_state.apply_view_flags(&view);
    if !matches!(
        mutation,
        RemoteSidebarOrganizationMutation::SetSessionsUnread { .. }
    ) {
        view.apply_to_desktop_ui_state(&mut state);
        store.save(&state).map_err(sidebar_state_error)?;
    }
    let sessions_to_archive = match &mutation {
        RemoteSidebarOrganizationMutation::ArchiveFolder { folder_id } => view
            .organization
            .archived_folder_descendant_session_ids(folder_id),
        RemoteSidebarOrganizationMutation::ArchiveGroup { group_id } => view
            .organization
            .archived_groups
            .get(group_id)
            .map(|archived| archived.group.member_session_ids.clone())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    for session_id in sessions_to_archive {
        if let Ok(parsed) = VibexSessionId::parse(&session_id) {
            let _ = agent.manager().archive_session(&parsed).await;
        }
    }
    let _ = gateway.publish_sidebar_invalidation();
    let refreshed = build_headless_sidebar_view(&state, &workspaces, queue_state);
    Ok((refreshed.to_remote(), follow_up))
}

fn dispatch_headless_queue_entry(
    ui_state_path: &Path,
    vibex_use: &Arc<VibexUseService>,
    gateway: &RemoteGateway,
    queue_state: &mut HeadlessQueueState,
    done_tx: &mpsc::UnboundedSender<String>,
    message_id: u64,
    delivery: UserMessageDelivery,
) -> bool {
    let store = UiStateStore::new(ui_state_path);
    let Ok(mut loaded) = store.load_read_only() else {
        return false;
    };
    let Some(index) = loaded
        .state
        .composer
        .queue
        .iter()
        .position(|entry| entry.id == message_id)
    else {
        return false;
    };
    let entry = loaded.state.composer.queue.remove(index);
    let session_key = entry.session_id.clone();
    let Ok(session_id) = VibexSessionId::parse(&session_key) else {
        let _ = store.save(&loaded.state);
        let _ = gateway.publish_sidebar_invalidation();
        return false;
    };
    queue_state.clear_empty_pause(&loaded.state.composer.queue, &session_key);
    if store.save(&loaded.state).is_err() {
        return false;
    }
    let _ = gateway.publish_sidebar_invalidation();
    queue_state.in_flight_sessions.insert(session_key.clone());

    let vibex_use = vibex_use.clone();
    let done_tx = done_tx.clone();
    let bounce_ui_state_path = ui_state_path.to_path_buf();
    let bounce_gateway = gateway.clone();
    let bounced_entry = entry.clone();
    let idempotency_key = entry
        .dispatch_key
        .unwrap_or_else(|| format!("queued:{}", RequestId::new().as_str()));
    let reasoning_effort = entry.desired_runtime.reasoning_effort.clone();
    tokio::spawn(async move {
        let request = HumanAgentMessageRequest {
            mentions: entry.mentions,
            side_chat_parent_session_id: None,
            plugin_authoring_id: None,
            message: SendAgentMessageRequest {
                session_id: session_id.clone(),
                message_idempotency_key: idempotency_key,
                desired_runtime: entry.desired_runtime,
                text: entry.text,
                attachments: entry.attachments,
                reasoning_effort,
                correlation_id: None,
                delivery,
                prompt_context: None,
                provenance: MessageProvenance::HumanInput,
                mentions: Vec::new(),
            },
        };
        if let Err(error) = vibex_use
            .human_send_message_with_mentions(request, "human:local".to_string())
            .await
        {
            if error.code == "session_busy" {
                let store = UiStateStore::new(&bounce_ui_state_path);
                if let Ok(mut loaded) = store.load_read_only()
                    && !loaded
                        .state
                        .composer
                        .queue
                        .iter()
                        .any(|queued| queued.id == bounced_entry.id)
                {
                    let insert_at = index.min(loaded.state.composer.queue.len());
                    loaded.state.composer.queue.insert(insert_at, bounced_entry);
                    let _ = store.save(&loaded.state);
                    let _ = bounce_gateway.publish_sidebar_invalidation();
                }
            }
            tracing::warn!(
                target: "vibex_desktop",
                session_id = %session_id,
                error_code = %error.code,
                error_message = %error.message,
                "Headless queued message dispatch failed"
            );
        }
        let _ = done_tx.send(session_key);
    });
    true
}

#[allow(clippy::too_many_arguments)]
async fn handle_headless_send_now(
    ui_state_path: &Path,
    agent: &crate::AgentHandle,
    vibex_use: &Arc<VibexUseService>,
    gateway: &RemoteGateway,
    queue_state: &mut HeadlessQueueState,
    done_tx: &mpsc::UnboundedSender<String>,
    session_id: &str,
    message_id: u64,
) {
    let store = UiStateStore::new(ui_state_path);
    let Ok(mut loaded) = store.load_read_only() else {
        return;
    };
    let Some(entry) = loaded
        .state
        .composer
        .queue
        .iter()
        .find(|entry| entry.session_id == session_id && entry.id == message_id)
        .cloned()
    else {
        return;
    };
    let Ok(parsed_session_id) = VibexSessionId::parse(session_id) else {
        return;
    };
    let session_running = agent
        .manager()
        .get_session(&parsed_session_id)
        .await
        .ok()
        .is_some_and(|session| {
            matches!(
                session.state,
                AgentSessionState::Running | AgentSessionState::NeedsInput
            )
        });
    if session_running {
        if entry.mentions.is_empty() && entry.command.is_none() {
            let steered = agent
                .manager()
                .steer_message(SteerAgentMessageRequest {
                    session_id: parsed_session_id.clone(),
                    text: entry.text.clone(),
                    attachments: entry.attachments.clone(),
                    correlation_id: None,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                })
                .await;
            if matches!(steered, Ok(result) if result.outcome == SteerMessageOutcome::Injected) {
                loaded
                    .state
                    .composer
                    .queue
                    .retain(|queued| !(queued.session_id == session_id && queued.id == message_id));
                queue_state.clear_empty_pause(&loaded.state.composer.queue, session_id);
                let _ = store.save(&loaded.state);
                let _ = gateway.publish_sidebar_invalidation();
                return;
            }
        }
        queue_state
            .interrupting_for_steer
            .insert(session_id.to_string());
        queue_state
            .steering_dispatches
            .insert(session_id.to_string(), message_id);
        let _ = agent.manager().interrupt(&parsed_session_id).await;
        evaluate_headless_queue(
            ui_state_path,
            agent,
            vibex_use,
            gateway,
            queue_state,
            done_tx,
        )
        .await;
        return;
    }
    dispatch_headless_queue_entry(
        ui_state_path,
        vibex_use,
        gateway,
        queue_state,
        done_tx,
        message_id,
        UserMessageDelivery::Resend,
    );
}

async fn evaluate_headless_queue(
    ui_state_path: &Path,
    agent: &crate::AgentHandle,
    vibex_use: &Arc<VibexUseService>,
    gateway: &RemoteGateway,
    queue_state: &mut HeadlessQueueState,
    done_tx: &mpsc::UnboundedSender<String>,
) {
    // 1. Honor any SendQueuedSendNow whose interrupted turn has now settled.
    let pending_steers: Vec<(String, u64)> = queue_state
        .steering_dispatches
        .iter()
        .map(|(sid, mid)| (sid.clone(), *mid))
        .collect();
    for (session_id, message_id) in pending_steers {
        if queue_state.in_flight_sessions.contains(&session_id) {
            continue;
        }
        let Ok(parsed_session_id) = VibexSessionId::parse(&session_id) else {
            queue_state.steering_dispatches.remove(&session_id);
            queue_state.interrupting_for_steer.remove(&session_id);
            continue;
        };
        let busy = agent
            .manager()
            .get_session(&parsed_session_id)
            .await
            .ok()
            .is_some_and(|session| {
                matches!(
                    session.state,
                    AgentSessionState::Running | AgentSessionState::NeedsInput
                )
            });
        if !busy {
            queue_state.steering_dispatches.remove(&session_id);
            queue_state.interrupting_for_steer.remove(&session_id);
            dispatch_headless_queue_entry(
                ui_state_path,
                vibex_use,
                gateway,
                queue_state,
                done_tx,
                message_id,
                UserMessageDelivery::Resend,
            );
        }
    }

    // 2. Evaluate the queue head under the same rules as Desktop's dispatcher.
    let store = UiStateStore::new(ui_state_path);
    for _ in 0..8 {
        let Ok(mut loaded) = store.load_read_only() else {
            return;
        };
        if !queue_state.manual_initialized {
            let mut view = SidebarOrganizationView::from_desktop_ui_state(&loaded.state);
            queue_state.sync_from_loaded(&loaded.state, &mut view);
        }
        let Some(head) = loaded.state.composer.queue.first().cloned() else {
            return;
        };
        let now_ms = unix_timestamp_ms();
        let is_scheduled = head.scheduled_at_ms.is_some();
        if head.scheduled_at_ms.is_some_and(|at_ms| at_ms > now_ms) {
            return;
        }
        if queue_state.paused_session_ids.contains(&head.session_id) {
            return;
        }
        if !is_scheduled && queue_state.manual_session_ids.contains(&head.session_id) {
            return;
        }
        if queue_state.in_flight_sessions.contains(&head.session_id) {
            return;
        }
        let Ok(session_id) = VibexSessionId::parse(&head.session_id) else {
            loaded
                .state
                .composer
                .queue
                .retain(|entry| entry.id != head.id);
            let _ = store.save(&loaded.state);
            let _ = gateway.publish_sidebar_invalidation();
            continue;
        };
        match agent.manager().get_session(&session_id).await {
            Ok(session) => {
                if session.deleted_at_ms.is_some()
                    || session.archived_at_ms.is_some()
                    || matches!(
                        session.state,
                        AgentSessionState::Closed | AgentSessionState::Archived
                    )
                {
                    loaded
                        .state
                        .composer
                        .queue
                        .retain(|entry| entry.session_id != head.session_id);
                    queue_state.clear_empty_pause(&loaded.state.composer.queue, &head.session_id);
                    let _ = store.save(&loaded.state);
                    let _ = gateway.publish_sidebar_invalidation();
                    continue;
                }
                if matches!(
                    session.state,
                    AgentSessionState::Running | AgentSessionState::NeedsInput
                ) {
                    return;
                }
                if matches!(
                    session.state,
                    AgentSessionState::Idle | AgentSessionState::Error
                ) {
                    let Ok(page) = agent
                        .fetch_timeline(FetchTimelineRequest {
                            session_id: session_id.clone(),
                            after_sequence: None,
                            before_sequence: None,
                            limit: 500,
                            max_turns: None,
                            max_bytes: None,
                        })
                        .await
                    else {
                        return;
                    };
                    let ended_normally = latest_timeline_turn_ended_normally(&page.items);
                    let blocked = match ended_normally {
                        Some(true) => false,
                        Some(false) => true,
                        None => session.state == AgentSessionState::Error || page.has_older,
                    };
                    if blocked {
                        return;
                    }
                }
            }
            Err(error) if error.code == "session_not_found" => {
                loaded
                    .state
                    .composer
                    .queue
                    .retain(|entry| entry.session_id != head.session_id);
                queue_state.clear_empty_pause(&loaded.state.composer.queue, &head.session_id);
                let _ = store.save(&loaded.state);
                let _ = gateway.publish_sidebar_invalidation();
                continue;
            }
            Err(_) => return,
        }
        dispatch_headless_queue_entry(
            ui_state_path,
            vibex_use,
            gateway,
            queue_state,
            done_tx,
            head.id,
            UserMessageDelivery::Prompt,
        );
        return;
    }
}

fn next_headless_schedule_delay(ui_state_path: &Path) -> Option<Duration> {
    let loaded = UiStateStore::new(ui_state_path).load_read_only().ok()?;
    let now_ms = unix_timestamp_ms();
    let earliest = loaded
        .state
        .composer
        .queue
        .iter()
        .filter_map(|entry| entry.scheduled_at_ms)
        .min()?;
    let remaining_ms = earliest.saturating_sub(now_ms).max(0) as u64;
    Some(Duration::from_millis(remaining_ms.max(50)))
}

/// Spawns a file-backed responder on [`SidebarOrganizationBridge`] for runtimes
/// running without an attached Desktop shell (such as `vibex-server` over SSH
/// or a TUI authority seat).
///
/// The process holds the runtime home lock, so `<home>/desktop-ui-state.json`
/// has no competing Desktop writer. Serving and mutating that file directly
/// keeps remote Desktop, mobile, and TUI clients aligned with the host's real
/// folder tree, project ordering, and pre-send message queue — and automatically
/// dispatches queued and scheduled messages as turns settle.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_headless_sidebar_organization_bridge(
    bridge: Arc<SidebarOrganizationBridge>,
    ui_state_path: PathBuf,
    agent: crate::AgentHandle,
    workspace: crate::WorkspaceHandle,
    bot: crate::BotHandle,
    vibex_use: Arc<VibexUseService>,
    gateway: RemoteGateway,
    mut events: broadcast::Receiver<DesktopEvent>,
) -> JoinHandle<()> {
    let mut requests = bridge.attach();
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        let mut queue_state = HeadlessQueueState::default();
        if let Ok(existing_sessions) = agent.list_sessions(false).await {
            for session in existing_sessions {
                if session.is_terminal()
                    && let Some(completed_at_ms) = session
                        .terminal
                        .as_deref()
                        .and_then(|facts| facts.completed_at_ms)
                    && completed_at_ms > 0
                {
                    queue_state
                        .completion_watermarks
                        .insert(session.id.as_str().to_string(), completed_at_ms);
                }
            }
        }
        loop {
            let schedule_delay = next_headless_schedule_delay(&ui_state_path);
            let schedule_sleep = async {
                match schedule_delay {
                    Some(delay) => tokio::time::sleep(delay).await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                maybe_request = requests.recv() => {
                    let Some(request) = maybe_request else {
                        break;
                    };
                    match request {
                        SidebarOrganizationRequest::Snapshot { reply } => {
                            let store = UiStateStore::new(&ui_state_path);
                            let workspaces = workspace.list().unwrap_or_default();
                            let outcome = load_headless_sidebar_view(&store, &workspaces, &mut queue_state)
                                .map(|(_, view)| view.to_remote());
                            let _ = reply.send(outcome);
                        }
                        SidebarOrganizationRequest::Mutate {
                            mutation,
                            expected_revision,
                            reply,
                        } => {
                            let outcome = apply_headless_sidebar_mutation(
                                &ui_state_path,
                                &agent,
                                &workspace,
                                &gateway,
                                &mut queue_state,
                                *mutation,
                                expected_revision,
                            )
                            .await;
                            match outcome {
                                Ok((snapshot, follow_up)) => {
                                    let _ = reply.send(Ok(snapshot));
                                    match follow_up {
                                        Some(HeadlessQueueAction::Evaluate) => {
                                            evaluate_headless_queue(
                                                &ui_state_path,
                                                &agent,
                                                &vibex_use,
                                                &gateway,
                                                &mut queue_state,
                                                &done_tx,
                                            )
                                            .await;
                                        }
                                        Some(HeadlessQueueAction::SendNow {
                                            session_id,
                                            message_id,
                                        }) => {
                                            handle_headless_send_now(
                                                &ui_state_path,
                                                &agent,
                                                &vibex_use,
                                                &gateway,
                                                &mut queue_state,
                                                &done_tx,
                                                &session_id,
                                                message_id,
                                            )
                                            .await;
                                        }
                                        None => {}
                                    }
                                }
                                Err(error) => {
                                    let _ = reply.send(Err(error));
                                }
                            }
                        }
                    }
                }
                event = events.recv() => {
                    match event {
                        Ok(DesktopEvent::SessionInterrupted(session_id)) => {
                            let sid = session_id.as_str();
                            if !queue_state.interrupting_for_steer.contains(sid) {
                                let has_queued = UiStateStore::new(&ui_state_path)
                                    .load_read_only()
                                    .ok()
                                    .is_some_and(|loaded| {
                                        loaded
                                            .state
                                            .composer
                                            .queue
                                            .iter()
                                            .any(|entry| entry.session_id == sid)
                                    });
                                if has_queued && queue_state.paused_session_ids.insert(sid.to_string()) {
                                    let _ = gateway.publish_sidebar_invalidation();
                                }
                            }
                        }
                        Ok(DesktopEvent::Timeline(event)) => {
                            if !event.item.id.as_str().is_empty()
                                && matches!(
                                    &event.item.payload,
                                    TimelinePayload::AgentMessage(message) if message.is_final
                                )
                                && bot
                                    .get_bot_session_link(&event.session_id)
                                    .ok()
                                    .flatten()
                                    .is_none()
                            {
                                let sid = event.session_id.as_str();
                                let already_seen = queue_state
                                    .completion_watermarks
                                    .get(sid)
                                    .is_some_and(|watermark| event.sequence <= *watermark);
                                if !already_seen {
                                    queue_state
                                        .completion_watermarks
                                        .insert(sid.to_string(), event.sequence);
                                    if queue_state.unread_session_ids.insert(sid.to_string()) {
                                        let _ = gateway.publish_sidebar_invalidation();
                                    }
                                }
                            }
                        }
                        Ok(DesktopEvent::SessionUpdated(session)) => {
                            let display_state = session.display_state();
                            if display_state == AgentSessionState::Running
                                && queue_state.unread_session_ids.remove(session.id.as_str())
                            {
                                let _ = gateway.publish_sidebar_invalidation();
                            } else if session.is_terminal()
                                && let Some(completed_at_ms) = session
                                    .terminal
                                    .as_deref()
                                    .and_then(|facts| facts.completed_at_ms)
                                && completed_at_ms > 0
                                && !session_display_state_suppresses_unread(display_state)
                                && bot
                                    .get_bot_session_link(&session.id)
                                    .ok()
                                    .flatten()
                                    .is_none()
                            {
                                let sid = session.id.as_str();
                                let already_seen = queue_state
                                    .completion_watermarks
                                    .get(sid)
                                    .is_some_and(|watermark| completed_at_ms <= *watermark);
                                if !already_seen {
                                    queue_state
                                        .completion_watermarks
                                        .insert(sid.to_string(), completed_at_ms);
                                    if queue_state.unread_session_ids.insert(sid.to_string()) {
                                        let _ = gateway.publish_sidebar_invalidation();
                                    }
                                }
                            }
                            if !matches!(
                                session.state,
                                AgentSessionState::Running | AgentSessionState::NeedsInput
                            ) {
                                evaluate_headless_queue(
                                    &ui_state_path,
                                    &agent,
                                    &vibex_use,
                                    &gateway,
                                    &mut queue_state,
                                    &done_tx,
                                )
                                .await;
                            }
                        }
                        Ok(DesktopEvent::SessionsRemoved(session_ids)) => {
                            let mut removed_any = false;
                            for session_id in session_ids {
                                queue_state
                                    .completion_watermarks
                                    .remove(session_id.as_str());
                                if queue_state.unread_session_ids.remove(session_id.as_str()) {
                                    removed_any = true;
                                }
                            }
                            if removed_any {
                                let _ = gateway.publish_sidebar_invalidation();
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            evaluate_headless_queue(
                                &ui_state_path,
                                &agent,
                                &vibex_use,
                                &gateway,
                                &mut queue_state,
                                &done_tx,
                            )
                            .await;
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                        _ => {}
                    }
                }
                Some(session_key) = done_rx.recv() => {
                    queue_state.in_flight_sessions.remove(&session_key);
                    evaluate_headless_queue(
                        &ui_state_path,
                        &agent,
                        &vibex_use,
                        &gateway,
                        &mut queue_state,
                        &done_tx,
                    )
                    .await;
                }
                () = schedule_sleep => {
                    evaluate_headless_queue(
                        &ui_state_path,
                        &agent,
                        &vibex_use,
                        &gateway,
                        &mut queue_state,
                        &done_tx,
                    )
                    .await;
                }
            }
        }
    })
}

impl SidebarOrganizationBridge {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn with_ui_state_path(ui_state_path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            sender: Mutex::new(None),
            ui_state_path: Some(ui_state_path),
            db_pool: None,
        })
    }

    pub fn with_paths(ui_state_path: PathBuf, db_path: PathBuf) -> Arc<Self> {
        Self::with_paths_and_pool(ui_state_path, vibex_db::DbConnectionPool::new(&db_path))
    }

    pub fn with_paths_and_pool(
        ui_state_path: PathBuf,
        db_pool: vibex_db::DbConnectionPool,
    ) -> Arc<Self> {
        Arc::new(Self {
            sender: Mutex::new(None),
            ui_state_path: Some(ui_state_path),
            db_pool: Some(db_pool),
        })
    }

    /// Claims the bridge for a Desktop shell. A later attach replaces the
    /// earlier one so a restarted shell takes over cleanly.
    pub fn attach(&self) -> mpsc::UnboundedReceiver<SidebarOrganizationRequest> {
        let (sender, receiver) = mpsc::unbounded_channel();
        *self
            .sender
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(sender);
        receiver
    }

    async fn forward(
        &self,
        build: impl FnOnce(Reply) -> SidebarOrganizationRequest,
    ) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
        let (reply, response) = oneshot::channel();
        let sender = self
            .sender
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .ok_or_else(shell_unavailable)?;
        sender.send(build(reply)).map_err(|_| shell_unavailable())?;
        let mut snapshot = match tokio::time::timeout(SHELL_RESPONSE_TIMEOUT, response).await {
            Ok(Ok(outcome)) => outcome?,
            Ok(Err(_)) | Err(_) => return Err(shell_unavailable()),
        };
        if let Some(ui_state_path) = &self.ui_state_path
            && let Ok(loaded) = UiStateStore::new(ui_state_path).load_read_only()
        {
            snapshot.vibex_bot_enabled = loaded.state.bot_sidebar.enabled;
            snapshot.repo_hub_enabled = true;
            snapshot.workflows_enabled = loaded.state.developer.workflows_beta;
        }
        if let Some(db_pool) = self.db_pool.clone()
            && let Ok(Some(db_links)) = tokio::task::spawn_blocking(move || {
                if !db_pool.db_path().exists() {
                    return None;
                }
                let conn = db_pool.open().ok()?;
                vibex_db::SessionSideChatRepository::list_all(&conn).ok()
            })
            .await
            && !db_links.is_empty()
        {
            for (side_id, parent_id) in db_links {
                snapshot.side_chat_parents.insert(side_id, parent_id);
            }
            snapshot.side_chat_session_ids = snapshot
                .side_chat_session_ids
                .into_iter()
                .chain(snapshot.side_chat_parents.keys().cloned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        Ok(snapshot)
    }
}

#[async_trait]
impl RemoteSidebarOrganizationSource for SidebarOrganizationBridge {
    async fn sidebar_organization(&self) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
        self.forward(|reply| SidebarOrganizationRequest::Snapshot { reply })
            .await
    }

    async fn mutate_sidebar_organization(
        &self,
        mutation: RemoteSidebarOrganizationMutation,
        expected_revision: Option<u64>,
    ) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
        self.forward(move |reply| SidebarOrganizationRequest::Mutate {
            mutation: Box::new(mutation),
            expected_revision,
            reply,
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DesktopRuntimeFacade;

    #[tokio::test]
    async fn requests_fail_fast_while_no_shell_is_attached() {
        let bridge = SidebarOrganizationBridge::new();
        let error = bridge
            .sidebar_organization()
            .await
            .expect_err("an unattached bridge has nothing to read");
        assert_eq!(error.code, "remote_sidebar_organization_shell_unavailable");
    }

    #[tokio::test]
    async fn an_attached_shell_answers_snapshot_requests() {
        let bridge = SidebarOrganizationBridge::new();
        let mut requests = bridge.attach();
        let shell = tokio::spawn(async move {
            let request = requests.recv().await.expect("the bridge forwards requests");
            request.respond(Ok(RemoteSidebarOrganizationSnapshot {
                revision: 7,
                ..RemoteSidebarOrganizationSnapshot::default()
            }));
        });
        let snapshot = bridge
            .sidebar_organization()
            .await
            .expect("the attached shell answered");
        assert_eq!(snapshot.revision, 7);
        shell.await.expect("the shell task finished");
    }

    #[tokio::test]
    async fn a_shell_that_drops_the_reply_reports_unavailable_instead_of_hanging() {
        let bridge = SidebarOrganizationBridge::new();
        let mut requests = bridge.attach();
        let shell = tokio::spawn(async move {
            drop(requests.recv().await.expect("the bridge forwards requests"));
        });
        let error = bridge
            .sidebar_organization()
            .await
            .expect_err("a dropped reply is not an answer");
        assert_eq!(error.code, "remote_sidebar_organization_shell_unavailable");
        shell.await.expect("the shell task finished");
    }

    #[tokio::test]
    async fn headless_bridge_serves_parked_local_folders_and_persists_mutations() {
        let temp_dir = tempfile::tempdir().expect("temp dir should create");
        let repo_a = temp_dir.path().join("repo-a");
        let repo_b = temp_dir.path().join("repo-b");
        std::fs::create_dir_all(&repo_a).expect("repo-a dir");
        std::fs::create_dir_all(&repo_b).expect("repo-b dir");

        let mut config = crate::DesktopRuntimeConfig::isolated_test(temp_dir.path().join("home"));
        config.remote_gateway.service.enabled = false;
        let runtime = crate::DesktopRuntime::start(config)
            .await
            .expect("test runtime should start");

        let (project_a, _) = runtime
            .workspace()
            .open(&vibex_core::OpenWorkspaceRequest {
                root_path: repo_a.to_string_lossy().to_string(),
                mode: None,
            })
            .expect("open repo-a");
        let (project_b, _) = runtime
            .workspace()
            .open(&vibex_core::OpenWorkspaceRequest {
                root_path: repo_b.to_string_lossy().to_string(),
                mode: None,
            })
            .expect("open repo-b");

        // Seed desktop-ui-state.json with a local folder and custom project
        // order, then switch active_authority to a remote server so the local
        // arrangement is parked inside authority_arrangements.
        let mut ui_state = vibex_desktop_model::DesktopUiStateV1::default();
        let folder_id = "folder-backend".to_string();
        assert!(ui_state.sidebar.organization.create_folder(
            folder_id.clone(),
            "Backend",
            None,
            None,
        ));
        ui_state.sidebar.organization.placements.push(
            vibex_desktop_model::SidebarOrganizationPlacement {
                item: vibex_desktop_model::SidebarOrganizationItem::Project(
                    project_b.id.as_str().to_string(),
                ),
                parent_folder_id: Some(folder_id.clone()),
            },
        );
        ui_state.sidebar.project_order = vec![
            project_b.id.as_str().to_string(),
            project_a.id.as_str().to_string(),
        ];
        ui_state.sidebar.switch_authority("server:other-host");
        UiStateStore::new(runtime.ui_state_path())
            .save(&ui_state)
            .expect("ui state saved");

        runtime.start_headless_sidebar_organization_bridge();

        let snapshot = runtime
            .sidebar_organization_bridge()
            .sidebar_organization()
            .await
            .expect("headless bridge should answer snapshot");
        assert_eq!(snapshot.folders.len(), 1);
        assert_eq!(snapshot.folders[0].id, folder_id);
        assert_eq!(snapshot.folders[0].name, "Backend");
        assert_eq!(
            snapshot.project_order,
            vec![
                project_b.id.as_str().to_string(),
                project_a.id.as_str().to_string(),
            ]
        );

        // Move project_a before project_b (project_a was not yet in placements,
        // so seed_missing_placements must make it movable).
        let mutated = runtime
            .sidebar_organization_bridge()
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::MoveItems {
                    items: vec![vibex_core::RemoteSidebarItemRef {
                        kind: vibex_core::RemoteSidebarItemKind::Project,
                        id: project_a.id.as_str().to_string(),
                    }],
                    anchor: Some(vibex_core::RemoteSidebarItemRef {
                        kind: vibex_core::RemoteSidebarItemKind::Project,
                        id: project_b.id.as_str().to_string(),
                    }),
                    position: vibex_core::RemoteSidebarDropPosition::Before,
                    project_id: None,
                },
                Some(snapshot.revision),
            )
            .await
            .expect("headless bridge should persist move");
        assert_eq!(
            mutated.project_order,
            vec![
                project_a.id.as_str().to_string(),
                project_b.id.as_str().to_string(),
            ]
        );

        // Rename the folder and verify persistence to disk.
        let renamed = runtime
            .sidebar_organization_bridge()
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::RenameFolder {
                    folder_id: folder_id.clone(),
                    name: "Services".to_string(),
                },
                Some(mutated.revision),
            )
            .await
            .expect("headless bridge should rename folder");
        assert_eq!(renamed.folders[0].name, "Services");

        let persisted = UiStateStore::new(runtime.ui_state_path())
            .load_read_only()
            .expect("persisted ui state should load")
            .state;
        assert_eq!(persisted.sidebar.active_authority(), "server:other-host");
        let parked = persisted
            .sidebar
            .arrangement_for(vibex_desktop_model::SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(
            parked
                .organization
                .folders
                .get(&folder_id)
                .map(|folder| folder.name.as_str()),
            Some("Services")
        );
        assert_eq!(
            parked.project_order,
            vec![
                project_a.id.as_str().to_string(),
                project_b.id.as_str().to_string(),
            ]
        );

        let _ = runtime.shutdown().await;
    }

    #[tokio::test]
    async fn headless_bridge_tracks_unread_session_ids_across_snapshots() {
        let temp_dir = tempfile::tempdir().expect("temp dir should create");
        let mut config = crate::DesktopRuntimeConfig::isolated_test(temp_dir.path().join("home"));
        config.remote_gateway.service.enabled = false;
        let runtime = crate::DesktopRuntime::start(config)
            .await
            .expect("test runtime should start");
        runtime.start_headless_sidebar_organization_bridge();

        let initial = runtime
            .sidebar_organization_bridge()
            .sidebar_organization()
            .await
            .expect("initial snapshot");
        assert!(initial.unread_session_ids.is_empty());

        let marked = runtime
            .sidebar_organization_bridge()
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::SetSessionsUnread {
                    session_ids: vec!["session_a".to_string(), "session_b".to_string()],
                    unread: true,
                },
                None,
            )
            .await
            .expect("mark unread should succeed");
        assert_eq!(
            marked.unread_session_ids,
            vec!["session_a".to_string(), "session_b".to_string()]
        );

        let after_mark = runtime
            .sidebar_organization_bridge()
            .sidebar_organization()
            .await
            .expect("snapshot after marking unread");
        assert_eq!(
            after_mark.unread_session_ids,
            vec!["session_a".to_string(), "session_b".to_string()]
        );

        let cleared = runtime
            .sidebar_organization_bridge()
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::SetSessionsUnread {
                    session_ids: vec!["session_a".to_string()],
                    unread: false,
                },
                None,
            )
            .await
            .expect("clear one unread should succeed");
        assert_eq!(cleared.unread_session_ids, vec!["session_b".to_string()]);

        let after_clear = runtime
            .sidebar_organization_bridge()
            .sidebar_organization()
            .await
            .expect("snapshot after clearing unread");
        assert_eq!(
            after_clear.unread_session_ids,
            vec!["session_b".to_string()]
        );

        let _ = runtime.shutdown().await;
    }

    #[tokio::test]
    async fn headless_bridge_marks_unread_on_agent_and_terminal_completions() {
        let temp_dir = tempfile::tempdir().expect("temp dir should create");
        let mut config = crate::DesktopRuntimeConfig::isolated_test(temp_dir.path().join("home"));
        config.remote_gateway.service.enabled = false;
        let runtime = crate::DesktopRuntime::start(config)
            .await
            .expect("test runtime should start");

        let bridge = SidebarOrganizationBridge::new();
        let (event_tx, event_rx) = broadcast::channel::<DesktopEvent>(16);
        let handle = spawn_headless_sidebar_organization_bridge(
            bridge.clone(),
            runtime.ui_state_path(),
            runtime.agent(),
            runtime.workspace(),
            runtime.bots(),
            runtime.vibex_use(),
            runtime.remote().gateway(),
            event_rx,
        );

        let acp_sid = VibexSessionId::parse("session_headless_acp").expect("sid");
        let terminal_sid = VibexSessionId::parse("session_headless_term").expect("sid");

        // Final ACP reply marks the session unread and advances the watermark.
        let make_reply = |seq: i64, is_final: bool| {
            DesktopEvent::Timeline(vibex_core::TimelineLiveEvent {
                session_id: acp_sid.clone(),
                sequence: seq,
                item: vibex_core::TimelineItem {
                    id: vibex_core::TimelineItemId::new(),
                    session_id: acp_sid.clone(),
                    sequence: seq,
                    timestamp_ms: 1_000 + seq,
                    source: vibex_core::TimelineSource::Provider,
                    kind: vibex_core::TimelineItemKind::AgentMessage,
                    correlation_id: None,
                    provider_correlation_id: None,
                    redaction_state: vibex_core::TimelineRedactionState::None,
                    execution_attribution: None,
                    payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                    payload: TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                        text: "done".to_string(),
                        is_final,
                    }),
                },
            })
        };

        // Non-final chunk must not mark unread.
        let _ = event_tx.send(make_reply(1, false));
        tokio::time::sleep(Duration::from_millis(30)).await;
        let snap0 = bridge.sidebar_organization().await.expect("snap0");
        assert!(snap0.unread_session_ids.is_empty());

        // Final reply marks unread.
        let _ = event_tx.send(make_reply(2, true));
        tokio::time::sleep(Duration::from_millis(30)).await;
        let snap1 = bridge.sidebar_organization().await.expect("snap1");
        assert_eq!(snap1.unread_session_ids, vec![acp_sid.as_str().to_string()]);

        // Marking read clears unread without resetting the watermark, so a
        // replayed final event at sequence <= 2 does not resurrect unread.
        let _ = bridge
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::SetSessionsUnread {
                    session_ids: vec![acp_sid.as_str().to_string()],
                    unread: false,
                },
                None,
            )
            .await
            .expect("clear unread");
        let _ = event_tx.send(make_reply(2, true));
        tokio::time::sleep(Duration::from_millis(30)).await;
        let snap2 = bridge.sidebar_organization().await.expect("snap2");
        assert!(snap2.unread_session_ids.is_empty());

        // A newer final reply at sequence 3 raises unread again.
        let _ = event_tx.send(make_reply(3, true));
        tokio::time::sleep(Duration::from_millis(30)).await;
        let snap3 = bridge.sidebar_organization().await.expect("snap3");
        assert_eq!(snap3.unread_session_ids, vec![acp_sid.as_str().to_string()]);

        // Terminal session completion raises unread on SessionUpdated.
        let terminal_session = vibex_core::AgentSession {
            id: terminal_sid.clone(),
            title: "Term".to_string(),
            project_id: vibex_core::ProjectId::parse("project_term").expect("pid"),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: "/tmp/term".to_string(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            agent_id: vibex_core::AgentId::parse("codex").expect("agent"),
            state: AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 100,
            updated_at_ms: 500,
            last_message_at_ms: 500,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Terminal,
            terminal: Some(Box::new(vibex_core::TerminalSessionFacts {
                activity: vibex_core::TerminalActivity::Idle,
                completed_at_ms: Some(500),
                ..Default::default()
            })),
        };
        let _ = event_tx.send(DesktopEvent::SessionUpdated(terminal_session));
        tokio::time::sleep(Duration::from_millis(30)).await;
        let snap4 = bridge.sidebar_organization().await.expect("snap4");
        assert!(
            snap4
                .unread_session_ids
                .contains(&terminal_sid.as_str().to_string()),
            "terminal completion must mark unread on headless server"
        );

        handle.abort();
        let _ = runtime.shutdown().await;
    }

    #[tokio::test]
    async fn headless_bridge_auto_dispatches_queued_sends_and_respects_holds() {
        let temp_dir = tempfile::tempdir().expect("temp dir should create");
        let repo = temp_dir.path().join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");

        let mut config = crate::DesktopRuntimeConfig::isolated_test(temp_dir.path().join("home"));
        config.remote_gateway.service.enabled = false;
        let runtime = crate::DesktopRuntime::start(config)
            .await
            .expect("test runtime should start");

        let (project, workspace) = runtime
            .workspace()
            .open(&vibex_core::OpenWorkspaceRequest {
                root_path: repo.to_string_lossy().to_string(),
                mode: None,
            })
            .expect("open repo");

        let now = unix_timestamp_ms();
        let mut session = vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: "Queued Mobile Session".to_string(),
            project_id: project.id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").expect("codex agent id"),
            state: AgentSessionState::Running,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        {
            let conn = vibex_db::open_database(&runtime.config().database_path)
                .expect("open test database");
            vibex_db::SessionRepository::insert(&conn, &session).expect("insert test session");
        }

        runtime.start_headless_sidebar_organization_bridge();
        let bridge = runtime.sidebar_organization_bridge();

        // 1. Enqueue while the session is Running: must remain held until the turn ends.
        let queued = bridge
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                    session_id: session.id.as_str().to_string(),
                    text: "Run after turn ends".to_string(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    desired_runtime: None,
                },
                None,
            )
            .await
            .expect("enqueue while running");
        assert_eq!(queued.queued_sends.len(), 1);

        tokio::time::sleep(Duration::from_millis(80)).await;
        let still_held = bridge
            .sidebar_organization()
            .await
            .expect("snapshot while running");
        assert_eq!(
            still_held.queued_sends.len(),
            1,
            "queued message must wait while session is still Running"
        );

        // 2. Session settles to Idle -> headless dispatcher automatically drains the queue.
        session.state = AgentSessionState::Idle;
        session.updated_at_ms = unix_timestamp_ms();
        {
            let conn = vibex_db::open_database(&runtime.config().database_path)
                .expect("open test database");
            vibex_db::SessionRepository::update_state(&conn, &session.id, AgentSessionState::Idle)
                .expect("set session idle");
        }
        let _ = runtime
            .events
            .send(DesktopEvent::SessionUpdated(session.clone()));

        let mut drained = false;
        for _ in 0..40 {
            let snap = bridge.sidebar_organization().await.expect("poll snapshot");
            if snap.queued_sends.is_empty() {
                drained = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            drained,
            "headless bridge should automatically dispatch queued message once turn settles"
        );

        // 3. Manual mode holds queued messages until switched back to Auto.
        bridge
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::SetQueueManual {
                    session_id: session.id.as_str().to_string(),
                    manual: true,
                },
                None,
            )
            .await
            .expect("enable manual mode");
        let manual_queued = bridge
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                    session_id: session.id.as_str().to_string(),
                    text: "Wait for Auto".to_string(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    desired_runtime: None,
                },
                None,
            )
            .await
            .expect("enqueue in manual mode");
        assert_eq!(manual_queued.queued_sends.len(), 1);
        assert!(
            manual_queued
                .manual_queue_session_ids
                .iter()
                .any(|id| id == session.id.as_str())
        );

        tokio::time::sleep(Duration::from_millis(80)).await;
        let manual_snap = bridge
            .sidebar_organization()
            .await
            .expect("snapshot in manual mode");
        assert_eq!(
            manual_snap.queued_sends.len(),
            1,
            "manual mode must hold queued sends even on an idle session"
        );

        bridge
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::SetQueueManual {
                    session_id: session.id.as_str().to_string(),
                    manual: false,
                },
                None,
            )
            .await
            .expect("switch back to auto mode");

        let mut drained_after_auto = false;
        for _ in 0..40 {
            let snap = bridge.sidebar_organization().await.expect("poll snapshot");
            if snap.queued_sends.is_empty() {
                drained_after_auto = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            drained_after_auto,
            "switching from Manual back to Auto should automatically dispatch the waiting head"
        );

        let _ = runtime.shutdown().await;
    }

    #[tokio::test]
    async fn headless_bridge_holds_queued_and_scheduled_sends_after_restart_interruption() {
        let temp_dir = tempfile::tempdir().expect("temp dir should create");
        let repo = temp_dir.path().join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");

        let mut config = crate::DesktopRuntimeConfig::isolated_test(temp_dir.path().join("home"));
        config.remote_gateway.service.enabled = false;
        let runtime = crate::DesktopRuntime::start(config)
            .await
            .expect("test runtime should start");

        let (project, workspace) = runtime
            .workspace()
            .open(&vibex_core::OpenWorkspaceRequest {
                root_path: repo.to_string_lossy().to_string(),
                mode: None,
            })
            .expect("open repo");

        let now = unix_timestamp_ms();
        let mut session = vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: "Interrupted Headless Session".to_string(),
            project_id: project.id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").expect("codex agent id"),
            state: AgentSessionState::Error,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        {
            let mut conn = vibex_db::open_database(&runtime.config().database_path)
                .expect("open test database");
            vibex_db::SessionRepository::insert(&conn, &session).expect("insert test session");
            vibex_db::TimelineRepository::append(
                &mut conn,
                &session.id,
                vibex_core::TimelineSource::User,
                TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "previous interrupted turn".to_string(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
                None,
                None,
                vibex_core::TimelineRedactionState::None,
            )
            .expect("append user message");
            vibex_db::TimelineRepository::append(
                &mut conn,
                &session.id,
                vibex_core::TimelineSource::Provider,
                TimelinePayload::Error(vibex_core::TimelineErrorPayload {
                    code: "agent_turn_recovered_after_restart".to_string(),
                    message: "Agent session was interrupted before the provider turn completed"
                        .to_string(),
                    recoverable: true,
                }),
                None,
                None,
                vibex_core::TimelineRedactionState::None,
            )
            .expect("append restart error");
        }

        runtime.start_headless_sidebar_organization_bridge();
        let bridge = runtime.sidebar_organization_bridge();

        // 1. Ordinary queued message must stay held on the interrupted Error session.
        let queued = bridge
            .mutate_sidebar_organization(
                RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                    session_id: session.id.as_str().to_string(),
                    text: "Wait for previous turn recovery".to_string(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    desired_runtime: None,
                },
                None,
            )
            .await
            .expect("enqueue on interrupted session");
        assert_eq!(queued.queued_sends.len(), 1);
        let message_id = queued.queued_sends[0].message_id;

        tokio::time::sleep(Duration::from_millis(80)).await;
        let still_held = bridge
            .sidebar_organization()
            .await
            .expect("snapshot while interrupted");
        assert_eq!(
            still_held.queued_sends.len(),
            1,
            "queued message must stay held while previous turn is interrupted"
        );

        // 2. A due scheduled send persisted across a restart on the interrupted
        // Error session must also wait behind recovery rather than firing.
        {
            let store = UiStateStore::new(runtime.ui_state_path());
            let mut loaded = store.load_read_only().expect("load persisted ui state");
            assert_eq!(loaded.state.composer.queue.len(), 1);
            assert_eq!(loaded.state.composer.queue[0].id, message_id);
            loaded.state.composer.queue[0].scheduled_at_ms = Some(unix_timestamp_ms() - 1_000);
            store
                .save(&loaded.state)
                .expect("save due scheduled queue entry");
        }
        let _ = runtime
            .events
            .send(DesktopEvent::SessionUpdated(session.clone()));
        tokio::time::sleep(Duration::from_millis(80)).await;
        let still_held_scheduled = bridge
            .sidebar_organization()
            .await
            .expect("snapshot while scheduled on interrupted session");
        assert_eq!(
            still_held_scheduled.queued_sends.len(),
            1,
            "due scheduled message must also wait behind an interrupted Error turn"
        );

        // 3. Once the previous turn finishes normally (`Idle` + final Agent message),
        // the queued message automatically dispatches.
        {
            let mut conn = vibex_db::open_database(&runtime.config().database_path)
                .expect("open test database");
            vibex_db::TimelineRepository::append(
                &mut conn,
                &session.id,
                vibex_core::TimelineSource::Agent,
                TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                    text: "previous turn completed".to_string(),
                    is_final: true,
                }),
                None,
                None,
                vibex_core::TimelineRedactionState::None,
            )
            .expect("append final agent answer");
            vibex_db::SessionRepository::update_state(&conn, &session.id, AgentSessionState::Idle)
                .expect("set session idle");
        }
        session.state = AgentSessionState::Idle;
        session.updated_at_ms = unix_timestamp_ms();
        let _ = runtime
            .events
            .send(DesktopEvent::SessionUpdated(session.clone()));

        let mut drained = false;
        for _ in 0..40 {
            let snap = bridge.sidebar_organization().await.expect("poll snapshot");
            if snap.queued_sends.is_empty() {
                drained = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            drained,
            "queued message should dispatch once the recovered turn completes normally"
        );

        let _ = runtime.shutdown().await;
    }
}

// ---------------------------------------------------------------------------
// Session group presentation
// ---------------------------------------------------------------------------

/// A typed display request forwarded to the Desktop shell.
///
/// The sidebar bridge answers "what does the tree look like". This one answers
/// "may I show this team split across panes, and what did the client actually
/// render" — a different question with a different lifetime, so it gets its own
/// channel instead of overloading the organisation mutation.
pub enum SessionGroupPresentationRequest {
    /// The shell publishes what it can do. It is sent when the shell attaches
    /// and whenever a window changes what it can show.
    PublishCapability {
        capability: Box<VibexUsePresentationCapability>,
    },
    /// Create or update one group, and optionally make it the visible
    /// workspace.
    Apply {
        command: Box<GroupPresentationCommand>,
        reply: oneshot::Sender<VibexResult<GroupPresentationReply>>,
    },
    /// Remove one group's presentation. Sessions and tasks are untouched.
    Dissolve {
        group_id: SessionGroupId,
        reply: oneshot::Sender<VibexResult<bool>>,
    },
}

/// Bridge between the runtime's presentation requests and the running shell.
///
/// The capability is cached rather than forwarded, because `vibex_discover`
/// must answer without waiting for a frame to render. A shell that has never
/// attached leaves the cached value at its "no client" default, which is the
/// honest answer for a headless runtime.
#[derive(Default)]
pub struct SessionGroupPresentationBridge {
    sender: Mutex<Option<mpsc::UnboundedSender<SessionGroupPresentationRequest>>>,
    capability: Mutex<VibexUsePresentationCapability>,
}

fn presentation_unavailable() -> VibexError {
    VibexError::capability(
        "presentation_unavailable",
        "no connected client can present a session group",
    )
}

impl SessionGroupPresentationBridge {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Claims the bridge for a Desktop shell. A later attach replaces the
    /// earlier one so a restarted shell takes over cleanly.
    pub fn attach(&self) -> mpsc::UnboundedReceiver<SessionGroupPresentationRequest> {
        let (sender, receiver) = mpsc::unbounded_channel();
        *self
            .sender
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(sender);
        receiver
    }

    /// Detaches without answering outstanding requests. A shell that goes away
    /// must not keep pretending it can present.
    pub fn detach(&self) {
        *self
            .sender
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
        *self
            .capability
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = VibexUsePresentationCapability::default();
    }

    pub fn capability(&self) -> VibexUsePresentationCapability {
        self.capability
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Records what the connected shell can do.
    pub fn publish_capability(&self, capability: VibexUsePresentationCapability) {
        *self
            .capability
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = capability;
    }

    /// Whether a shell is attached right now.
    pub fn is_attached(&self) -> bool {
        self.sender
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    /// Applies one group command and waits for the shell's answer.
    ///
    /// A shell that stopped answering reports `presentation_unavailable`
    /// rather than a success the client never confirmed.
    pub async fn apply(
        &self,
        command: GroupPresentationCommand,
    ) -> VibexResult<GroupPresentationReply> {
        let (reply, response) = oneshot::channel();
        let sender = self
            .sender
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .ok_or_else(presentation_unavailable)?;
        sender
            .send(SessionGroupPresentationRequest::Apply {
                command: Box::new(command),
                reply,
            })
            .map_err(|_| presentation_unavailable())?;
        match tokio::time::timeout(SHELL_RESPONSE_TIMEOUT, response).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) | Err(_) => Ok(GroupPresentationReply {
                state: vibex_core::PresentationState::Deferred,
                revision: 0,
                reason: Some(VibexUseUnavailableReason::NoShell),
                message: Some(
                    "the desktop shell did not confirm the layout; the group stays available"
                        .to_string(),
                ),
                applied_layout: None,
            }),
        }
    }

    /// Asks the shell to drop one group's presentation.
    pub async fn dissolve(&self, group_id: &SessionGroupId) -> VibexResult<bool> {
        let (reply, response) = oneshot::channel();
        let sender = self
            .sender
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .ok_or_else(presentation_unavailable)?;
        sender
            .send(SessionGroupPresentationRequest::Dissolve {
                group_id: group_id.clone(),
                reply,
            })
            .map_err(|_| presentation_unavailable())?;
        match tokio::time::timeout(SHELL_RESPONSE_TIMEOUT, response).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) | Err(_) => Err(presentation_unavailable()),
        }
    }
}

#[cfg(test)]
mod materialization_tests {
    use super::*;

    #[test]
    fn materialize_sidebar_mutation_persists_large_data_images_to_clipboard_bucket() {
        let home = tempfile::tempdir().expect("temp home dir");
        // > 4 KiB payload so base64 data URI exceeds the legacy 4096-char bound.
        let mut png_bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png_bytes.extend((0..6_000).map(|idx| (idx % 251) as u8));
        let encoded = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
        let data_uri = format!("data:image/png;base64,{encoded}");
        assert!(data_uri.len() > 4_096);

        let mut enqueue = RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
            session_id: "sess-1".into(),
            text: "look at this".into(),
            attachments: vec![
                MessageAttachment {
                    label: "粘贴的图片.png".into(),
                    mime_type: None,
                    uri: Some(data_uri.clone()),
                    inline_text_offset: Some(0),
                },
                MessageAttachment {
                    label: "notes.txt".into(),
                    mime_type: Some("text/plain".into()),
                    uri: Some("file:///workspace/notes.txt".into()),
                    inline_text_offset: None,
                },
            ],
            mentions: Vec::new(),
            desired_runtime: None,
        };

        materialize_sidebar_mutation_data_image_attachments(home.path(), &mut enqueue);

        let RemoteSidebarOrganizationMutation::EnqueueQueuedSend { attachments, .. } = &enqueue
        else {
            unreachable!();
        };
        let uri = attachments[0]
            .uri
            .as_deref()
            .expect("image attachment should have materialized file URI");
        let path = vibex_core::local_path_from_file_uri(uri)
            .expect("materialized URI should be a file:// URI");
        assert!(
            path.starts_with(home.path().join("clipboard-attachments")),
            "expected file inside clipboard-attachments, got {}",
            path.display()
        );
        assert_eq!(attachments[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(
            std::fs::read(&path).expect("materialized file should be readable"),
            png_bytes
        );
        assert_eq!(
            attachments[1].uri.as_deref(),
            Some("file:///workspace/notes.txt"),
            "non-data attachment should remain untouched"
        );

        // Editing or scheduling with the same bytes reuses the exact content-addressed path.
        let mut edit = RemoteSidebarOrganizationMutation::SetQueuedSend {
            session_id: "sess-1".into(),
            message_id: 1,
            text: "updated".into(),
            attachments: vec![MessageAttachment {
                label: "粘贴的图片.png".into(),
                mime_type: Some("image/png".into()),
                uri: Some(data_uri),
                inline_text_offset: Some(0),
            }],
            mentions: Vec::new(),
        };
        materialize_sidebar_mutation_data_image_attachments(home.path(), &mut edit);
        let RemoteSidebarOrganizationMutation::SetQueuedSend {
            attachments: edit_attachments,
            ..
        } = &edit
        else {
            unreachable!();
        };
        assert_eq!(edit_attachments[0].uri.as_deref(), Some(uri));
    }

    #[test]
    fn persist_inline_data_image_enforces_private_permissions_and_repairs_truncated_files() {
        let home = tempfile::tempdir().expect("temp home dir");
        let bucket = home.path().join("clipboard-attachments");
        fs::create_dir_all(&bucket).expect("create bucket");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&bucket, fs::Permissions::from_mode(0o755))
                .expect("seed loose bucket mode");
        }

        let png_bytes = vec![
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H',
            b'D', b'R',
        ];
        let digest = Sha256::digest(&png_bytes);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        let expected_destination = bucket.join(format!("clipboard-image-{hex}.png"));
        // Pre-seed a 0-byte file to simulate a crashed/interrupted previous write.
        fs::write(&expected_destination, b"").expect("seed empty file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&expected_destination, fs::Permissions::from_mode(0o644))
                .expect("seed loose file mode");
        }

        let encoded = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
        let data_uri = format!("data:image/png;base64,{encoded}");

        let (persisted_path, mime) =
            persist_inline_data_image(home.path(), &data_uri).expect("should repair 0-byte file");
        assert_eq!(persisted_path, expected_destination);
        assert_eq!(mime, "image/png");
        assert_eq!(
            fs::read(&persisted_path).expect("repaired file should be readable"),
            png_bytes
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let bucket_mode = fs::metadata(&bucket)
                .expect("bucket meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(bucket_mode, 0o700, "bucket directory must be 0700");
            let file_mode = fs::metadata(&persisted_path)
                .expect("image meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(file_mode, 0o600, "persisted image file must be 0600");
        }

        // Also verify a partially truncated file is atomically repaired.
        fs::write(&expected_destination, &png_bytes[..4]).expect("seed truncated file");
        let (repaired_path, _) = persist_inline_data_image(home.path(), &data_uri)
            .expect("should repair truncated file");
        assert_eq!(repaired_path, expected_destination);
        assert_eq!(
            fs::read(&repaired_path).expect("repaired truncated file"),
            png_bytes
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let file_mode = fs::metadata(&repaired_path)
                .expect("repaired meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(file_mode, 0o600, "repaired image file must be 0600");
        }

        let leftover_temps: Vec<_> = fs::read_dir(&bucket)
            .expect("read bucket dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "no leftover .tmp. files should remain in clipboard-attachments"
        );
    }

    #[test]
    fn materialize_data_image_attachments_encodes_rfc8089_file_uri_for_special_paths() {
        let base = tempfile::tempdir().expect("temp base dir");
        #[cfg(unix)]
        let special_segment = "user home #1 100% ?q 截图";
        #[cfg(not(unix))]
        let special_segment = "user home #1 100% 截图";
        let home = base.path().join(special_segment);
        fs::create_dir_all(&home).expect("create special home dir");

        let png_bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
        let digest = Sha256::digest(&png_bytes);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        let expected_destination = home
            .join("clipboard-attachments")
            .join(format!("clipboard-image-{hex}.png"));

        let encoded = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
        let mut attachments = vec![MessageAttachment {
            label: "截图.png".into(),
            mime_type: None,
            uri: Some(format!("data:image/png;base64,{encoded}")),
            inline_text_offset: None,
        }];

        materialize_data_image_attachments(&home, &mut attachments);

        let uri = attachments[0]
            .uri
            .as_deref()
            .expect("materialized URI should be present");
        assert!(
            uri.starts_with("file:///"),
            "expected RFC-8089 file:/// URI, got {uri}"
        );
        assert!(uri.contains("%20"), "spaces must be percent-encoded: {uri}");
        assert!(uri.contains("%23"), "'#' must be percent-encoded: {uri}");
        assert!(uri.contains("%25"), "'%' must be percent-encoded: {uri}");
        assert!(
            !uri.contains('#') && !uri.contains('?') && !uri.contains(' '),
            "materialized URI must not contain raw '#', '?', or space: {uri}"
        );

        let decoded = vibex_core::file_uri::local_path_from_file_uri(uri)
            .expect("RFC-8089 file URI must round-trip via local_path_from_file_uri");
        assert_eq!(decoded, expected_destination);
        assert_eq!(
            fs::read(&decoded).expect("round-tripped destination must be readable"),
            png_bytes
        );

        let relative_path = Path::new("relative-home/clipboard #1 %25.png");
        let relative_uri = file_uri_from_local_path(relative_path)
            .expect("relative path should resolve into RFC-8089 file URI");
        assert!(relative_uri.starts_with("file:///"));
        let decoded_relative = vibex_core::file_uri::local_path_from_file_uri(&relative_uri)
            .expect("relative file URI should round-trip");
        assert_eq!(
            decoded_relative,
            std::env::current_dir()
                .expect("current_dir")
                .join(relative_path)
        );
    }

    #[tokio::test]
    async fn headless_bridge_publishes_database_side_chat_links_without_ui_state() {
        use crate::DesktopRuntimeFacade as _;

        let temp_dir = tempfile::tempdir().expect("temp dir should create");
        let repo = temp_dir.path().join("repo-side-chat");
        std::fs::create_dir_all(&repo).expect("repo dir");

        let mut config = crate::DesktopRuntimeConfig::isolated_test(temp_dir.path().join("home"));
        config.remote_gateway.service.enabled = false;
        let runtime = crate::DesktopRuntime::start(config)
            .await
            .expect("test runtime should start");
        let (project, workspace) = runtime
            .workspace()
            .open(&vibex_core::OpenWorkspaceRequest {
                root_path: repo.to_string_lossy().to_string(),
                mode: None,
            })
            .expect("open repo");

        let parent_id = VibexSessionId::new();
        let side_chat_id = VibexSessionId::new();
        {
            let conn = vibex_db::open_database(runtime.agent().manager().database_path())
                .expect("open db");
            let now = unix_timestamp_ms();
            let make_session = |id: &VibexSessionId, title: &str| vibex_core::AgentSession {
                id: id.clone(),
                title: title.to_string(),
                project_id: project.id.clone(),
                workspace_id: workspace.id.clone(),
                workspace_root: workspace.root_path.clone(),
                workspace_mode: workspace.mode,
                agent_id: vibex_core::AgentId::parse("claude").expect("agent id"),
                state: AgentSessionState::Idle,
                safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: now,
                updated_at_ms: now,
                last_message_at_ms: now,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: Default::default(),
                transport: vibex_core::SessionTransport::Acp,
                terminal: None,
            };
            vibex_db::SessionRepository::insert(&conn, &make_session(&parent_id, "Main chat"))
                .expect("insert parent");
            vibex_db::SessionRepository::insert(&conn, &make_session(&side_chat_id, "侧聊"))
                .expect("insert side chat");
            vibex_db::SessionSideChatRepository::link(&conn, &side_chat_id, &parent_id)
                .expect("link side chat");
        }

        runtime.start_headless_sidebar_organization_bridge();

        let snapshot = runtime
            .sidebar_organization_bridge()
            .sidebar_organization()
            .await
            .expect("headless bridge should answer snapshot");
        assert!(
            snapshot
                .side_chat_session_ids
                .iter()
                .any(|id| id == side_chat_id.as_str()),
            "headless snapshot must advertise SQLite side-chat ids even when desktop-ui-state.json has none"
        );
        assert_eq!(
            snapshot
                .side_chat_parents
                .get(side_chat_id.as_str())
                .map(String::as_str),
            Some(parent_id.as_str()),
            "headless snapshot must advertise SQLite side-chat parent mappings"
        );

        runtime.shutdown().await.expect("shutdown");
    }

    #[test]
    fn headless_mutation_skips_session_list_for_project_and_workspace_reorders() {
        let project_move = RemoteSidebarOrganizationMutation::MoveItems {
            items: vec![vibex_core::RemoteSidebarItemRef {
                kind: RemoteSidebarItemKind::Project,
                id: "proj-b".to_string(),
            }],
            anchor: Some(vibex_core::RemoteSidebarItemRef {
                kind: RemoteSidebarItemKind::Project,
                id: "proj-a".to_string(),
            }),
            position: vibex_core::RemoteSidebarDropPosition::Before,
            project_id: None,
        };
        assert!(!headless_mutation_requires_session_list(&project_move));

        let workspace_move = RemoteSidebarOrganizationMutation::MoveWorkspaces {
            project_id: "proj-a".to_string(),
            workspace_ids: vec!["ws-b".to_string()],
            anchor_workspace_id: Some("ws-a".to_string()),
            position: vibex_core::RemoteSidebarDropPosition::Before,
        };
        assert!(!headless_mutation_requires_session_list(&workspace_move));

        let session_move = RemoteSidebarOrganizationMutation::MoveItems {
            items: vec![vibex_core::RemoteSidebarItemRef {
                kind: RemoteSidebarItemKind::Session,
                id: "sess-b".to_string(),
            }],
            anchor: Some(vibex_core::RemoteSidebarItemRef {
                kind: RemoteSidebarItemKind::Session,
                id: "sess-a".to_string(),
            }),
            position: vibex_core::RemoteSidebarDropPosition::Before,
            project_id: None,
        };
        assert!(headless_mutation_requires_session_list(&session_move));
    }
}
