//! Bridge between the remote service and the running Desktop shell for the
//! sidebar tree.
//!
//! The sidebar organization lives in the Desktop's UI state, which the shell
//! holds in memory and persists on its own schedule. Serving compact clients
//! from the file behind the shell's back would let the two writers clobber each
//! other, so requests are forwarded to the shell instead: it answers from the
//! same state it renders, and applies changes exactly as a local drag would.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use sha2::{Digest as _, Sha256};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use vibex_core::{
    GroupPresentationCommand, GroupPresentationReply, MessageAttachment, ProjectRecord,
    RemoteSidebarOrganizationMutation, RemoteSidebarOrganizationSnapshot, RequestId,
    SessionGroupId, VibexError, VibexResult, VibexSessionId, VibexUsePresentationCapability,
    VibexUseUnavailableReason, WorkspaceRecord,
};
use vibex_desktop_model::{SidebarMutationOutcome, SidebarOrganizationView, UiStateStore};
use vibex_remote::{RemoteGateway, RemoteSidebarOrganizationSource};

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

fn load_headless_sidebar_view(
    store: &UiStateStore,
    workspaces: &[(ProjectRecord, WorkspaceRecord)],
) -> VibexResult<(
    vibex_desktop_model::DesktopUiStateV1,
    SidebarOrganizationView,
)> {
    let loaded = store.load_read_only().map_err(sidebar_state_error)?;
    let mut view = SidebarOrganizationView::from_desktop_ui_state(&loaded.state);
    complete_workspace_order(&mut view, workspaces);
    view.refresh_revision();
    Ok((loaded.state, view))
}

const MAX_QUEUED_INLINE_IMAGE_BYTES: usize = 32 * 1024 * 1024;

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
    std::fs::create_dir_all(&bucket).ok()?;
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    let destination = bucket.join(format!("clipboard-image-{hex}.{extension}"));
    if !destination.exists() {
        std::fs::write(&destination, &bytes).ok()?;
    }
    Some((destination, mime))
}

/// Persists inline `data:image/...;base64,...` attachments into the host's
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
        let Some((path, mime)) = persist_inline_data_image(home_dir, uri) else {
            continue;
        };
        attachment.uri = Some(format!("file://{}", path.to_string_lossy()));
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

async fn apply_headless_sidebar_mutation(
    ui_state_path: &PathBuf,
    agent: &crate::AgentHandle,
    workspace: &crate::WorkspaceHandle,
    gateway: &RemoteGateway,
    mut mutation: RemoteSidebarOrganizationMutation,
    expected_revision: Option<u64>,
) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
    if let Some(home_dir) = ui_state_path.parent() {
        materialize_sidebar_mutation_data_image_attachments(home_dir, &mut mutation);
    }
    let store = UiStateStore::new(ui_state_path);
    let workspaces = workspace.list().unwrap_or_default();
    let (mut state, mut view) = load_headless_sidebar_view(&store, &workspaces)?;
    if expected_revision.is_some_and(|revision| revision != view.revision) {
        return Err(VibexError::validation(
            "remote_sidebar_organization_stale_revision",
            "the sidebar changed since this client rendered it",
        ));
    }
    let sessions = match &mutation {
        RemoteSidebarOrganizationMutation::SetFolderCollapsed { .. }
        | RemoteSidebarOrganizationMutation::SetProjectCollapsed { .. }
        | RemoteSidebarOrganizationMutation::SetWorkspaceCollapsed { .. }
        | RemoteSidebarOrganizationMutation::SetGroupCollapsed { .. }
        | RemoteSidebarOrganizationMutation::SetScheduledSend { .. }
        | RemoteSidebarOrganizationMutation::SetQueuedSend { .. }
        | RemoteSidebarOrganizationMutation::RemoveQueuedSend { .. }
        | RemoteSidebarOrganizationMutation::SetQueuePaused { .. }
        | RemoteSidebarOrganizationMutation::SetQueueManual { .. }
        | RemoteSidebarOrganizationMutation::EnqueueQueuedSend { .. }
        | RemoteSidebarOrganizationMutation::MoveQueuedSend { .. }
        | RemoteSidebarOrganizationMutation::SendQueuedSendNow { .. } => Vec::new(),
        _ => agent.list_sessions(false).await?,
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
        return Ok(view.to_remote());
    }
    match &mutation {
        RemoteSidebarOrganizationMutation::RemoveQueuedSend {
            session_id,
            message_id,
        } => {
            state
                .composer
                .queue
                .retain(|entry| !(entry.session_id == *session_id && entry.id == *message_id));
        }
        RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
            session_id,
            text,
            attachments,
            mentions,
            desired_runtime,
        } => {
            let desired_runtime = desired_runtime
                .clone()
                .or_else(|| {
                    VibexSessionId::parse(session_id)
                        .ok()
                        .and_then(|id| agent.runtime_selection().get_selection_state(&id).ok())
                        .map(|selection| selection.desired)
                })
                .or_else(|| state.composer.default_runtime_selection.clone());
            let Some(desired_runtime) = desired_runtime else {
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
            state
                .composer
                .queue
                .push(vibex_desktop_model::ComposerQueueEntry {
                    id,
                    session_id: session_id.clone(),
                    desired_runtime,
                    text: text.clone(),
                    attachments: attachments.clone(),
                    mentions: mentions.clone(),
                    command: None,
                    scheduled_at_ms: None,
                    dispatch_key: Some(format!("queued:{}", RequestId::new().as_str())),
                });
        }
        RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
            session_id,
            text,
            attachments,
            mentions,
            scheduled_at_ms,
            desired_runtime,
        } => {
            let desired_runtime = desired_runtime
                .clone()
                .or_else(|| {
                    VibexSessionId::parse(session_id)
                        .ok()
                        .and_then(|id| agent.runtime_selection().get_selection_state(&id).ok())
                        .map(|selection| selection.desired)
                })
                .or_else(|| state.composer.default_runtime_selection.clone());
            let Some(desired_runtime) = desired_runtime else {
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
            state
                .composer
                .queue
                .push(vibex_desktop_model::ComposerQueueEntry {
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
        }
        _ => {}
    }
    view.apply_to_desktop_ui_state(&mut state);
    store.save(&state).map_err(sidebar_state_error)?;
    let _ = gateway.publish_sidebar_invalidation();
    let (_, refreshed) = load_headless_sidebar_view(&store, &workspaces)?;
    Ok(refreshed.to_remote())
}

/// Spawns a file-backed responder on [`SidebarOrganizationBridge`] for runtimes
/// running without an attached Desktop shell (such as `vibex-server` over SSH
/// or a TUI authority seat).
///
/// The process holds the runtime home lock, so `<home>/desktop-ui-state.json`
/// has no competing Desktop writer. Serving and mutating that file directly
/// keeps remote Desktop, mobile, and TUI clients aligned with the host's real
/// folder tree and project ordering.
pub(crate) fn spawn_headless_sidebar_organization_bridge(
    bridge: Arc<SidebarOrganizationBridge>,
    ui_state_path: PathBuf,
    agent: crate::AgentHandle,
    workspace: crate::WorkspaceHandle,
    gateway: RemoteGateway,
) -> JoinHandle<()> {
    let mut requests = bridge.attach();
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            match request {
                SidebarOrganizationRequest::Snapshot { reply } => {
                    let store = UiStateStore::new(&ui_state_path);
                    let workspaces = workspace.list().unwrap_or_default();
                    let outcome = load_headless_sidebar_view(&store, &workspaces)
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
                        *mutation,
                        expected_revision,
                    )
                    .await;
                    let _ = reply.send(outcome);
                }
            }
        }
    })
}

impl SidebarOrganizationBridge {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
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
        match tokio::time::timeout(SHELL_RESPONSE_TIMEOUT, response).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) | Err(_) => Err(shell_unavailable()),
        }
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
        let path_str = uri
            .strip_prefix("file://")
            .expect("materialized URI should be a file:// URI");
        let path = PathBuf::from(path_str);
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
}
