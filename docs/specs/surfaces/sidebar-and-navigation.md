# Sidebar & Navigation

Contracts for workspace-less session creation, worktree-aware session creation
and sidebar projection, persisted organization folders, and desktop sidebar
session filtering.

## Scenario: Workspace-Less New Session Creation

### 1. Scope / Trigger

- Trigger: Desktop Agent session creation must remain reachable when no project
  or workspace has been opened yet.

### 2. Signatures

```rust
WorkspaceBackend::ensure_temporary_session_root(&self) -> BackendFuture<'_, String>
ProjectRecord::is_temporary(&self) -> bool
CreateAgentSessionRequest { workspace_root: String, workspace_mode: WorkspaceMode, .. }
```

### 3. Contracts

- "New session" is a global Agent action, not a workspace-scoped action.
- The sidebar new-session button must not be disabled just because the workspace
  list is empty.
- When the new-session form has no project path, the UI calls
  `WorkspaceBackend::ensure_temporary_session_root()` before creating the
  session.
- The returned path must be an existing directory; session creation continues
  through the normal `CreateAgentSessionRequest` contract.
- Existing workspace-scoped actions such as files, Git, and terminals still
  guard on `workspace_id`.

### 4. Validation & Error Matrix

- No projects and no sessions after initial load -> show the new-session panel.
- Empty project path on create -> request a temporary session root, then create
  the session.
- Temporary root creation fails -> keep the panel open and render the mutation
  error in the form.
- User selects a project path -> use that path directly and do not request a
  temporary root.
- Temporary root becomes a project row -> resolve it to the reader's language
  ("Temporary session" / 临时会话), never to the directory name `sessions`, and
  draw it with the green sparkle default. Detection is
  `ProjectRecord::is_temporary()`, which matches the authority's
  `<temp>/vibex/sessions` root shape — never the project's stored name, because a
  reader's own `~/sessions` is an ordinary project.

### 5. Good/Base/Bad Cases

- Good: first app open with no projects lands on the new-session panel and the
  create action is enabled.
- Good: creating from an empty path creates a session backed by the temporary
  root and then selects the created workspace/session.
- Base: existing users with projects continue to see their selected workspace
  and can still choose another directory.
- Bad: disabling "New session" when `workspaces.is_empty()`.
- Bad: passing an empty string as `workspace_root` to session creation.

### 6. Tests Required

- `vibex-core` covers the `ProjectRecord::is_temporary()` root-shape predicate
  (authority root true; `~/sessions` and a sibling `sessions-2024` false).
- `vibex-desktop` and `vibex-tui` cover the localized temporary-session project
  label including the ordinary-project case and enabled new-session action with
  zero workspaces.
- Run `cargo test -p vibex-core --locked`, `cargo test -p vibex-desktop --lib --locked`,
  and `cargo test -p vibex-tui --locked`.

### 7. Wrong vs Correct

#### Wrong

```rust
Button::new("new-session").disabled(creating_session || workspaces.is_empty())
```

#### Correct

```rust
Button::new("new-session").disabled(creating_session)
```

## Scenario: Worktree-aware New Session And Sidebar Projection

### 1. Scope / Trigger

- Trigger: GPUI Desktop adds an optional managed Worktree to New Session, or
  presents Project/Workspace/Session identity and concurrent Agent status.
- `DesktopRuntime` remains authoritative for Git and Workspace creation.
  `desktop-model` owns pure form/projection state; `apps/desktop` owns Backend
  calls and GPUI composition. Mobile may consume read-only identity but does
  not gain local Worktree mutation.

### 2. Signatures

```rust
NewSessionWorkspaceState {
    project_id, origin_workspace_id, fixed_workspace,
    preference, location, eligibility, generation,
    base_ref, worktree_name, worktree_path,
    name_touched, path_touched, submission
}

NewSessionProjectTicket { generation, project_id, origin_workspace_id, project_root }
NewSessionLocation::{CurrentCheckout, NewWorktree}
SidebarHierarchyMode::{Compact, Detailed}
sidebar_project_projections(workspaces, sessions, contexts, ...) -> Vec<SidebarProjectProjection>
WorkspaceContextProjection {
    project_id, project_name, workspace_id, workspace_mode,
    workspace_root, branch, managed_worktree_id, git_dirty
}
```

Persisted additive/defaulted UI fields:

```text
SidebarUiState.collapsedWorkspaceIds
SidebarUiState.hierarchyMode = compact
SidebarUiState.projectLocationPreferences
SidebarUiState.organization = empty tree
```

### 3. Contracts

- The Project picker contains each Project once and never mixes branch or
  Workspace rows into that list. Location, base ref, and Worktree settings are
  independent controls that share one form model at every viewport width.
- A missing Project preference means `CurrentCheckout`. An explicit preference
  switch may persist `NewWorktree`, but the one-shot location control never
  writes that preference. A detailed Workspace-row `+` fixes that exact
  Workspace and ignores the Project preference.
- The Project picker answers with a Project or with no Project at all. The
  temporary-session row is fixed outside the filtered, scrolling Project rows,
  so a query that matches nothing still offers it, and choosing it clears the
  draft's Project, origin Workspace, Worktree form, and pending eligibility
  ticket instead of inventing a root. The authority resolves that root at
  submission, so the row is offered only while the Backend advertises
  `WorkspaceTemporarySessionRoot`.
- Eligibility results apply only when the full
  `{generation, projectId, originWorkspaceId, projectRoot}` ticket still
  matches. Programmatic input synchronization also compares the incoming value
  with the model value before setting `nameTouched/pathTouched`; delayed GPUI
  Change events must not turn automatic previews into custom input.
- Worktree submission uses the Backend capability and exact sequence:

```text
expected-revision/idempotent Worktree create
  -> authoritative WorkspaceReady
  -> Session create at returned root/mode
  -> SessionReady/select
  -> initial prompt
```

- If Worktree creation fails, the complete form draft remains. If Session
  creation fails after `WorkspaceReady`, retry reuses the stored authoritative
  Workspace and idempotency key instead of creating another Worktree. If the
  initial prompt fails after the Session exists, move the original text,
  attachments, and command selection to that Session composer; never create a
  duplicate Session to retry a prompt.
- Compact and Detailed sidebars are projections of the same stable IDs and
  selection. Compact renders one Project plus flattened Sessions and adds
  `Worktree · <branch>` identity only to Worktree Sessions. Detailed renders
  one Project, Workspace rows, and their Sessions; Workspace rows expose
  branch, mode, dirty state, Agent summary, and an explicit `+`.
- Title/current context uses `WorkspaceContextProjection`, not a Project-root
  guess. Agent, Terminal, Files, Git, Search, Diagnostics, and Preview continue
  to route through the selected Session's authoritative Workspace ID/root.
- Render Worktree mutation controls only when the Backend advertises
  `GitWorktreeCreate`. Read-only clients may still render branch/mode identity.

### 4. Validation & Error Matrix

| Condition | Required UI/model result |
| --- | --- |
| No preference or a new Project | Select `CurrentCheckout`; do not inspect active Agent count. |
| Eligibility is pending or failed | Keep current checkout usable; disable Worktree with a short localized reason/retry. |
| Project is non-Git, bare, unborn, or lacks a base ref | Disable Worktree from the typed reason; do not inspect `.git` in UI code. |
| Late eligibility result targets an old ticket | Ignore it without changing location, base, name, or path. |
| Automatic input emits a delayed Change event with the same value | Keep touched flags unchanged. |
| Name/path is empty, unbounded, controlled, or custom path is relative | Disable submit and retain the draft; Backend validation remains authoritative. |
| Worktree succeeds and Session create fails | Keep `created_workspace`, prompt, attachments, runtime, settings, and key; retry starts at Session create. |
| Backend lacks `GitWorktreeCreate` | Hide mutation controls; keep read-only Workspace identity. |
| Backend lacks `WorkspaceTemporarySessionRoot` | Disable the temporary row and explain the reason; Projects stay selectable. |
| Temporary row chosen, including after a Project was picked | Clear Project, origin Workspace, Worktree form, and eligibility error; keep the draft. |
| Hierarchy mode changes | Persist the mode while retaining selected Session/Workspace and workbench state. |

### 5. Good / Base / Bad Cases

- Good: rapidly select Project A then B; A's late Git result is ignored and B's
  manually edited Worktree name/path remain unchanged.
- Good: choosing the temporary row leaves the trigger reading the temporary
  name, hides the location control, keeps the prompt draft, and creation
  resolves the authority's own root.
- Good: two running Sessions share one Worktree; both retain independent state,
  while the detailed Workspace row aggregates two running Agents.
- Good: Worktree creation succeeds, Session creation fails, and retry creates
  exactly one Worktree, Workspace, and Session.
- Base: a workspace-less first launch still creates a normal temporary-root
  Session through the existing current-checkout flow.
- Bad: put Worktrees in the Project picker, infer mode from path text, change
  location based on active Agent count, or rebuild selection when hierarchy
  mode changes.

### 6. Tests Required

- Pure model tests cover preference versus one-shot selection, stale ticket
  rejection, touched fields, custom input bounds, retry Workspace reuse, one
  Project for multiple Workspaces, and independent Agent aggregation.
- UI-state tests decode older JSON without the new fields and normalize stale
  Project/Workspace references and bounded preferences.
- GPUI source/interaction tests assert separate Project/location/base/settings
  controls, capability hiding, authoritative `WorkspaceReady` before Session
  create, prompt-draft transfer, hierarchy persistence, Workspace `+`, Worktree
  tooltip, and title context.
- Runtime/Git tests use temporary repositories for custom/default paths,
  eligibility revisions, idempotent create, nested/linked worktrees, and path
  ownership boundaries.
- Run `pnpm check:rust` with incompatible AppImage `PYTHONHOME/PYTHONPATH`
  variables removed when ACP mock tests need the system Python installation.

### 7. Wrong vs Correct

#### Wrong

```rust
if active_agents > 0 { location = NewWorktree; }
let workspace_id = WorkspaceId::new();
create_session(project.root_path, WorkspaceMode::VibexWorktree).await?;
```

#### Correct

```rust
let ticket = form.select_project(&project, &checkout, saved_preference, ...);
let eligibility = backend.git().git_worktree_eligibility(checkout.id).await?;
if form.apply_eligibility(&ticket, eligibility) {
    let created = backend.git().git_worktree_create(mutation).await?;
    form.mark_workspace_ready(created.workspace.clone());
    create_session(created.workspace.root_path, created.workspace.mode).await?;
}
```

The Project sidebar groups a registered Worktree beneath the Project that owns
its authoritative Workspace. Legacy databases may contain a second Project and
Workspace for the same normalized Worktree root and mode; presentation may
fold those aliases into the Workspace owned by a Project with a current
checkout and aggregate their Sessions there. This compatibility projection is
non-destructive and must not delete or rewrite stored Workspace references.

## Scenario: Persisted Sidebar Organization Folders

### 1. Scope / Trigger

- Trigger: GPUI Desktop lets users classify and reorder Projects and Sessions
  with folders in the Agent sidebar.
- These folders are local presentation metadata. They do not create filesystem
  directories, change Project/Workspace/Session ownership, or become remote
  runtime authority.

### 2. Signatures

```rust
SidebarOrganizationState {
    folders: BTreeMap<String, SidebarFolderUiState>,
    placements: Vec<SidebarOrganizationPlacement>,
    collapsed_folder_ids: BTreeSet<String>,
}

SidebarFolderUiState { name, project_id: Option<String> }
SidebarOrganizationItem::{Folder, Project, Session}
SidebarOrganizationScope::{Root, Project(project_id)}
```

### 3. Contracts

- A root-scoped folder may contain Projects and other root-scoped folders. Moving
  a Project moves its sidebar subtree as one unit because its Sessions remain
  authoritative children of that Project.
- A Project-scoped folder may contain only Sessions owned by that exact Project
  and other folders with the same `project_id`. A Session or folder must never
  enter another Project, even when a stale or malformed persisted placement asks
  for it.
- Folder, Project, and Session rows support deterministic before/after movement;
  folders additionally divide the row into before/into/after drop zones and may
  return to their scope root. A typed drop handler at the scroll root must finish
  Project, Session, and folder drags so moving an already nested item does not
  depend on the source row remaining under the pointer. Reject self/descendant
  cycles and any move whose target depth plus the moving folder subtree exceeds
  32 levels.
- GPUI drag-move listeners must be attached to the concrete row or empty-root
  hitbox they represent and ignore positions outside that element's bounds before
  stopping propagation. Never put the root fallback target on the list ancestor:
  an ancestor callback can run after a valid child-row target and overwrite it.
- Folder names are unique among siblings within the same scope and parent. Compare
  trimmed names case-insensitively for create, rename, and cross-parent movement.
  Persisted legacy collisions are repaired deterministically during normalization.
- A localized default folder name is allocated as the first available numbered
  variant (`New Folder`, `New Folder 2`, ...), scoped to the destination parent.
  Creation immediately focuses/selects inline rename. Enter keeps empty or
  duplicate input in edit mode with a localized error; blur or a click elsewhere
  commits a valid value and exits, while invalid input exits without replacing the
  last persisted name.
- Tree projection returns only placements whose `parent_folder_id` matches the
  parent currently being rendered. An item with no placement may fall back only
  at its scope root; never append every remaining available item at nested levels,
  because that renders siblings and the folder itself as recursive children.
- Root-level Session placements remain aligned with the existing sidebar Session
  projection. Folder metadata must not replace `SidebarUiState.session_order` as
  the compatibility order for ordinary drag reordering, and a newly discovered
  Session keeps the existing new-before-manually-ordered default. A listed but
  re-activated Session (activity after `session_order_anchored_at_ms`) follows
  the same recency promotion.
- Project and Session drag previews reorder the rendered rows and animate toward
  the preview only when the source siblings are flat. A mixed folder tree keeps
  stable geometry and uses before/into/after indicators instead of applying a
  fixed row-height translation across variable-height subtrees.
- The sidebar header, empty/root context menu, Project context menu, and folder
  context menu expose the scoped create action. Row context-menu events stop at
  the row so a Project menu cannot also open the root menu; the Project action
  creates only a Project-scoped folder. Folder children retain visible indentation
  at every supported depth, and Project rows use a distinct Project icon rather
  than the folder glyph.
- Rename, collapse, placement, and ordering are persisted in the additive,
  default-empty `DesktopUiStateV1.sidebar.organization` field without changing
  schema version 1. Normalize bounded names/ids/counts, deduplicate items, repair
  invalid parents/cycles, and remove stale Project/Session references.
- Deleting a folder removes its complete classification subtree: the folder,
  nested folders, and every placement below them are removed together. The
  authoritative Project and Session records remain intact and become unplaced,
  so they are rendered again at their scope root rather than being deleted.
- Detailed hierarchy renders Sessions placed in Project folders only through the
  organization tree, not again below their Workspace. Locating the selected
  Session expands both Project/Workspace disclosure and every organization-folder
  ancestor before applying the scroll anchor.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Older schema-v1 JSON has no `organization` | Decode an empty organization tree. |
| Root Project is dropped into a root folder | Move the Project row and retain all of its Session children. |
| Nested Project/folder is dropped into another valid same-scope folder | Move it to that folder; do not require an intermediate move to scope root. |
| Nested Project/Session/folder is dropped on its scope root target | Clear its parent and append it at that scope root. |
| Project A Session/folder is dropped in Project B | Reject without changing or persisting placement. |
| Folder is dropped into itself or a descendant | Reject; never create a cycle. |
| Moving a subtree would exceed 32 levels | Reject the preview/drop and keep the original parent. |
| Deleting a folder with nested folders or placed items | Remove the entire local classification subtree; keep authoritative Projects/Sessions and show them at scope root. |
| Create or rename matches a sibling after trim/case folding | Reject it; keep the existing persisted name and placement. |
| Moving a folder would collide with a destination sibling name | Reject the move and keep the original parent. |
| Localized default name already exists | Allocate the first available numbered suffix in that parent. |
| Inline rename loses focus with valid input | Commit once and leave rename mode. |
| Inline rename loses focus with empty/duplicate input | Leave rename mode and keep the last persisted/default name. |
| A newly created empty folder is rendered | Show exactly one row with no recursive copy below it. |
| A Session is created after users manually ordered existing Sessions | Show the new Session before the manually ordered unpinned Sessions; retain their relative order. |
| A manually ordered Session becomes active again after `session_order_anchored_at_ms` | Surface it by recency above the frozen manual band; keep the relative order of sessions still inactive since the anchor. |
| Two ordinary root Sessions are reordered by drag | Rebuild the legacy `session_order` band from the currently rendered order, apply the move, and anchor the freeze clock to now; persist both the organization projection and `session_order`. |
| Folder is deleted | Promote direct children; preserve every Project/Session/folder id. |
| Referenced Project/Session no longer exists | Remove the stale placement during cleanup/reconcile. |

### 5. Good / Base / Bad Cases

- Good: create a root folder, rename it immediately, drag two Projects into it,
  then nest another folder and reorder the Projects around it.
- Good: create folders inside Project A and distribute its pinned and unpinned
  Sessions while Project B remains an invalid drop target.
- Good: manually reorder two root Sessions, create another Session, and keep the
  new Session ahead of the manually ordered unpinned pair without losing their
  relative order.
- Good: resume an old manually ordered Session so it starts running; it must
  surface above the frozen manual band while it is active, then sink back under
  newer activity only after the next manual arrangement re-anchors the band.
- Good: drag a nested Project back to the root or directly into a sibling folder;
  flat Project/Session siblings visibly exchange positions during the drag.
- Base: a user with pre-feature UI state sees the unchanged flat sidebar until
  they create or drag into a folder.
- Bad: infer folder scope from the current selection, reparent a Session across
  Projects, allow duplicate sibling folder names, animate mixed subtrees as fixed
  rows, delete runtime records with a folder, or persist a cyclic/deeper tree and
  rely on restart normalization to change what the user saw.

### 6. Tests Required

- Pure `desktop-model` tests cover cross-Project rejection, cycle and whole-subtree
  depth rejection, exact relative/into/root ordering, direct-parent-only
  projection with root-only unplaced fallback, manual root Session ordering plus
  new-Session insertion, sibling-name validation, destination collision rejection,
  deterministic default/normalization naming, delete-promotion repair, bounded
  normalization, and stale-reference cleanup.
- UI-state tests decode legacy schema-v1 JSON without the additive field and
  round-trip a populated organization tree.
- GPUI source/interaction coverage asserts scoped create/rename/delete menus,
  row-level context-menu isolation, blur completion, typed Project/Session/folder
  drags, root drop targets, flat-list reorder previews, mixed-tree preview guards,
  detailed-mode de-duplication, and selected-Session ancestor reveal.

### 7. Wrong vs Correct

```rust
// Wrong: a visual folder silently changes authoritative ownership.
session.project_id = target_project_id;

// Correct: ownership determines scope; only local placement changes.
organization.move_into(
    &SidebarOrganizationItem::Session(session.id.to_string()),
    target_folder_id,
    &session_projects,
);

// Wrong: placement insertion time silently replaces established sidebar order.
organization.reconcile(&project_ids, &sessions_in_snapshot_order);

// Correct: root placements align with the existing projected Session order.
let ordered_sessions = ordered_sidebar_session_projects();
organization.reconcile(&project_ids, &ordered_sessions);
```

## Scenario: Desktop Sidebar Session Filter

### 1. Scope / Trigger

- Trigger: changing what the left column keeps on screen, the toolbar's filter
  menu, or how a narrowed column interacts with batch selection, drag, and
  "locate current session".

### 2. Signatures

```rust
enum SidebarSessionFilter { All, Running, WaitingForYou, Unread, Failed, Pinned }

fn sidebar_session_matches_filter(
    session: &AgentSession,
    filter: SidebarSessionFilter,
    display_state: AgentSessionState,
    unread: &BTreeSet<String>,
    pinned: &BTreeSet<String>,
) -> bool;

fn VibexWorkbench::sidebar_filtered_groups(&mut self) -> Rc<Vec<SidebarProjectProjection>>;
fn VibexWorkbench::set_sidebar_session_filter(
    &mut self,
    filter: SidebarSessionFilter,
    cx: &mut Context<Self>,
);
```

### 3. Contracts

- The filter is presentation state on the shell, not part of the persisted
  sidebar arrangement. It disappears on restart, and the remote sidebar
  projection never learns about it.
- `sidebar_filtered_groups` narrows the cached projection instead of compiling
  the predicate into `sidebar_project_projections_with_workspace_order`: the
  cache still holds every row, and switching the filter walks sessions rather
  than rebuilding workspaces, agent summaries, and the organization tree.
- The predicate reads the same `display_state` the status column draws
  (`sidebar_session_display_state` plus `session_awaits_user_input`), so a row
  is never hidden for a reason it does not also show. `Initializing` counts as
  running, `NeedsInput` as waiting for the reader.
- That `display_state` starts from `AgentSession::display_state`, the one shared
  projection, never from `session.state` directly. A terminal-mode session's
  persisted state only answers "is this session open"; its Agent's observed
  activity is what every list reports. Reading the lifecycle state here put a
  working terminal Agent in the `All` bucket and out of `Running`.
- A project — and, in the detailed hierarchy, a worktree — with no visible row
  leaves the column. Its `agent_summary` stays authoritative wherever the card
  still paints, exactly as it does for a search that narrows rows.
- A group's members are drawn from the organization tree rather than the
  projection, so `render_group_navigation` asks
  `sidebar_session_visible_under_filter` for the same answer.
- A narrowing filter prunes the batch selection and the shift/ctrl selection to
  the rows it leaves visible, and drops the selection anchor with them. "Select
  all" and the batch bar's total count describe the painted rows, never the
  runtime's complete list.
- "Locate current session" clears the filter when it would hide the open
  session, because the button promises to bring that row into view.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Filter is `All` | The cached projection is returned untouched |
| Filter hides every session of a project | The project card leaves the column |
| Filter hides every session of one worktree | That worktree card leaves the detailed column |
| Empty column while a filter is on | Names the filter, offers "Show all sessions" |
| Filter changed while a batch selection is held | Hidden rows leave the selection and the anchor |
| Open session hidden by the current filter | Row stays hidden until the filter changes or Locate clears it |
| Group member hidden by the filter | The group row does not paint that member |

### 5. Good/Base/Bad Cases

- Good: choosing "Unread" leaves exactly the sessions whose rows carry the
  unread dot, and the funnel reads as selected until the filter is cleared.
- Base: no filter is on, so the column paints the projection the cache already
  holds and costs one `Rc` clone.
- Bad: hiding rows by editing the persisted organization tree, counting hidden
  sessions in "Select all", or filtering a row by a state the row does not draw.

### 6. Tests Required

- `sidebar_session_matches_filter` tests cover every filter, the initializing
  and needs-input equivalences, and the unread/pinned shell sets.
- A source-inspection test asserts the setter prunes both selections against the
  filtered projection, that the renderer paints it, and that the empty row names
  the filter with a way out.

### 7. Wrong vs Correct

#### Wrong

```rust
// Filtering by rewriting the persisted tree, and counting hidden rows.
self.ui_state.sidebar.organization.retain_visible(filter);
self.sidebar_state.selected_ids = self.sessions.iter().map(id).collect();
```

#### Correct

```rust
let groups = self.sidebar_filtered_groups();
let visible = groups.iter().flat_map(|group| &group.compact_sessions);
self.sidebar_state.selected_ids.retain(|id| visible.any(|session| session.id == id));
```
