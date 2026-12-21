# Workspace, Editor, Git & Shared Workflow State

Contracts for disk-watching open editor tabs, workspace state scoping across
projects and sessions, shared Agent/File/Git/Terminal/Management controllers,
and current-worktree Changes lifecycle and conflict projection.

## Scenario: Open Editor Files Follow The Disk

### 1. Scope / Trigger

- Trigger: changing how an open editor tab reacts to that file being rewritten
  or removed by an Agent, a formatter, or another editor; changing the file
  watcher, its registration set, or the conflict-recovery controls.

### 2. Signatures

```rust
// apps/desktop/src/file_watch.rs
pub struct WatchTargets { /* editor key -> canonical file path */ }
pub enum WatchEventKind { Changed, Removed }
pub struct WatchEvent { pub path: PathBuf, pub kind: WatchEventKind }
pub fn route(targets: &WatchTargets, batch: Vec<WatchEvent>)
    -> BTreeMap<String, WatchEventKind>;

// apps/desktop/src/code_workbench.rs
fn file_watch_targets(&self) -> WatchTargets;
fn sync_file_watch(&mut self, cx: &mut Context<Self>);
pub(crate) fn reload_editor_from_disk(
    &mut self,
    path: String,
    window: &mut Window,
    cx: &mut Context<Self>,
);
```

### 3. Contracts

- One `notify` watcher per `CodeWorkbench`, registering each target's **parent
  directory** non-recursively. A watch on the file itself goes silent when an
  editor saves by replacing the inode; the directory watch survives the swap.
- The watched set is derived from `self.editors.buffers` joined against
  `local_workspace_root`, and excludes absolute out-of-project paths (read-only
  previews). It is reconciled after an open, a close, a rename, a workspace
  switch, and a remote-backend attach/detach. `clear_backend` and
  `apply_workspace` drop the watcher outright: the files it describes belong to
  a client or workspace that is no longer on screen.
- Raw platform events are debounced for 120 ms on a dedicated thread and
  collapsed per path. `Access(Open|Close(Read))` is dropped (a Linux read would
  otherwise re-trigger the watcher); a removal followed by a creation or write
  in one burst is `Changed`, because it describes one atomic save.
- The workbench re-reads through `FileBackend::read_file`, not `std::fs`, so the
  result carries the authoritative `content_revision`. Only `file_path_missing`
  means deleted; every other read error leaves the buffer untouched and is
  logged at `debug`.
- Conflict rules, in this order:
  1. `pending_save.is_some()` — ignore. This buffer's own write is in flight and
     its completion is the newer truth.
  2. Same `content_revision` — ignore. A metadata-only touch is not a change.
  3. Dirty buffer — keep the local text, set `EditorExternalState::Changed`, and
     report a warning hint. Never overwrite unsaved work.
  4. Clean buffer — accept the disk content, replace the editor text, preserve
     the caret line/column clamped to the new text, restart the Markdown scan for
     a Markdown preview, and persist recovery.
- `EditorState::set_value` needs a `Window`, and the watcher task has none. The
  buffer is updated immediately and the editor is repainted from
  `pending_editor_refresh` on the next paint, deferred so an editor is never
  rewritten mid-render.
- A deletion keeps the content in the buffer (`mark_deleted`) and surfaces
  `Deleted - recovery buffer`; it is never silently emptied. Dirty and clean
  buffers both keep their text.
- The conflict state always has an explicit way out: the editor toolbar shows a
  `Reload from disk` control while `external_conflict` is true. Reload discards
  local text via `EditorBufferModel::accept_external`, which refuses while a save
  is pending.
- Watched-file news is a warning hint, not an error hint: it is information
  about a tab, not a failed action the reader took.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Clean buffer, file rewritten | Buffer follows the new content; stays clean |
| Dirty buffer, file rewritten | Local text kept; `External conflict` status; warning hint |
| Buffer saving, file event arrives | Ignored; the save result wins |
| Metadata-only change (`chmod`, same bytes written) | No repaint, no hint |
| File removed | `Deleted - recovery buffer`; content retained |
| Read error other than `file_path_missing` | Buffer untouched; `debug` log only |
| Absolute out-of-project path | Not watched (read-only preview) |
| Paired remote runtime | Watcher released; no local watch of another machine's files |
| Platform watcher unavailable | `debug` log; tabs stay read-on-open, no panic |

### 5. Good/Base/Bad Cases

- Good: an Agent rewrites `src/lib.rs` under a clean tab, the tab shows the new
  text, the caret stays on the same line, and the file still shows `Saved`.
- Base: a dirty tab whose file changed shows `External conflict` and offers
  `Reload from disk`; the reader chooses.
- Bad: auto-replacing a dirty buffer, reporting a deleted-but-recreated file as
  deleted, treating a failed read as a deletion, or leaving a watch registered
  after switching to a workspace or runtime it does not describe.

### 6. Tests Required

- `file_watch` unit tests cover burst collapsing, read-access filtering,
  removal-then-recreation, rename, directory deduplication, routing by editor
  key, and routing a removed path.
- `apps/desktop/src/code_workbench/file_panel_tests.rs` covers, against a real
  isolated runtime: a clean buffer following a rewrite, a dirty buffer keeping
  its text as a conflict, `reload_editor_from_disk` replacing local text, a
  deleted file keeping recoverable content, and a save not conflicting with
  itself.
- Run `cargo test -p vibex-desktop --lib --locked` and
  `cargo clippy -p vibex-desktop --all-targets --locked`.

### 7. Wrong vs Correct

```rust
// Wrong: re-read from the watcher task and jump the reader to line 1.
input.update(cx, |state, cx| state.set_value(content, cx));

// Correct: update the model now; repaint from a paint that has a window and
// restore the caret against the new text.
buffer.observe_external(file);
self.pending_editor_refresh.insert(path);
```

## Scenario: Desktop Workspace State Scope

### 1. Scope / Trigger

- Trigger: changing what a session restores when it is selected — the right
  rail, the integrated panel, the multi-tab preview — or adding or reading
  `WorkbenchUiState.workspace_state_scope`, `WorkspaceLayoutState`, or
  `PreviewUiState.layout_scopes`.
- Switching a scope parks its column instead of clearing it, and the
  `WorkspaceStateScope` setting decides what a scope is.

### 2. Signatures

```rust
WorkspaceStateScope { Project, Session, Group } // WorkbenchUiState.workspace_state_scope

WorkspaceLayoutState {
    right_rail_visible: bool,
    right_rail_width: f32,
    right_rail_activity_id: Option<String>,
    preview_visible: bool,
    preview_width: f32,
}

DesktopUiStateV1 {
    workspace_layouts: BTreeMap<String, WorkspaceLayoutState>, // parked, by scope key
    preview: PreviewUiState,
    ..
}
PreviewUiState {
    layout: PreviewState,
    layout_scopes: BTreeMap<String, PreviewState>, // parked, by scope key
    ..
}

CodeWorkbenchPersistedState {
    preview: PreviewState,
    preview_layouts: BTreeMap<String, PreviewState>,
    ..
}

CodeWorkbench::sync_workspace(backend, workspace_id, root, state_owner: Option<String>, cx)
CodeWorkbench::restore_persisted_state(preview, state_owner, parked_previews, recovery, workspace_id, ..)
CodeWorkbench::reset_state_scopes(state_owner: Option<String>, cx)

VibexWorkbench::workspace_state_owner(session: &AgentSession) -> String
VibexWorkbench::switch_workspace_layout_owner(owner: Option<String>, cx)
VibexWorkbench::set_workspace_state_scope(scope: WorkspaceStateScope, cx)
```

### 3. Contracts

- One key scopes the whole right-hand column. In `Project` scope the key is the
  session's project checkout (`AgentSession::workspace_id`); in `Session` scope
  it is the session id; in `Group` scope it is `group:<group id>` for a group
  member and the checkout otherwise. A session the ad-hoc split shows falls back
  to its checkout even when it is a group member: the split may hold several
  Worktrees, and it is the host on screen for that session. `None` means no session owns the column, and a
  workspace change then resets it instead of parking it.
- Project scope is per checkout, not per project. Preview tabs, expanded
  directories, and Git filters are relative to the checkout root, so a different
  worktree of the same project keeps its own column while the sessions of one
  checkout share it.
- Scoped state is: right rail visibility, width, and selected activity; preview
  panel visibility and width; the multi-tab preview layout; and the integrated
  panel presentation — selected file, Git, and terminal, the Git view mode and
  history filter, the Git change selection and expanded trees, the file-tree
  expansions and selected directory, and the file/Git list scroll offsets.
- The live values stay in the fields that already own them
  (`ui_state.workbench.right_rail_visible`, `ui_state.right_rail.selected_activity_id`,
  `ui_state.preview.layout`, `CodeWorkbench::preview`, ...). The parked maps hold
  the other scopes; `layout_scopes` never contains the live owner's key.
- Switching scope parks the live column under the outgoing key and adopts the
  incoming one. No tab is closed and no selection is dropped by the switch.
- `sync_workspace` compares the owner even when the workspace is unchanged,
  because two sessions can share one workspace and still switch scope.
- A column opened while no session owned it belongs to the workspace on screen:
  the first session of that workspace adopts it when it has nothing parked of
  its own, and a parked scope always wins over it.
- The startup restore installs the persisted column under the key the state was
  saved with. Project scope falls back to the persisted selected workspace
  because the session list is still empty on the first frame.
- Changing the setting re-keys. Parked columns were keyed by the previous scope,
  so none of them can be matched under the new one and they are dropped; the
  live column stays on screen and becomes the selected session's state.
- Parking clears `fullscreen_tab_id`: fullscreen is panel view state, not scope
  state.
- Loaded status, history, diffs, and file entries are **not** scoped. They belong
  to the workspace on screen and every scope looking at it shares them; a
  restored expanded directory only triggers its own listing load.
- Tab-keyed surfaces (diff and commit list state, reveal requests, preview
  errors) are cleared on every scope change. `schedule_restore_hydration`
  re-reads the adopted layout's files, diffs, commits, and terminals, and a
  hydration pass queued for a previous scope is discarded
  (`preview_layout_generation`) instead of opening the previous scope's files.
- An empty scope is not parked: a preview with no tabs and a panel with nothing
  selected, expanded, or scrolled is dropped, and a right-hand column with both
  panels hidden is dropped. Parked maps are bounded to `SCOPED_LAYOUT_LIMIT`.
- A parked preview remembers its workspace, so a file rename or delete updates
  the live preview and the parked previews of the current workspace only. The
  association is in-memory; a restored layout records it again when it is next
  parked.
- Persisting writes the live preview under its owner plus every parked preview,
  and every parked right-hand column, so a restart restores each scope.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Persisted state without `layoutScopes` or `workspaceLayouts` | Decode with empty maps |
| Parked key that is blank, a preview with no tabs, or a column with both panels hidden | Dropped during normalization |
| Parked preview with unpinned temporary tabs | Temporary tabs dropped on persist, as for the live layout |
| More parked layouts than `SCOPED_LAYOUT_LIMIT` | Drop the layouts whose newest tab is oldest |
| Parked preview references a deleted session or workspace | `cleanup_stale_ids` drops the layout |
| Parked preview references a deleted terminal | That terminal tab is dropped and the layout re-normalized |
| Parked column references a deleted session or workspace | `cleanup_stale_ids` drops the column |
| No selected session, workspace changes | Clear the live column; park nothing |
| Owner unchanged but the workspace changed | Keep the parked column for the next switch back and show an empty one |
| The scope setting changes | Drop every parked column, keep the live one under the new key |
| File renamed or deleted in the current workspace | Update the live preview and the parked previews of that workspace only |

### 5. Good/Base/Bad Cases

- Good: with Per project, two sessions of one checkout share the rail, the panel
  selection, and the preview tabs; with Per session, each session restores its
  own.
- Good: expanded directories, Git history filters, and list scroll offsets come
  back with the session that set them.
- Good: a file opened while no session is selected is still open after the first
  session of that workspace is selected.
- Base: a session that never opened the column shows the empty preview state and
  the default panels.
- Bad: resetting the column on every session switch; scoping loaded status,
  history, or diffs so two sessions of one workspace disagree about the
  workspace; re-keying parked columns silently when the setting changes; or
  carrying a column into another checkout.

### 6. Tests Required

- `cargo test -p vibex-desktop-model --locked` covers the scope enum, layout
  scope JSON round-trip and legacy decode, normalization and limits, and stale
  session/workspace/terminal cleanup.
- `cargo test -p vibex-desktop --locked --lib preview_layout` covers park/adopt
  across scopes, persisted state carrying every layout, unowned adoption, and
  rename and delete staying inside the parked previews of the current workspace.
- `cargo fmt --all -- --check` before commit.

### 7. Wrong vs Correct

#### Wrong

```rust
// Every session switch closes the previous scope's column.
self.preview = PreviewState::default();
self.ui_state.workbench.right_rail_visible = false;
```

#### Correct

```rust
self.park_state_layout();
self.state_owner = state_owner;
let parked = self.take_parked_state_layout();
self.preview = parked.preview;
self.apply_panel_presentation(parked.panel);
```

## Scenario: Shared Agent/File/Git Workflow Controller And Safe Remote Projection

### 1. Scope / Trigger

- Trigger: the native desktop and the native mobile client need the same Agent
  timeline, approval, file editor, and Git review behavior over either
  `NativeBackend` or `WebRemoteBackend`.
- The shared controller lives in `vibex-ui`; it may depend on
  `desktop-model` projections but must not depend on `DesktopRuntime`, HTTP
  envelopes, or provider-native payloads.

### 2. Signatures

```rust
AgentFileGitController::from_facade(&BackendFacade)
AgentWorkflowController::begin_session_load(session_id) -> AgentSessionLoadTicket
AgentWorkflowController::load_session(ticket) -> BackendFuture<AgentSessionSnapshot>
FileWorkflowController::begin_save_active() -> FileSaveOperation
FileWorkflowController::save_file(operation) -> BackendFuture<FileSaveOutcome>
FileWorkflowView { selected_path, active_file, editor_content, editor_base_revision, status, conflict }
GitWorkflowController::request_commit_confirmation(message, paths)
GitWorkflowController::begin_confirmed_commit() -> GitMutationOperation
```

### 3. Contracts

- `AgentSessionLoadTicket` carries a monotonic view generation and session id;
  stale completions cannot mutate the active view. Timeline restore pages from
  sequence `0` until `has_newer=false`, with a bounded 20,000-item projection.
- Timeline live events are sequence/session fenced; gaps mark authoritative
  refetch, and reconnect/disconnect is represented separately from RPC failure.
- Pending approvals are derived from authoritative timeline items. Resolution
  requests must match an allowed response and are coalesced by request id;
  duplicate authoritative request rows project one approval surface.
- Every file selection advances the workflow generation. A read completion is
  accepted only for that generation/workspace/path, and an edit/save may use a
  buffer only when its path still matches the active file. This prevents a late
  text read or a previous text buffer from becoming active after selecting a
  binary/image file. Reopening a cached dirty path uses `observe_external` and
  projects `{editor_content, editor_base_revision}` separately from the server
  snapshot, so a read never silently overwrites local edits.
- File saves send both `FileWriteRequest.expected_revision` and the mutation
  idempotency/revision envelope. A conflict retains local text and exposes a
  redacted-metadata comparison plus an explicit server reload action.
- Shared file editing accepts only UTF-8 text up to 1 MiB. Binary, truncated,
  and larger files are read-only/unsupported in this workflow.
- Git v1 exposes only status, diff, stage, unstage, and explicitly confirmed
  commit. Push, revert, branch/worktree, and history-rewrite actions are not
  represented by the shared controller.
- Git queries and mutations are fenced before backend execution and again when
  applying the response. Mutation identity is
  `{workspace_id, view_generation, operation_id}`; matching only the workspace
  is insufficient because a late completion can otherwise finish a newer
  mutation in the same workspace. Diff/status/commit responses must also match
  the requested path/staged flag or workspace.
- `AgentFileGitCapabilities` filters the backend snapshot for this v1 surface;
  remote capability discovery also omits file move/delete. Server authorization
  remains authoritative and is never replaced by client visibility.
- Shared workflow state/view, save outcome, approval, and commit-operation
  `Debug` implementations expose ids, phases, counts, byte lengths, and stable
  error codes only. Timeline text, file contents, diff lines, approval details,
  paths selected for commit, and commit messages must not enter logs/evidence.

### 4. Validation & Error Matrix

- View generation differs -> ignore result and keep the current projection.
- Timeline page/session/sequence mismatch -> `agent_timeline_page_invalid` or
  `agent_timeline_session_mismatch`; do not render the page as authoritative.
- Timeline exceeds the bounded projection -> `agent_timeline_limit_exceeded`.
- Permission is already resolved or has a disallowed response ->
  `agent_permission_not_pending` / `agent_permission_response_not_allowed`.
- File content exceeds 1 MiB -> `file_edit_too_large`; no local mutation is
  applied.
- File CAS mismatch -> `Conflict/file_revision_conflict`; never overwrite the
  server version silently.
- File read/save response generation, workspace, or path mismatch -> ignore the
  stale read or record `file_save_response_mismatch`; never activate the wrong
  file/buffer.
- File save operation no longer matches the active generation/path/pending save
  id -> `file_save_generation_stale`; do not call the backend write, and clear
  only that inactive buffer's pending marker when its stale outcome is observed.
- Git commit without confirmation -> `git_commit_confirmation_required`.
- Stale/non-current Git query or mutation -> `git_query_generation_stale` /
  `git_mutation_generation_stale`; no backend mutation is started for the stale
  operation.
- Git diff/status/commit response target mismatch ->
  `git_diff_response_mismatch` / `git_status_response_mismatch` /
  `git_commit_response_mismatch`; clear only the matching pending operation.
- Filtered dangerous operation -> `<operation>_unsupported`, even when a wider
  native facade has that capability for another desktop surface.

### 5. Good / Base / Bad Cases

- Good: the same `AgentFileGitController` is constructed from a Native or Remote
  facade; only the backend implementation changes, while view models and
  generation rules remain identical.
- Base: runtime-selection metadata is unavailable but the authoritative Agent
  timeline still loads and renders.
- Good: selecting a binary file after a text file leaves the prior buffer cached
  but not editable, and the active status becomes `Unsupported`.
- Bad: a stale file read replaces the newly selected file, a prior Git operation
  id completes a newer mutation, a conflict retries with a new revision, or a
  Compact UI calls `delete_path` directly.

### 6. Tests Required

- Controller tests assert stale generation rejection, complete timeline paging,
  sequence-gap refetch, approval prominence/deduplication, and session mutation
  fencing.
- File fixture tests assert tree/search bounds, 1 MiB enforcement, CAS conflict,
  local/server comparison, explicit reload, stale open rejection, and binary
  read-only status. A stale-save fixture must prove the backend file was not
  written and the old pending marker was released.
- A temporary real Git repository test asserts status/diff/stage/unstage and
  confirmed commit; the test must leave no changes in the developer worktree.
- Git model tests forge a stale operation id/workspace and mismatched diff path;
  they must be rejected without reaching the backend or changing the current
  mutation.
- Sentinel Debug tests format workflow state, approval, file conflict/save, and
  commit models and assert user text/file contents/diffs/messages are absent.
- Native mobile checks compile the controller graph; remote capability tests
  assert file move/delete are not advertised; Native desktop checks exercise the
  same facade construction path.

### 7. Wrong vs Correct

```rust
// Wrong: a view calls a provider/runtime, retries a stale save blindly, or
// applies a mutation using only the workspace as its fence.
runtime.files().write(&request).await?;
send_again_with_a_new_revision_after_timeout().await?;
if operation.workspace_id == active_workspace { apply(result); }

// Correct: the controller preserves CAS and the complete mutation identity.
let operation = files.begin_save_active()?;
let outcome = files.save_file(operation.clone()).await?;
files.apply_save_outcome(&operation, Ok(outcome));
if operation.generation == generation
    && pending_operation_id == operation.operation_id
{
    git.apply_paths_mutation(&operation, result);
}
```

## Scenario: Shared Terminal And ManagementCenter Workflow

### 1. Scope / Trigger

- Trigger: the native desktop and the native mobile client need one recoverable
  Terminal surface and one compact ManagementCenter over Native/Remote Backend
  facades.
- Portable ANSI presentation is owned by `vibex-terminal-ui`; PTY/process and
  socket ownership remain in the backend. The shared controller consumes raw
  `TerminalFrameBatch` bytes and never treats provider/config payloads as UI state.

### 2. Signatures

```rust
TerminalWorkflowController::refresh(workspace_id)
TerminalWorkflowController::attach(terminal_id)
TerminalWorkflowController::poll() -> BackendFuture<bool>
TerminalWorkflowController::send_input(TerminalInput)
TerminalWorkflowController::resize(rows, cols)
TerminalRawBuffer::apply_batch(&TerminalFrameBatch)
ManagementWorkflowController::refresh()
ManagementWorkflowController::create_pairing_offer(request)
ManagementWorkflowController::cancel_pairing_offer(offer_id)
ManagementWorkflowController::revoke_device(request)
```

### 3. Contracts

- Terminal output remains raw bytes until the shared emulator consumes it. Frame
  sequence, terminal id, `reset_required`, dropped-frame count, and generation are
  all fenced before presentation; a gap/rewind clears the incremental buffer and
  rebuilds from the returned batch rather than appending across a discontinuity.
- Raw frame memory is bounded by both frame count and byte budget. Eviction is
  represented in metadata and never exposes output bytes through `Debug`.
- Terminal `list/create/attach/input/resize/close` operations require the filtered
  capability snapshot. A read-only paired device can attach and render but cannot
  send input, and a disconnected/reconnecting state never invents a local shell.
- Compact key-bar actions include Esc, Ctrl, Tab, arrows, Enter, and Backspace;
  every action has a >=44px target and is not hover-only. Ctrl latch state belongs
  to the controller, so keyboard blur does not lose the modifier.
- Host safe-area and keyboard insets reduce the visible terminal viewport. The
  controller keeps the recent output region inside that bounded visible height.
- ManagementCenter v1 projects only Agents, redacted Provider profiles, health,
  Relay status, paired devices, audit count, and short-lived pairing offers.
  Provider secrets, raw config, public keys, launch challenges, and raw audit
  payloads are not retained in shared state/debug output.
- Management section switches preserve long-lived state and require explicit
  discard when the current section is dirty. Refresh and mutation completions are
  generation/operation fenced; stale responses cannot replace a newer section.
- Pairing offers are server-generated and short-lived. Cancel/revoke actions are
  capability-gated and delegated to the authoritative runtime; Compact displays
  them as explicit touch actions.
- Remote clients may list redacted Provider profiles and health when authorized,
  while profile selection, device administration, and pairing creation remain
  unavailable unless the backend advertises the corresponding operation.

### 4. Validation & Error Matrix

- Terminal target/sequence mismatch -> `terminal_frame_target_mismatch` /
  `terminal_frame_sequence_gap`; do not append the batch.
- `reset_required` or dropped-frame increase -> rebuild the emulator before
  applying returned bytes; never claim a contiguous incremental stream.
- Raw frame count/bytes exceed budget -> evict oldest complete frames and retain
  bounded metadata.
- Input on a read-only or unavailable capability -> structured permission or
  unsupported error; no backend write is attempted.
- Dirty Management section without explicit discard -> switch returns `false`.
- Pairing/device response from an old operation -> `management_operation_stale`;
  retain the current offer/device list.
- Debug/evidence containing terminal bytes, pairing fragment/challenge, public
  key, provider secret, or raw audit text -> fail the redaction gate.

### 5. Good / Base / Bad Cases

- Good: Native and Remote controllers receive identical raw frame batches and
  produce the same provider-neutral view; only the backend transport differs.
- Good: a slow client reaches a dropped-frame gap, rebuilds, and resumes with a
  bounded raw buffer and no duplicated bytes.
- Base: Remote profile selection is unavailable and the UI renders a structured
  capability state rather than opening a local config file.
- Bad: convert terminal output to lossy UTF-8 before the emulator, create a local
  mobile shell, expose a pairing challenge in `Debug`, or let a stale health/device
  response overwrite a newer ManagementCenter generation.

### 6. Tests Required

- Portable emulator tests cover ANSI/CJK/frame projection on native and the
  platform-neutral fallback compiles without `polling`, `home`, PTY, or runtime crates.
- Terminal controller tests cover contiguous replay, rebuild/gap, bounded raw
  memory, read-only input rejection, key-bar touch discoverability, and keyboard
  viewport math.
- Management model tests cover dirty-section confirmation, capability filtering,
  profile/device/health redacted projections, pairing cancel/revoke fencing, and
  sensitive `Debug` output.
- Remote backend tests assert redacted profile/health capabilities and that device
  administration/profile selection are not advertised when unsupported.
- Run the locked Terminal/UI/Remote tests, native mobile gate, and
  workspace Rust quality gate before commit.

## Scenario: Current-Worktree Changes Lifecycle And Conflict Projection

### 1. Scope / Trigger

- Trigger: GPUI Changes or sidebar code renders managed Worktree readiness,
  merge/lifecycle actions, a target-owned conflict, or Agent assistance.
- `GitWorktreeLifecycleSnapshot` is the single authoritative input for both the
  detailed Changes surface and compact Workspace/Session identity. The view
  never owns a second operation state or infers Git completion from a toast.
- Desktop is the mutation surface. Mobile may render negotiated read-only
  lifecycle state but never expose local Worktree mutation controls.

### 2. Signatures

```text
WorktreeLifecycleView {
  workspaceId,
  managed: GitManagedWorktreeRecord?,
  readiness: GitWorktreeReadinessRecord?,
  operation: GitWorktreeOperationRecord?,
  targetOwned: bool,
  state: Working | Reviewing | Ready | Queued | Merging |
    NeedsResolution | Aborting | Archiving | Archived | Restoring |
    Discarding | Discarded | Failed | NeedsAttention
}

WorktreeLifecycleView::from_snapshot(workspaceId, snapshot)
  -> WorktreeLifecycleView?

WorktreeLifecycleConfirmation =
  Merge(GitWorktreeMergePlan)
  | Archive { request, preflight }
  | Restore { request, preflight }
  | Discard { request, preflight }
  | Continue(GitWorktreeOperationRequest)
  | Abort(GitWorktreeOperationRequest)

WorkspaceContextProjection {
  workspaceId, workspaceMode, workspaceRoot, branch,
  managedWorktreeId, gitDirty, worktreeLifecycleState
}
```

Capability contract:

```text
GitWorktreeRead             -> fetch/render lifecycle snapshot
GitWorktreeLifecycleMutate  -> readiness, merge, conflict, archive/restore/discard controls
```

### 3. Contracts

- Code Workbench loads lifecycle state on Workspace activation and with Git
  refresh. Results are fenced by the Workspace generation. If a refresh is
  already running, set one reload request and fetch again after completion;
  concurrent polling must not drop the newest state or spawn an unbounded task
  set.
- Every lifecycle snapshot, plan/preflight query, readiness update, and mutation
  completion captures the exact `{workspaceId, generation}` before dispatch and
  may change pending/error/confirmation/snapshot state only while that fence
  still matches. A Workspace switch resets the task slots and pending state;
  the old completion is ignored rather than applied to the new Workspace.
- `WorktreeLifecycleView::from_snapshot` first selects a visible operation owned
  by the current target Workspace, then a source operation. A normal checkout
  therefore has no managed header, while the same checkout still receives a
  persistent conflict/needs-attention banner when it owns the target operation.
- The Changes header shows managed branch, fixed target, readiness, dirty state,
  exact-head summary, and concrete lifecycle actions. Confirmation state stores
  typed plans/preflights, not reconstructed labels or booleans. Changed plan
  facts clear stale confirmation and require another review.
- `Queued` remains visibly actionable through `Review merge`, which requests a
  fresh typed merge plan. Reaching the front never auto-executes the previously
  confirmed plan; changed target facts require another explicit confirmation.
- Conflict rows are derived from the target-owned operation and render before
  ordinary Changes. Their typed category and binary state come from Core DTOs.
  Active conflict paths are removed from the ordinary tree and generic
  stage/commit selection; target/source version selection and stage use the
  operation-scoped Backend methods.
- Continue stays disabled until the authoritative operation has no unmerged
  entries. Continue and Abort each show a named confirmation. Abort copy states
  that only the target resolution scene is discarded and the source Worktree is
  unchanged.
- Merge conflict/needs-attention completion focuses the target Workspace's
  Changes surface. Agent assistance creates or reuses the operation-associated
  target Session, injects bounded structured context with a deterministic key,
  and uses its own task slot. It must not set global `agent_action_pending` or
  prevent unrelated Sessions from running.
- Sidebar detailed rows and compact Worktree icons consume
  `WorkspaceContextProjection.worktreeLifecycleState`. Pending/running Archive,
  Restore, and Discard keep their own labels instead of appearing as Merge.
  Unknown/ambiguous states render NeedsAttention and remain actionable through
  the detailed Changes surface.
- Rendering `GitWorktreeRead` without `GitWorktreeLifecycleMutate` is valid:
  branch/readiness/conflict state remains visible, while every mutation and its
  confirmation entry point is absent, including conflict resolution, staging,
  and Agent-assistance controls. Read-only users may still inspect conflict
  diffs and open a terminal. Capability hiding is presentation only; the Backend
  still rejects unsupported calls.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Lifecycle response belongs to an older Workspace generation | Ignore it; preserve the current Workspace snapshot. |
| Lifecycle plan/readiness/mutation completes for another Workspace ID or generation | Ignore the entire completion, including pending/error/confirmation changes; the current Workspace owns its own task state. |
| Refresh is requested while one is loading | Coalesce one follow-up load; do not lose it or run parallel unbounded loads. |
| Current checkout is neither managed nor a target | Render ordinary Changes with no lifecycle header/banner. |
| Current checkout owns NeedsResolution/NeedsAttention | Render the persistent target banner and conflict rows even without a managed source record. |
| Conflict path also appears in ordinary Git status | Show it only in the typed conflict section; exclude it from generic selection. |
| Backend loses `GitWorktreeLifecycleMutate` | Remove mutation controls/confirmation; retain read-only projection when `GitWorktreeRead` remains. |
| Merge/preflight returns stale-plan error | Clear old confirmation, refresh lifecycle, and require a new plan. |
| A queued merge reaches the front or its target facts change | Keep a visible merge-review action, fetch a fresh plan, and require explicit confirmation before execution. |
| Assistance operation/Session fence is invalid | Show the stable Backend error; do not fall back to another Workspace or global Agent lock. |
| Continue/Abort succeeds or conflict is returned | Refresh status and lifecycle, refresh sidebar projection, and focus target Changes when attention is required. |
| Lifecycle state is unknown | Render NeedsAttention; never treat it as Working, Ready, or success. |

### 5. Good / Base / Bad Cases

- Good: a managed source is marked Ready, reviews an exact merge plan, enters a
  conflict, and the UI moves to the target Changes surface where typed conflict
  rows precede ordinary changes.
- Good: the user asks an Agent for help; the associated target Session opens,
  other Sessions keep running, and only the explicit Continue confirmation can
  finalize the merge.
- Good: a remote read-only client displays `Archived` or `NeedsResolution`
  without showing Archive, Discard, Continue, or Abort controls.
- Base: a CurrentCheckout Workspace with no managed or target-owned operation
  behaves exactly like the ordinary Git Changes surface.
- Bad: keep a page-local merge status after navigating away, infer conflicts
  from `GitChangeKind` alone, stage active conflicts through generic selection,
  reuse `agent_action_pending` for assistance, or render a disabled mutation
  control on a client that cannot call it.

### 6. Tests Required

- Desktop-model tests assert target-operation precedence, source/target projection
  from one snapshot, full lifecycle-state ordering, and distinct
  Archiving/Restoring/Discarding labels.
- Git Workbench model tests assert conflict paths precede ordinary rows and are
  excluded from generic select-all, stage, and commit path sets.
- GPUI source-contract tests assert managed header, persistent target banner,
  typed conflict actions, named confirmations, stale-plan refresh, exact
  Workspace ID/generation fences for reads and mutations, queued merge review,
  capability gates, and Agent assistance's dedicated task/deterministic message
  contract.
- Backend fixture tests keep Native, disconnected, and Remote Git trait surfaces
  exhaustive; remote tests assert read capability never implies lifecycle
  mutation.
- Run Desktop/model/UI tests and `pnpm check:rust`. When visual review is
  deferred, the spec statement must explicitly say `model_passed_visual_pending`
  rather than claiming a passed screenshot review.

### 7. Wrong vs Correct

#### Wrong

```rust
self.merge_state = Some("conflict".into());
self.git.select_path(conflict_path, false);
self.agent_action_pending = true;
render_merge_button_even_when_remote();
```

#### Correct

```rust
let view = WorktreeLifecycleView::from_snapshot(&workspace.id, &snapshot);
self.git.set_lifecycle_conflict_paths(target_conflict_paths(&view));

if capabilities.git.supports(BackendOperation::GitWorktreeLifecycleMutate) {
    render_typed_lifecycle_actions(view);
}

start_operation_assistance_task_without_blocking_other_agent_sessions();
```

## Scenario: Commit Message From The Helper AI

The Changes footer's row above the commit box carries the amend toggle and, on
the right, a sparkle button ("Generate commit message"). It sends the selected
changes' diffs and the last 10 commit subjects to the configured Helper AI
and writes the answer into the box with `replace_all` (undoable).

- Disabled with no selected change or while a Git mutation runs; a press while
  generating cancels.
- Helper AI Off, incomplete, or a remote runtime: no call; a dismissible hint
  under the box explains why. Off and incomplete link to Settings → Helper
  AI; the remote hint has no link, since no setting fixes it.
- If the box changed while the request ran, the message is offered under the
  box (**Replace message** / dismiss) instead of overwriting it; a long
  suggestion scrolls.
- Committing (or amending) cancels a running request and clears any hint or
  suggestion, both when the commit starts and when it lands, so a message for
  changes already committed never fills the emptied box. A revert, a workspace
  switch and a switch between local and remote runtimes clear it the same way.
- Prompt limits, reply cleanup and error mapping are specified in
  `docs/specs/runtime/helper-ai.md` (Consumers).
- Tests: `code_workbench::commit_message` unit tests and the
  `the_commit_message_button_*`, `a_generated_commit_message_*`,
  `a_commit_*` and `commit_suggestion_preview_*` tests in `code_workbench.rs`.

## Scenario: Git Workbench Stash

### 1. Scope / Trigger

- Trigger: GPUI Desktop's integrated Git panel (`CodeRightRail` in
  `RightRailMode::Git`) exposes Git Stash (`Stashes` / `储藏` / `儲藏`)
  creation, browsing, diff inspection, restore (`Pop` / `Apply`), branch
  creation (`Branch`), and deletion (`Drop` / `Clear`).
- `DesktopRuntime` (`GitWorkbenchService`) remains the sole authoritative
  executor of Git stash reads and mutations; `vibex-desktop-model` owns pure
  projection, caching, and scope presentation state; `apps/desktop` owns GPUI
  rendering, dialogs, and backend orchestration.

### 2. Signatures

```rust
// crates/core/src/git.rs
pub enum GitStashAction { List, Push, Apply, Pop, Drop, Clear, Branch }
pub struct GitStashEntry {
    pub reference: String,
    #[serde(default)] pub oid: Option<String>,
    pub summary: String,
    pub branch: Option<String>,
    pub created_at_ms: Option<i64>,
}
pub struct GitStashRequest {
    pub workspace_id: WorkspaceId,
    pub action: GitStashAction,
    #[serde(default)] pub message: Option<String>,
    #[serde(default)] pub include_untracked: bool,
    #[serde(default)] pub stash_ref: Option<String>,
    #[serde(default)] pub expected_oid: Option<String>,
    #[serde(default)] pub paths: Vec<String>,
    #[serde(default)] pub branch_name: Option<String>,
}
pub struct GitStashResult {
    pub workspace_id: WorkspaceId,
    pub action: GitStashAction,
    pub summary: String,
    pub entries: Vec<GitStashEntry>,
    pub status_after: Option<GitStatusSummary>,
    #[serde(default)] pub conflicted: bool,
    #[serde(default)] pub conflicts: Vec<GitWorktreeConflictFile>,
}
pub struct GitStashDetailRequest {
    pub workspace_id: WorkspaceId,
    pub stash_ref: String,
    #[serde(default)] pub expected_oid: Option<String>,
    #[serde(default)] pub include_patch: bool,
}
pub struct GitStashDetail {
    pub workspace_id: WorkspaceId,
    pub entry: GitStashEntry,
    pub files: Vec<GitCommitFileChange>,
    pub patch: Option<String>,
    pub patch_truncated: bool,
}

// crates/vibex-backend/src/capability.rs & git.rs
BackendOperation::{GitStashRead, GitStashMutate}
GitBackend::git_stash(&self, request: MutationRequest<GitStashRequest>) -> BackendFuture<'_, GitStashResult>
GitBackend::git_stash_detail(&self, request: GitStashDetailRequest) -> BackendFuture<'_, GitStashDetail>

// crates/desktop-model/src/git_workbench.rs & preview.rs
GitWorkbenchMode::{Changes, History, Stashes}
GitQueryKind::{Stashes, StashDetail}
GitMutationKind::{StashPush, StashApply, StashPop, StashDrop, StashClear, StashBranch}
PreviewTarget::GitStash { oid: String, stash_ref: String, summary: String, focus_path: Option<String>, focus_request_id: Option<u64> }
```

### 3. Contracts

- **Terminology & copy**: English uses `Stashes` / `Stash`; Simplified Chinese
  uses `储藏` (never `暂存`, which collides with `Stage`); Traditional Chinese
  uses `儲藏`. Buttons and menu items omit trailing ellipses (`…` / `...`).
- **Layout & placement**:
  - The mode tab strip becomes 3 tabs when `GitStashRead` is advertised:
    `Changes` (`更改`) · `Commits` (`提交`) · `Stashes` (`储藏`), with a
    neutral tabular count badge on `Stashes` when `stash_count > 0`. Narrow
    rails (`224px`) keep all three tabs readable by tightening or hiding
    secondary sync badges without clipping tab labels.
  - `Changes` keeps a toolbar `Stash` button (`icons/vibex/archive.svg`) next
    to `Rollback` when `GitStashMutate` is available, plus a clean-tree CTA
    (`View N stashes`) when `change_count == 0 && stash_count > 0`.
  - `Stashes` mirrors `Commits` master–detail layout: top toolbar (`Refresh`,
    `Stash`, search input, `More` overflow with `Clear all stashes`), middle
    virtualized stash card list (`uniform_list`), bottom resizable `Changed
    files` drawer with explicit non-hover-only `Pop` / `Apply` / `More`
    controls and file tree (`GitTreeInteraction::Stash`), and right-side
    read-only `PreviewTarget::GitStash` patch preview.
- **Stable identity & OID guard**:
  - Stash rows, caches, selection, and GPUI `ElementId`s are keyed by commit
    `oid` (falling back to `reference` only if `oid` is absent), never by list
    index, because `stash@{n}` shifts when stashes are pushed or dropped.
  - `Apply`, `Pop`, `Drop`, and `Branch` pass `expected_oid`. The Git engine
    verifies `rev-parse <stash_ref>` still matches `expected_oid` before
    mutating and returns conflict error `git_stash_oid_mismatch` if shifted by
    an external command; the UI refreshes the list so the user acts on fresh
    state.
- **Scoped push matching Vibex checkbox selection**:
  - Opening `Stash changes` from `Changes` defaults scope to `Selected changes
    (N files)` when `0 < selected_count < change_count` (`git stash push --
    <paths>`), or `All changes` otherwise, with `Include untracked (-u)`
    pre-checked whenever any targeted file is untracked. `--keep-index` is
    intentionally omitted while the UI abstracts index vs worktree into file
    checkboxes.
- **Conflict preservation**:
  - When `Apply` or `Pop` exits with merge conflicts, `vibex_git::stash`
    returns `Ok(GitStashResult { conflicted: true, conflicts, entries,
    status_after, .. })` rather than a generic error. The stash entry remains
    present in `entries` (matching Git's behavior on conflicted `pop`), the UI
    refreshes `Changes` and surfaces conflict guidance.
- **Fencing & capability gating**:
  - All stash mutations (`Push`, `Apply`, `Pop`, `Drop`, `Clear`, `Branch`)
    acquire `GitMutationClaim` and obey `assert_target_operation_fence`.
    During active `merge` / `rebase` or target Worktree conflict fencing,
    stash write controls are disabled while read-only inspection stays
    available.
  - Remote gateways advertise feature `"git_stash"`. Clients map
    `GitStashRead` to `has_stash && ReadProject` and `GitStashMutate` to
    `has_stash && MutateGit`. Without `GitStashRead`, the `Stashes` tab is
    omitted; with `GitStashRead` only, all mutation controls are hidden while
    browsing and diff previews work normally.
- **Workspace state scope & redaction**:
  - `GitWorkbenchPresentation` parks/adopts `mode`, `selected_stash_oid`, and
    `expanded_stash_directories` per `Project`/`Session` scope; loaded stash
    entries and details stay workspace-scoped and fenced by `GitQueryTicket`.
  - Destructive `Drop` and `Clear` always require an explicit `AlertDialog`
    naming the target stash ref/summary or count.
  - Stash messages, file paths, and diff contents never enter `Debug` logs or
    audit summaries.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| `change_count == 0` in `Changes` | Disable `Stash` toolbar action; show `View N stashes` button in clean empty card when `stash_count > 0` |
| `0 < selected_count < change_count` | `Stash changes` dialog defaults to `Selected changes (N)` and passes `paths` |
| `stash@{n}` shifted externally before `Apply`/`Pop`/`Drop`/`Branch` | Backend rejects with `git_stash_oid_mismatch`; UI refreshes stash list |
| `Pop` or `Apply` hits merge conflicts | Return `conflicted: true` with `conflicts` and preserved `entries`; refresh `Changes` and notify user stash was kept |
| Worktree target fence or active `merge`/`rebase` | Disable stash mutations; allow read-only list and diff inspection |
| Backend lacks `GitStashMutate` (read-only remote) | Hide `Stash`, `Pop`, `Apply`, `Create branch`, `Drop`, and `Clear` controls; keep list and diff preview |
| Backend lacks `GitStashRead` (pre-stash remote) | Hide `Stashes` tab and all stash controls; fall back to `Changes` if parked mode was `Stashes` |
| Stash dropped while open in Preview | Clear selection/detail cache and refresh or invalidate open `PreviewTarget::GitStash` tab |
| Stale `GitQueryTicket` after workspace switch | Ignore late `Stashes` / `StashDetail` response |

### 5. Good/Base/Bad Cases

- Good: user checks 2 of 5 modified files, clicks `Stash`, saves only those 2
  files with a message, switches branches, inspects the stash diff in Preview,
  and pops cleanly.
- Good: `Pop` hits a conflict; the stash entry stays in `Stashes`, `Changes`
  shows the unmerged files, and the notice states the stash was preserved.
- Base: a clean workspace with zero stashes shows a helpful empty state in
  `Stashes` and keeps `Changes` and `Commits` unchanged.
- Bad: keying stash cards by index `0..N`, deleting a shifted stash without
  `expected_oid` check, translating Stash as `暂存`, hiding `Pop`/`Apply`
  behind hover-only buttons, or rendering mutation controls on a read-only
  remote runtime.

### 6. Tests Required

- `crates/git`: temp-repo tests for `stash` push (all + selected `paths` +
  `include_untracked`), list returning `oid`, `stash_detail` (tracked +
  untracked files and patch), `expected_oid` mismatch rejection, `apply` /
  `pop` conflict preservation (`conflicted: true` + kept entry), `branch`,
  `drop`, and `clear`.
- `crates/desktop-model`: unit tests for `GitWorkbenchMode::Stashes`,
  `GitQueryTicket` fencing for `Stashes` / `StashDetail`, `oid`-keyed detail
  cache & selection preservation, presentation park/adopt, and
  `PreviewTarget::GitStash` tab identity/focus.
- `crates/vibex-remote-client`: capability mapping tests for `"git_stash"`
  (full control vs read-only vs legacy server without feature).
- `apps/desktop`: `cargo clippy` clean and unit/source-contract tests covering
  3-tab layout, `储藏` localization, capability gating, and stash dialogs.

### 7. Wrong vs Correct

```rust
// Wrong: key by stash index and drop without verifying OID.
let stash_ref = format!("stash@{{{ix}}}");
backend.git().git_stash(GitStashRequest { action: Drop, stash_ref: Some(stash_ref), expected_oid: None, .. });

// Correct: key by stable OID and pass expected_oid to guard against reflog shifts.
let id = entry.oid.as_deref().unwrap_or(&entry.reference);
backend.git().git_stash(GitStashRequest {
    action: GitStashAction::Drop,
    stash_ref: Some(entry.reference.clone()),
    expected_oid: entry.oid.clone(),
    ..
});
```
