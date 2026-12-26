# Remote Domain APIs

This specification covers the authenticated remote business APIs exposed by
`crates/remote` over the shared Direct and Relay envelopes: session metadata
reads, authority directory browsing, legacy `0.4` compatibility envelopes,
device auth/permission/audit enforcement, Agent sessions, workspace/file/Git/
terminal operations, Provider settings, seamless runtime selection, mobile
workbench concurrency rules, and Agent default-account authentication.

Related references:

- [Remote Protocol v2 and Core Transport](./remote-protocol.md)
- [LAN Pairing and Publication Controller](./remote-pairing.md)
- [Self-Hosted Relay and E2EE Transport](./remote-relay.md)
- [Native Mobile Transport and Online Notifications](./remote-mobile-transport.md)

## Scenario: Session Metadata Reads and Optional Timeline Previews

### 1. Scope / Trigger

- Trigger: changing remote session list/detail reads or diagnosing a connection
  that pairs successfully but closes during the first session RPC.

### 2. Signatures

```text
WebRemoteBackend::list_sessions / open_session
RemoteAgentSessionListRequest.timeline_limit: Option<u32>
RemoteAgentSessionDetailRequest.timeline_limit: Option<u32>
session_timeline_preview(manager, session_id, limit) -> TimelinePage
RemoteConnectionSnapshot.last_error_code / last_error_message
```

### 3. Contracts

- The Backend facade returns session metadata from list/detail reads and asks
  for `timelineLimit: 0`. It fetches the selected session's history separately
  through the existing paginated timeline operation.
- Zero opts out of a list/detail preview. The gateway must skip the timeline
  query and return the existing page shape with its session id, empty items,
  absent cursors, and false pagination flags. This explicitly omitted preview
  is not evidence that the session has no history.
- Omitted limits retain the legacy default of 50; positive limits remain
  clamped to `1..=500`. Actual timeline and catch-up page limits still clamp zero
  to one. Keep authentication and session visibility checks before the preview.
- Older gateways may clamp the opt-out to one preview item; the facade ignores
  that preview and continues to fetch history separately.
- Keep WebSocket size limits bounded. Loading history for every list row can
  exceed the native transport's 16 MiB frame limit even when each page fits.
  Increasing that limit does not remove the unnecessary transfer or decoding.
- Preserve every socket read failure in the connection snapshot before
  disconnect cleanup resolves pending RPCs. A replaced connection's reader must
  not overwrite the new connection's state. Unknown mutations remain subject to
  the existing idempotency-result query contract.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| List/detail requests a zero preview limit | Return session metadata without reading timeline payloads. |
| List/detail omits the limit or requests a positive value | Preserve the legacy bounded preview behavior. |
| The selected session has history after a metadata-only read | A separate timeline fetch returns the stored items and authoritative cursors. |
| An explicitly requested response exceeds the WebSocket frame budget | Close with the underlying `remote_socket_read_failed` retained in the snapshot. |
| The connection is replaced while an old reader is awaiting a frame | Ignore the old reader's result and preserve the current state. |

### 5. Good / Base / Bad Cases

- Good: many sessions with large histories load as a small metadata list, then
  only the selected session's requested history page crosses the connection.
- Base: an existing client that requests previews continues receiving them.
- Bad: attach 50 history items to every row and discard them in the facade, or
  lose an oversized-frame error behind a generic pending-RPC disconnect result.

### 6. Tests Required

- `session_reads_smoke` crosses real Direct and pinned LAN sockets with histories
  whose combined previews exceed 16 MiB. Assert list/detail success, complete
  separately fetched history, and a usable heartbeat. An explicit oversized
  preview request must retain its read error, then reconnect successfully.
- `remote_session_preview_limits_preserve_metadata_and_history_contracts`
  covers zero, omitted, positive, and excessive preview limits plus the unchanged
  zero-limit behavior of actual timeline reads.
- Pairing and heartbeat smoke alone do not qualify session loading; exercise
  the first Backend session RPC with a nonempty, representative history set.

### 7. Wrong vs Correct

```text
Wrong: list sessions -> bundle every history preview -> exceed frame budget
Correct: list metadata -> select a session -> fetch its paginated history
```

## Scenario: Desktop Remote Client Background Read Pacing

### 1. Scope / Trigger

- Trigger: changing any read the desktop workbench issues on its own against a
  paired runtime (no reader is waiting on it): the overview pass, the delegated
  ownership tree, auto-continue completion probes, workspace git contexts,
  selected-session token usage, or the command-palette session search index.
- Every remote read costs the authority a SQLite connection, an authentication
  write and two audit rows, and the client cannot cancel a read it abandoned.
  A client-side amplifier therefore turns directly into server load and
  `remote_rpc_concurrency_limit` failures (issue #61).

### 2. Signatures

```text
apps/desktop/src/remote_read_pacing.rs
  RemoteReadPacing::{Direct, Relay}                 // from RemoteTransport::is_relay_route
  RemoteRoute (read at each scheduling decision)
  RemoteReadState (VibexWorkbench.remote_reads)
  OverviewCoalescer::{request, started, finished, take_followup}
  WorkspaceContextFreshness::{stale_workspace_ids, record, wait}
VibexWorkbench::request_agent_overview_refresh(AgentOverviewTrigger, cx)
VibexWorkbench::request_delegated_refresh(cx)
VibexWorkbench::refresh_workspace_contexts_after_overview(cx)
```

### 3. Contracts

- **Overview single-flight.** `SidebarInvalidated`, `RemoteReconnected` and a
  root the ownership tree cannot place go through
  `request_agent_overview_refresh`. It never aborts the pass in flight; requests
  that arrive meanwhile fold into one follow-up, and passes start at least 1 s
  apart over Direct and 3 s apart over the Relay. The route is the transport's
  active one when the pass is scheduled, so a Direct+Relay pairing that fails
  over to the Relay gets the Relay cadence. Direct `load_agent_overview`
  callers (mutations, registry changes) keep their immediate pass; one that
  reads the catalogue also answers a queued reconnect's catalogue request.
- **Light passes.** An invalidation-driven pass reads `ListSessions`,
  `ListWorkspaces` and `GetSidebarOrganization` only; against a runtime with
  `catalog_delta_v1` it reads one `ListSessionsSince` and then only the
  projections the delta flags (see "Session Catalogue Revisions"). `ListAgents`,
  `ListProfiles` and the follow-up `ListRuntimeOptions` run on the first pass
  for an authority, on reconnect, and on every direct call; provider changes
  arrive as their own management invalidation.
- **Delegated tree.** Against a paired runtime the tree is walked when an
  overview completes or a session cannot be placed, at most once per 5 s with
  one trailing pass for wakes inside that window. The timer is a 120 s fallback
  spent only while the sidebar is visible. The embedded runtime keeps its 3 s
  in-process cadence.
- **Completion probes.** At most 4 probes are on the wire at once (a shared
  permit pool, released when a probe ends or is dropped). A probe reads
  `FetchTimeline { limit: 64, max_turns: 1, max_bytes: 128 KiB }`. A revision
  with a cached verdict is never probed again; the per-revision attempt budget
  is unchanged.
- **Workspace contexts.** After an overview against a paired runtime, only
  workspaces with a new or changed record, no context, or a session updated
  since their last read are refreshed, from the overview's workspace list (no
  second `ListWorkspaces`), at most every 30 s with a trailing refresh. All
  context refreshes read at most 3 workspaces concurrently. A `git` projection
  invalidation (or resync) names no workspace and moves no session, so it marks
  every workspace stale and goes through the same paced refresh; a refresh that
  was on the wire when it arrived is not recorded as fresh. Direct callers of
  `refresh_workspace_contexts` keep the full list-and-read refresh.
- **Token usage.** The selected session's `GetSessionTokenUsage` is read at
  most once per 2 s on a paired runtime; a request inside the window or behind
  the read in flight schedules one trailing read.
- **Search index.** Opening the palette reads nothing. The first non-empty
  query brings the index up to date; the index survives closing the palette.
  A changed session is re-read from its newest indexed user message
  (`after_sequence = resume - 1`); documents below that message are kept. A
  delta whose first item is not that user message falls back to a full read.
  Pages carry `max_bytes = 1 MiB` and sessions are indexed one at a time.
- **No cross-authority invalidation.** While a paired runtime is driven,
  `publish_sidebar_invalidation` does not publish on the parked embedded
  runtime's gateway; nothing read from or changed on the paired runtime is in
  that catalogue.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| N invalidations arrive during one overview pass | The pass completes; exactly one follow-up pass runs after the minimum interval. |
| A mutation calls `load_agent_overview` while a coalesced follow-up is queued | The direct pass starts now and absorbs the follow-up. |
| The transport reconnects | One coalesced pass that also re-reads the Agent/Profile catalogue. |
| Paired runtime idle with the sidebar hidden | No delegated, overview, context or token reads. |
| Twenty auto-continue sessions settle at once | At most 4 probe reads in flight; each reads one bounded turn. |
| An overview changes no workspace record and no session moved | No git reads. |
| A peer that ignores `max_turns` / `max_bytes` | Probes fall back to 64 items; index pages to 500 items. |
| The latest turn is larger than the 128 KiB probe budget | The page keeps the turn's newest rows and the verdict is judged from them. |
| The transport fails over from Direct to Relay | The next overview follow-up is spaced 3 s, and 1 s again once Direct recovers. |
| Another client commits or checks out on the runtime | The git invalidation re-reads the workspace contexts, paced like an overview refresh. |

### 5. Good / Base / Bad Cases

- Good: a 76-session runtime with Agents streaming costs one light overview
  (3 reads) per second at most, plus a tree walk every 5 s and the workspaces
  that actually changed; idle it costs at most one fallback tree walk every
  2 minutes while the sidebar shows.
- Base: the embedded runtime keeps its existing cadence and full refreshes.
- Bad: abort-and-restart the overview on every invalidation, poll the tree
  every 3 s, probe every session with a 500-item read in parallel, or re-read
  every workspace's git state after each overview.

### 6. Tests Required

- `remote_read_pacing::tests` cover the coalescer (N requests -> one
  follow-up, minimum interval, direct pass absorbs the follow-up), workspace
  staleness and throttling, and token/tree pacing.
- `remote_read_pacing_tests` (GPUI) count the reads a fake authority receives:
  21 invalidations -> 2 overview passes; a failover to the Relay spaces the
  follow-up 3 s; a git invalidation re-reads contexts with no session change;
  a probe of a turn over 128 KiB still yields a verdict; no remote tree read
  over 60 s of quiet;
  a wake burst -> one immediate and one trailing pass; the embedded tree still
  walks at 3 s; probes peak at 4 and are not repeated for a judged revision;
  workspace contexts read only the changed workspace, without `ListWorkspaces`,
  at most 3 at a time; token usage reads once per window plus one trailing
  read; the search index reads nothing on open and only the delta afterwards.

### 7. Wrong vs Correct

```text
Wrong: sidebar invalidation -> drop the overview task -> start 5 serial reads again
Correct: sidebar invalidation -> queue one follow-up -> finish the pass -> one light pass
```

## Scenario: Session Catalogue Revisions and Delta Reads

### 1. Scope / Trigger

- Trigger: changing how a client learns that the root-session catalogue, the
  workspace list or the sidebar organisation changed, or how the runtime
  records those changes (issue #61, phase 2a).
- Before revisions every session update cost every client a whole
  `ListSessions` (plus `ListWorkspaces` and `GetSidebarOrganization`), up to
  four times a second while Agents stream.

### 2. Signatures

```text
crates/remote/src/catalog.rs
  RemoteCatalogLog::{record, plan, take_event_payload}   // ring of 4096
RemoteGateway::{publish_sidebar_invalidation, publish_session_catalog_changes,
                publish_catalog_reset}
RemoteAgentRequest::ListSessionsSince(RemoteAgentSessionsSinceRequest)
  -> RemoteAgentSessionsSinceResponse
RemoteSidebarEventPayload                                // `sidebar` event payload
AgentBackend::{session_catalog_delta, sync_session_catalog(force_full),
               reset_session_catalog} -> SessionCatalogSync
crates/vibex-remote-client/src/catalog.rs
  SessionCatalogMirror (one per transport, shared like RemoteRpcGate)
```

### 3. Contracts

- **What bumps the revision.** The desktop runtime's session bridge records
  each broadcast snapshot (`SessionUpserted`, including delegated children,
  which a delta reports as removed) and each removal; a lagged broadcast
  records `Reset`. Every `publish_sidebar_invalidation` (desktop shell,
  sidebar-organisation bridge) records a sidebar change, which also flags
  workspaces because the shell publishes it after its own workspace list
  changes. `OpenWorkspace`, `EnsureTemporarySessionRoot`, `DeleteWorkspace`,
  `DeleteProject`, `RenameProject`, `GitBranchCreate`, `GitBranchCheckout`
  and the worktree `Create`, `Archive`, `Restore`, `Discard` and
  `RenameBranch` operations record a workspace change (the summary shows each
  workspace's branch). All of them go through one coalesced `sidebar` event
  emitter.
- **Deletions behind the manager.** `WorkspaceRepository::delete_workspace` /
  `delete_project` soft-delete their sessions in the same transaction and
  return the removed ids. Every caller announces them through
  `AgentManager::announce_sessions_removed` (remote workbench, the runtime's
  `WorkspaceHandle`, Bot home cleanup), so the session-removal bridge records
  `SessionRemoved` for each; the remote workbench also records them directly
  with the workspace change, and the host handle records the workspace change
  through `RemoteGateway::publish_workspaces_changed`.
- **Client mirror.** `WebRemoteBackend::sync_session_catalog` sends the
  mirror's `(catalog_epoch, revision)` and applies the answer: `full` replaces
  the rows, a delta upserts and removes and re-sorts like `ListSessions`
  (`last_message_at_ms` desc, id desc). It always returns the whole catalogue,
  so callers install it like a listing. An answer older than the mirror keeps
  the newer rows; a delta for a mirror that was reset meanwhile is re-read
  whole. `force_full` reads whole (a caller's own mutation).
- **Two-phase apply.** Each apply returns a `commit_token`. Until the caller
  calls `commit_session_catalog(token)` (after it installed the rows and every
  projection the answer flagged), the mirror's `cursor()` is empty and
  `holds()` is false: a caller that fails, is cancelled, or is superseded
  leaves the next sync reading whole. A token from an older apply commits
  nothing.
- **Events.** Only `subscribe_session_catalog_consumer()` (the desktop's
  focal pump, the phone's connection loop) drops a `sidebar` event whose
  payload names a revision the mirror holds committed (same epoch). A plain
  `subscribe()` (the desktop's pooled sidebar pumps) sees every event. A
  payload-less event from an older runtime is always the usual
  `ProjectionInvalidated(Sidebar)`.
- **Desktop.** Only the coalesced (invalidation) overview pass may use a delta;
  a direct `load_agent_overview` reads whole. The pass commits from its
  completion handler, after the generation and authority checks, and only
  when a flagged sidebar organisation was read and applied. The pass re-reads
  `ListWorkspaces` only when the delta flags workspaces, a row names a
  workspace the shell does not hold, or an optimistic project deletion is open,
  and `GetSidebarOrganization` only when it flags the sidebar.
- **Mobile.** With `session_catalog_delta()` the catalogue is read first; the
  workspace list (flagged, none held, or `IfStale` and stale), the sidebar
  (flagged) and the Bot overview (rows or sidebar changed, or full) follow only
  when needed. `WorkspaceReloadPolicy::Always` (after the reader's own
  mutation) reads whole. A resume or reconnect whose catalogue did not move
  costs one `ListSessionsSince`. The pass commits after the listing is
  installed, never when a flagged read or the unknown-workspace fallback
  failed, or when the reconnect loop dropped the reload.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Runtime without `catalog_delta_v1` | `ListSessions` as before; payload-less events pass through. |
| Client without `sidebar_event_payload_v1` | Its `sidebar` events carry no payload. |
| Revision older than the ring, other epoch, ahead of the log, or across a `Reset` | `full: true` with every root row. |
| Delta names an archived, deleted or delegated session | It is in `removed`; a client that never held it ignores it. |
| Event names a revision the mirror holds | No event reaches the UI and nothing is read. |
| Flagged projection read fails, or the pass is cancelled or superseded | Not committed; next pass reads whole. |
| A workspace or project deletion soft-deletes sessions | Each id is recorded as removed; the client mirror drops it. |
| The pooled sidebar pump and the focal overview share a transport | Only the focal consumer skips held events. |
| A host-side project rename | Recorded as a workspace change, like a remote `RenameProject`. |
| A client keeps the catalogue across restarts | It persists only the committed snapshot (`AgentBackend::committed_session_catalog`) and seeds it back (`seed_session_catalog`); a seed never replaces a catalogue the connection already read. |

### 5. Good / Base / Bad Cases

- Good: a rename on a 24-session runtime costs one `sidebar` event and one
  `ListSessionsSince` of one row (`catalog_delta_smoke`: 753 B against 20.5 KB
  for `ListSessions`), with no workspace or sidebar read.
- Base: an older runtime or client keeps the payload-less invalidation and the
  whole listing.
- Bad: send `ListSessionsSince` without the capability, trust a delta after a
  lagged broadcast, or keep a mirror revision after failing to read a
  projection it flagged.

### 6. Tests Required

- `catalog::tests` (server ring), the gateway and dispatcher tests listed in
  `remote-protocol.md`, `vibex-remote-client` `catalog::tests` (mirror apply,
  held revisions, stale answers, uncommitted applies) and backend tests
  (capability gate, cursor on the wire, held events dropped only for the
  catalogue consumer), `catalog_delta_smoke` (RPC count and bytes; a workspace
  deletion drops its sessions from the mirror), the DB deletion tests (removed
  ids returned),
  desktop `a_catalogue_delta_pass_reads_only_what_the_change_touched` (commit
  after install, none for a superseded pass or a failed flagged read) and
  `only_the_focal_pump_may_skip_held_sidebar_events`, mobile
  `a_catalogue_delta_reload_reads_only_what_the_change_touched` and
  `an_uninstalled_catalogue_read_is_never_committed`.

### 7. Wrong vs Correct

```text
Wrong: session update -> payload-less sidebar event -> ListSessions + ListWorkspaces + GetSidebarOrganization
Correct: session update -> sidebar event {revision} -> ListSessionsSince(held revision) -> one row
```

## Scenario: Authority Directory Browsing

### 1. Scope / Trigger

- Trigger: changing how a paired client picks a project directory on the
  authority host, the `browse_directories` workbench RPC, or the
  `VIBEX_WORKSPACE_ROOTS` deployment contract.
- The desktop picker is the consumer: in remote-client mode it must browse the
  runtime that will run the Agent, not the machine in front of the user.

### 2. Signatures

```text
RemoteWorkbenchRequest::BrowseDirectories(RemoteWorkbenchBrowseDirectoriesRequest { auth, path: Option<String> })
RemoteWorkbenchBrowseDirectoriesResponse { listing: RemoteWorkspaceDirectoryListing }
RemoteWorkspaceDirectoryListing { roots: Vec<String>, path: String, parent: Option<String>,
  entries: Vec<RemoteWorkspaceDirectoryEntry { name, path }> }
BackendOperation::WorkspaceBrowseDirectories
WorkspaceBackend::browse_authority_directories(path: Option<String>)
RemoteWorkbenchRuntime::with_browse_roots / browse_roots
VIBEX_WORKSPACE_ROOTS   # comma-separated absolute paths, default: the runtime home
```

### 3. Contracts

- `browse_directories` is a read: no idempotency key, authorized as
  `RemoteActionClass::ReadProject`, so a read-only device may browse.
- The authority resolves `path` and refuses anything that does not resolve
  inside a configured browse root; `None` lists the first root. Roots are
  canonicalized per request, so a mount that is not there yet matches nothing
  instead of widening the boundary.
- `parent` is absent exactly when `path` is a root: the client cannot climb
  above the boundary and must not synthesize a parent from the path string.
- Listings contain directories only, skip hidden entries, and sort
  case-insensitively, matching the desktop's local picker.
- Entry paths stay lexically inside the listing root (symlinks are not
  resolved), so following a symlinked directory re-runs the boundary check
  instead of smuggling an out-of-root path into the listing.
- Errors never echo a path the device was not allowed to see:
  `remote_directory_outside_roots`, `remote_directory_unavailable`,
  `remote_directory_not_directory`, `remote_directory_browse_unavailable`.
- `VIBEX_WORKSPACE_ROOTS` entries must be absolute and free of parent
  traversal; the headless environment parser and
  `DesktopRuntimeConfig::validate` both refuse the runtime otherwise.
- Only a backend that implements the RPC advertises the capability;
  `BackendCapabilitySnapshot::desktop_native_v1` omits it, so a native
  authority keeps browsing locally. A client paired with an authority that does
  not advertise it falls back to the local picker.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| `path` resolves outside every browse root | `remote_directory_outside_roots`; no listing and no path echo. |
| `path` does not resolve | `remote_directory_unavailable`. |
| `path` is a file | `remote_directory_not_directory`. |
| Runtime has no browse roots | `remote_directory_browse_unavailable`. |
| Symlink inside a root points outside it | The entry is listed with its in-root path; following it returns `remote_directory_outside_roots`. |
| `VIBEX_WORKSPACE_ROOTS` entry is relative or contains `..` | Startup fails with `workspace_browse_root_invalid` / `desktop_runtime_browse_root_invalid`. |
| Read-only device calls the RPC | Allowed (read class); the advertised capability follows `ReadProject`. |

### 5. Good / Base / Bad Cases

- Good: a desktop paired with a containerized `vibex-server` opens **Choose
  another directory**, sees `/data` and `/data/repos` under Places, browses into
  a checkout, and opens it; `open_workspace` then resolves the same path on the
  authority.
- Base: a runtime without `VIBEX_WORKSPACE_ROOTS` browses only its home, which
  is the only path the documented compose file persists.
- Bad: browse this machine and submit the local path to the authority; let the
  client compute `parent` itself and climb to `/`; list files or hidden
  entries; expose ancestors of a root as browse roots.

### 6. Tests Required

- `cargo test -p vibex-remote --lib browse` — root containment, boundary
  parent, hidden/file filtering, sorting, missing path, symlink escape, default
  root, and the dispatch-level read-only device case.
- `cargo test -p vibex-core --lib remote_workbench` — wire tag, operation kind,
  and listing round-trip.
- `cargo test -p vibex-remote-client --lib workspace` — the capability follows
  `ReadProject` for full-control and read-only devices.
- `cargo test -p vibex-desktop --lib directory_picker` — query-reads-as-path
  per filesystem, and root-folding breadcrumbs.
- `vibex-server config-check` with an invalid `VIBEX_WORKSPACE_ROOTS` entry
  must fail.

### 7. Wrong vs Correct

#### Wrong

```text
picker browses this machine, then submits the local path to the authority
browse_directories { path: "/home/ada/repo" } -> workspace_root_missing
roots: ["/"], parent: computed by the client from the path string
```

#### Correct

```text
picker browses the authority inside VIBEX_WORKSPACE_ROOTS and submits a path it listed
browse_directories { path: null } -> roots ["/data", "/data/repos"], path "/data"
follow-up browse uses the returned parent; none is offered at a root
```

## Legacy `0.4` Compatibility Envelope

Existing `0.4` HTTP and `/ws` routes remain frozen compatibility endpoints
alongside Remote Protocol v2 (`/ws/v2`):

- **Core DTOs** (`crates/core/src/remote.rs`): `RemoteProtocolVersion`,
  `RemoteCapabilitySummary`, `RemoteHandshakeRequest`/`Response`,
  `RemoteRequestEnvelope`, `RemoteResponseEnvelope`, `RemoteLiveEventEnvelope`,
  `RemoteCatchUpRequest`/`Response`, `RemoteHealthStatus`, `RemoteServiceInfo`.
- **Routes**: `GET /health`, `GET /api/info`, `GET /ws`, `POST /api/agent`,
  `POST /api/workbench`, `POST /api/provider`.
- **Invariants**:
  - `RemoteResponseEnvelope` preserves `request_id` and `correlation_id` for
    both success and error responses.
  - `RemoteLiveEventEnvelope` carries a monotonic sequence per channel so
    reconnect uses authoritative catch-up before applying live events.
  - `crates/remote` defaults to disabled, loopback-only configuration; `/api/info`
    reports whether the service is enabled and whether a public listener is
    configured.
  - Unsupported operation returns `capability/remote_unsupported_operation`;
    invalid WebSocket JSON returns `validation/remote_invalid_envelope`.
- **Tests**: core serde round-trip for envelope payloads and correlation
  propagation; route tests for `/health`, `/api/info`, and `/ws` handshake and
  unsupported-operation errors.

## Remote Auth, Permissions (`RemoteActionClass`), and Audit Matrix

Every remote domain operation authenticates and authorizes against
`RemoteTrustService` before touching any authoritative runtime service (for
pairing lifecycle and device trust storage details, see
[Remote Protocol v2](./remote-protocol.md#pairing-and-device-trust)).

### Signatures

```text
RemoteDevicePermissionLevel = read_only | approve_only | full_control
RemoteDeviceStatus = pending | active | revoked
RemoteAuthProof / RemoteAuthContext
RemoteActionClass =
  ReadProject | ReadAgentSession | ReadProviderSettings |
  ResolvePermission |
  MutateAgentSession | MutateFile | MutateGit | MutateTerminal |
  MutateProviderSettings | MutateAgentAuthentication | MutateDeviceManagement
RemoteAuditAction / RemoteAuditTargetKind / RemoteAuditOutcome / RemoteAuditRecord

RemoteTrustService::authenticate(proof) -> RemoteAuthContext
RemoteTrustService::authorize_action(auth_context, action_class) -> () | VibexError
```

### Contracts & Error Matrix

- `RemoteAuthContext` is derived server-side from an active paired device and
  valid proof; unknown, revoked, or invalid-proof callers fail before permission
  checks.
- Permission levels are generic and provider-neutral:
  - `read_only`: read classes only (`ReadProject`, `ReadAgentSession`,
    `ReadProviderSettings`).
  - `approve_only`: reads plus `ResolvePermission`.
  - `full_control`: all supported mutation classes (including session lifecycle,
    file/Git/terminal mutations, Provider health probes, Agent authentication,
    and device management).
- Audit records are redacted and never store pairing codes, auth tokens,
  terminal input/output, file contents, full diffs/patches, prompt bodies,
  provider secrets, or native configuration payloads.

| Condition | Error code |
| --- | --- |
| Unknown device | `remote/remote_device_unknown` |
| Revoked device | `remote/remote_device_revoked` |
| Invalid auth proof | `remote/remote_auth_invalid` |
| Invalid / expired pairing code | `remote/remote_pairing_code_invalid` / `remote/remote_pairing_code_expired` |
| Insufficient permission level | `permission/remote_permission_denied` |

Tests cover core serde contracts, DB repository tests for devices/pairing/audit,
and service tests for auth, revocation, permission denial, and audit redaction.

## Scenario: Remote Agent Sessions and Timeline Catch-Up

### 1. Scope / Trigger

- Trigger: changing `crates/remote` Agent session dispatch against
  `crates/agent::AgentManager` or reconnect-safe timeline catch-up.

### 2. Signatures

Core DTO source of truth:

```text
RemoteAgentOperationKind =
  list_sessions | get_session | fetch_timeline | send_message |
  interrupt | resolve_permission | catch_up

RemoteAgentRequest =
  list_sessions(RemoteAgentSessionListRequest)
  get_session(RemoteAgentSessionDetailRequest)
  fetch_timeline(RemoteAgentTimelineFetchRequest)
  send_message(RemoteAgentSendMessageRequest)
  interrupt(RemoteAgentInterruptRequest)
  resolve_permission(RemoteAgentResolvePermissionRequest)
  catch_up(RemoteAgentCatchUpRequest)

RemoteAgentTimelineCursor { session_id, after_sequence }
RemoteAgentCatchUpResponse { events, next_cursors, compacted, has_more? }
```

Dispatch paths:

```text
POST /api/agent | GET /ws | GET /ws/v2
  operation = agent_session, payload = RemoteAgentRequest
  -> typed remote Agent response | VibexError

crates/remote -> Arc<AgentManager> -> AgentManager::{list_sessions,
  get_session, fetch_timeline, send_message, interrupt, resolve_permission}
```

### 3. Contracts

- `crates/core/src/remote.rs` owns every `RemoteAgent*` request/response type.
- Remote Agent request payloads carry `RemoteAuthProof` (or run on an
  authenticated v2 connection); auth tokens are used only for server-side
  authentication and must not be copied into audit summaries.
- Remote Agent responses reuse canonical `AgentSession`, `AgentSessionSummary`,
  `FetchTimelineRequest`, `TimelinePage`, `TimelineItem`,
  `SendAgentMessageRequest`, and `ResolvePermissionRequest` contracts instead
  of defining provider-specific remote variants.
- `RemoteAgentTimelineCursor.after_sequence` is the authoritative per-session
  timeline sequence. Catch-up calls `AgentManager::fetch_timeline` and wraps
  missed timeline items in `RemoteLiveEventEnvelope` on the `agent_session`
  channel.
- Permission resolution stamps the authenticated responder `device_id` on the
  resolution before delegating to `AgentManager`.

### 4. Validation & Error Matrix

- Missing Agent payload -> `validation/remote_agent_payload_missing`.
- Invalid Agent payload -> `validation/remote_agent_payload_invalid`.
- Agent support not wired into router -> `capability/remote_agent_sessions_unavailable`.
- Unknown/revoked/bad-token device -> existing remote auth errors from
  `RemoteTrustService`.
- `read_only` send/interrupt -> `permission/remote_permission_denied`.
- Mismatched permission resolution outer/inner request id or session id ->
  `validation/remote_permission_resolution_invalid`.
- Negative or otherwise invalid timeline sequence conversion ->
  `remote/remote_agent_timeline_sequence_invalid`.
- Missing session id -> `validation/session_not_found` from `AgentManager`.

### 5. Good / Base / Bad Cases

- Good: a read-only paired device can list Agent sessions, fetch a timeline,
  reconnect with `after_sequence`, and receive missed `agent_session` events
  before applying any later live stream.
- Base: an approve-only device can read sessions and resolve permission
  requests, and the server stamps the remote responder device id on the
  resolution before delegating to `AgentManager`.
- Bad: a read-only device sends an Agent message; the operation is denied
  before `AgentManager::send_message`, and the audit summary must not include
  the prompt body or auth token.

### 6. Tests Required

- Core serde tests for tagged `RemoteAgentRequest` payloads and
  `RemoteAgentTimelineCursor`.
- Remote route tests for authenticated session list and catch-up response
  cursor advancement.
- Permission tests proving read-only denial for `send_message` or `interrupt`
  and redacted audit summaries.
- WebSocket tests proving `operation = agent_session` dispatch can perform
  authenticated catch-up and preserves request ids.

### 7. Wrong vs Correct

#### Wrong

```text
native mobile reconnect -> subscribe live events -> assume no frames were missed
```

This loses timeline items when the mobile app suspends or the WebSocket
reconnects.

#### Correct

```text
native mobile reconnect
  -> authenticate device
  -> catch_up(session_id, after_sequence)
  -> apply authoritative timeline events
  -> then process later live events
```

Catch-up uses the PC-side `AgentManager` timeline as the source of truth.

## Scenario: Workspace, File, Git, and Terminal Remote APIs

### 1. Scope / Trigger

- Trigger: changing authenticated remote workbench APIs for workspace summaries,
  workspace-contained files, Git review/actions, and terminal snapshots/actions.
- The PC desktop runtime remains authoritative.

### 2. Signatures

Core DTO source of truth:

```text
RemoteWorkbenchOperationKind =
  list_workspaces | open_workspace | browse_directories |
  file_list_tree | file_read | file_search | file_write | file_delete |
  file_rename |
  git_status | git_diff | git_stage | git_unstage | git_revert |
  git_commit | git_history | git_commit_detail | git_blame |
  git_branch_list | git_branch_create | git_branch_checkout |
  git_remote_action |
  terminal_list | terminal_create | terminal_snapshot | terminal_write |
  terminal_resize | terminal_kill

RemoteWorkbenchRequest =
  tagged union carrying RemoteAuthProof plus canonical workspace/file/Git/
  terminal request DTOs
```

Dispatch paths and composition:

```text
POST /api/workbench | GET /ws | GET /ws/v2
  operation = workspace_file | git | terminal, payload = RemoteWorkbenchRequest
  -> typed remote workbench response | VibexError

DesktopRuntime -> build_router_with_agent_and_workbench(
  RemoteWorkbenchRuntime { db_path, terminals }
)
```

### 3. Contracts

- `crates/core/src/remote.rs` owns every `RemoteWorkbench*`, `RemoteFile*`,
  `RemoteGit*`, and `RemoteTerminal*` request/response type.
- `crates/remote` authenticates every workbench request with
  `RemoteTrustService`, then delegates business behavior to existing
  `WorkspaceRepository`, `WorkspaceFileService`, `vibex_git`, and
  `TerminalManager` APIs.
- Read operations map to `RemoteActionClass::ReadProject`.
- File writes/deletes/renames map to `RemoteActionClass::MutateFile`.
- Git stage/unstage/revert/commit/branch/remote actions map to
  `RemoteActionClass::MutateGit`.
- Terminal create/write/resize/kill map to `RemoteActionClass::MutateTerminal`.
- `read_only` and `approve_only` devices may use read-only workbench APIs only.
  `full_control` is required for file/Git/terminal mutations.
- Mutating outcomes are audited with redacted summaries containing operation,
  workspace, path count, branch, or terminal id style metadata only. Audit rows
  must not store file contents, terminal input/output, full diffs/patches,
  prompts, pairing codes, auth tokens, provider credentials, or private remote
  URLs.
- Router capabilities set `supports_workspace_files`, `supports_git`, and
  `supports_terminal` only when a `RemoteWorkbenchRuntime` is wired.

### 4. Validation & Error Matrix

- Missing workbench payload -> `validation/remote_workbench_payload_missing`.
- Invalid workbench payload -> `validation/remote_workbench_payload_invalid`.
- Workbench runtime not wired -> `capability/remote_workbench_unavailable`.
- Unknown/revoked/bad-token device -> existing remote auth errors from
  `RemoteTrustService`.
- `read_only` / `approve_only` file, Git, or terminal mutation ->
  `permission/remote_permission_denied`.
- Missing workspace -> `validation/workspace_not_found`.
- Filesystem containment, Git path validation, and terminal lifecycle errors
  must come from the existing service crates.

### 5. Good / Base / Bad Cases

- Good: a read-only paired mobile client can list workspaces, read a workspace
  file, inspect Git status/diff/history, and list or snapshot terminals.
- Base: a full-control paired device can write a file, stage Git paths, or write
  to a terminal, and the PC records a redacted audit row for the mutation
  outcome.
- Bad: a read-only device sends terminal input or file content; the operation is
  denied before the service side effect, and the audit summary does not contain
  that payload content.

### 6. Tests Required

- Core serde tests for `RemoteWorkbenchRequest` tagged payloads.
- Remote route tests for authenticated file read/list style requests.
- Permission tests proving read-only denial for file, Git, and terminal
  mutations.
- Audit redaction tests proving mutation payload content and auth tokens are
  not persisted.
- Targeted Rust checks: `cargo test -p vibex-core remote`,
  `cargo test -p vibex-remote`, `cargo test -p vibex-fs`,
  `cargo test -p vibex-git`, `cargo test -p vibex-terminal`, and
  `cargo check -p vibex-desktop`.

### 7. Wrong vs Correct

#### Wrong

```text
POST /api/git/stage
  -> parse ad hoc auth
  -> call git stage
  -> write audit row with full patch or command payload
```

This creates a second protocol shape, bypasses the shared envelope/correlation
contract, and risks persisting sensitive workspace contents.

#### Correct

```text
RemoteRequestEnvelope(operation = git, payload = RemoteWorkbenchRequest::GitStage)
  -> authenticate RemoteAuthProof
  -> authorize RemoteActionClass::MutateGit
  -> call vibex_git::stage
  -> audit redacted operation/path-count outcome
  -> RemoteResponseEnvelope preserving request id and correlation id
```

Workbench APIs use the same remote envelope and permission model as Agent
remote APIs while delegating filesystem, Git, and terminal behavior to the
existing service crates.

## Scenario: Remote Provider Settings Safe Actions

### 1. Scope / Trigger

- Trigger: changing authenticated remote Provider settings summaries and safe
  Provider actions for paired remote clients.
- The PC runtime remains authoritative for Provider profiles, health, usage,
  failover, and injection preview. Native config export apply/rollback, native
  import apply, and direct Provider SDK calls from mobile remain out of scope.

### 2. Signatures

Core DTO source of truth:

```text
RemoteProviderOperationKind =
  list_profiles | preview_injection | list_health_summaries |
  run_health_probes | list_usage_summaries |
  list_failover_recommendations | list_agent_summaries

RemoteProviderRequest =
  list_profiles(RemoteProviderProfileListRequest)
  preview_injection(RemoteProviderInjectionPreviewRequest)
  list_health_summaries(RemoteProviderHealthSummaryListRequest)
  run_health_probes(RemoteProviderRunHealthProbesRequest)
  list_usage_summaries(RemoteProviderUsageSummaryListRequest)
  list_failover_recommendations(RemoteProviderFailoverRecommendationListRequest)
  list_agent_summaries(RemoteAgentConfigSummaryListRequest)
```

Dispatch paths and composition:

```text
POST /api/provider | GET /ws | GET /ws/v2
  operation = provider_settings, payload = RemoteProviderRequest
  -> typed remote Provider response | VibexError

DesktopRuntime -> RemoteProviderRuntime { db_path } -> ProviderConfigService(db_path)
```

### 3. Contracts

- `crates/core/src/remote.rs` owns every `RemoteProvider*` request/response type.
- `crates/remote` authenticates every Provider request with
  `RemoteTrustService`, then delegates Provider behavior to
  `ProviderConfigService`.
- Provider profile listing returns `ProviderProfileSummary`, not full
  `ProviderProfile`, so remote clients do not receive secret references or
  low-level native configuration details.
- Injection preview returns `ProviderInjectionPreview` but remote dispatch must
  force `persist = false`; read-only remote preview requests must not write
  preview records.
- Read operations map to `RemoteActionClass::ReadProviderSettings` and are
  allowed for `read_only`, `approve_only`, and `full_control` devices.
- Safe Provider mutations such as `run_health_probes` map to
  `RemoteActionClass::MutateProviderSettings`; `full_control` is required.
- Mutating Provider outcomes are audited with target kind `provider_settings`
  and redacted summaries containing operation names/counts only. Audit rows
  must not store Provider secrets, auth tokens, pairing codes, terminal input,
  native config contents, prompt bodies, or raw env values.
- Router capabilities set `supports_provider_settings` and include the
  `provider` live-event channel only when a `RemoteProviderRuntime` is wired.

### 4. Validation & Error Matrix

- Missing Provider payload -> `validation/remote_provider_payload_missing`.
- Invalid Provider payload -> `validation/remote_provider_payload_invalid`.
- Provider runtime not wired -> `capability/remote_provider_settings_unavailable`.
- Unknown/revoked/bad-token device -> existing remote auth errors from
  `RemoteTrustService`.
- `read_only` / `approve_only` safe mutation such as `run_health_probes` ->
  `permission/remote_permission_denied`.
- Missing Provider profile in preview/probe filters -> existing
  `ProviderConfigService` validation error such as `provider_profile_not_found`.

### 5. Good / Base / Bad Cases

- Good: a read-only paired mobile client can list Provider profile summaries,
  fetch a redacted injection preview, health summaries, usage summaries, and
  failover recommendations.
- Base: a full-control paired mobile client can run deterministic Provider
  health probes and receives refreshed summaries while the PC records a redacted
  audit row for the safe action.
- Bad: a read-only client attempts to run health probes or native config export
  apply; the operation is denied or unavailable before any side effect, and no
  Provider secret/native file content is returned to mobile.

### 6. Tests Required

- Core serde tests for `RemoteProviderRequest` tagged payloads.
- Remote route tests for read-only profile list and redacted injection preview.
- Permission tests proving read-only denial and full-control success for
  `run_health_probes`.
- Audit redaction tests proving auth tokens and Provider secrets are not
  persisted in remote audit summaries.
- `pnpm check:mobile-native` and native mobile tests for Provider settings
  capability, unsupported, loading, error, empty, and permission-gated
  safe-action states.

### 7. Wrong vs Correct

#### Wrong

```text
POST /api/provider/native-export-apply
  -> accept remote request
  -> write ~/.codex/config.toml
  -> return native config diff and secret env values
```

This bypasses the staged native export confirmation contract, exposes native
configuration detail to native mobile, and weakens remote device permissions.

#### Correct

```text
RemoteRequestEnvelope(
  operation = provider_settings,
  payload = RemoteProviderRequest::RunHealthProbes
)
  -> authenticate RemoteAuthProof
  -> authorize RemoteActionClass::MutateProviderSettings
  -> call ProviderConfigService::run_health_probes
  -> audit redacted operation/count outcome
  -> RemoteResponseEnvelope preserving request id and correlation id
```

Remote Provider settings use the same envelope, permission, and audit model as
Agent/workbench remote APIs while keeping native config writes out of scope.

## Scenario: Remote Seamless Runtime Selection

### 1. Scope / Trigger

- Trigger: Desktop and paired Remote clients must read and change the same
  provider-neutral Agent/authentication-source/model selection without adding a
  second switch-then-send protocol.
- The PC runtime owns Catalog assembly and durable desired/effective state.
  `vibex-remote` owns only authenticated transport and authorization.

### 2. Signatures

```text
RemoteAgentRequest::ListRuntimeOptions { auth }
  -> RemoteAgentRuntimeOptionsResponse { catalog }

RemoteAgentRequest::SetDesiredRuntime { auth, request }
  -> RemoteAgentSetDesiredRuntimeResponse { state }

RemoteAgentRequest::CancelRuntimeSwitch { auth, request }
  -> RemoteAgentCancelRuntimeSwitchResponse { state }

trait RemoteRuntimeOptionCatalogSource: Send + Sync {
  list_runtime_options() -> SessionRuntimeOptionCatalog
}

RemoteCapabilitySummary.supportsSeamlessRuntimeSelection: bool
RemoteCapabilitySummary.supportsAgentAccountAuth: bool
```

### 3. Contracts

- `DesktopRuntime` builds one `RuntimeOptionCatalogService` and shares it with
  both local desktop backends and `RemoteDispatcher`. Remote code must not
  rebuild Provider/model evidence or depend on an ACP adapter.
- The capability is true only when both runtime selection and the Catalog
  source are wired. It uses a serde default of `false`, so older service-info
  payloads fail closed.
- `ListRuntimeOptions.supportsAgentAccountAuth` is a client capability fence.
  When false/omitted, the server removes AgentAccount source summaries and
  options before serialization so old clients never see unknown tagged variants.
- `list_runtime_options` requires `ReadAgentSession`; `set_desired_runtime` and
  `cancel_runtime_switch` require `MutateAgentSession`. Authentication and
  authorization happen before any service call.
- Requests reuse `SetDesiredAgentSessionRuntimeRequest` and
  `CancelAgentSessionRuntimeSwitchRequest`, including session revision,
  selection revision, idempotency key, and exact pending switch id.
- Responses reuse the canonical redacted Catalog and selection state. They do
  not expose secrets, commands, base URLs, native session ids, process ids,
  binding history, adapter identity, or raw Provider payloads.
- Message sending remains `SendAgentMessageRequest(desiredRuntime,
  messageIdempotencyKey, ...)`; Remote must not wait for a switch before
  submitting a normal message.

### 4. Validation & Error Matrix

- Catalog source missing -> `remote_agent_runtime_catalog_unavailable`.
- Runtime selection service missing ->
  `remote_agent_runtime_selection_unavailable`.
- Read-only device lists the Catalog -> allowed.
- Read-only or approve-only device sets/cancels desired runtime ->
  `remote_permission_denied` before side effects.
- Stale session/selection revision -> canonical CAS conflict from
  `RuntimeSelectionService`; the client must refetch.
- Old service payload without the capability field -> unsupported, not an
  optimistic feature enable.

### 5. Good / Base / Bad Cases

- Good: Desktop and Remote receive the same ordered Catalog, a full-control
  Remote device sets desired state, and both surfaces converge through the
  authoritative revisions.
- Base: a read-only device renders the effective selection and Catalog but its
  selectors are disabled.
- Bad: Remote reconstructs models from Provider profiles or accepts a local
  desired value as committed effective state.

### 6. Tests Required

- Core serde tests assert tagged request names, canonical nested DTOs, and the
  backward capability default.
- Remote tests inject a deterministic Catalog, assert read authorization,
  assert mutation denial before dispatch, and verify serialized output omits
  auth tokens.
- Desktop runtime wiring tests prove local desktop and Remote share the same
  Catalog source.
- Run `cargo test -p vibex-core -p vibex-remote -p vibex-desktop-runtime -p vibex-desktop`
  and `pnpm check:mobile-native` after changing the contract.

### 7. Wrong vs Correct

#### Wrong

```text
Remote UI -> POST /switch-and-wait -> rebuild Provider models in Remote
          -> wait for effective -> send message
```

This duplicates Catalog ownership, bypasses durable queue ordering, and turns a
transient connection into correctness authority.

#### Correct

```text
Remote UI -> list_runtime_options (ReadAgentSession)
          -> set_desired_runtime (MutateAgentSession + CAS)
          -> send_message(desiredRuntime, stable idempotency key)
          -> poll authoritative selection/submission state
```

## Scenario: Native Mobile Remote Workbench and Agent Lifecycle

### 1. Scope / Trigger

- Trigger: native mobile exposes Files, Git, Terminal, Provider/Agent status,
  runtime selection, and Agent session create/rename/archive/delete against a
  paired runtime.
- The runtime host remains the only state authority. Native mobile must not
  open a local workspace, access its own filesystem or Git repository, own a
  PTY, launch an Agent, or read/write native Provider configuration directly.
- This scenario refines the earlier workbench, Provider, and seamless runtime
  contracts with the mobile interaction and concurrency rules required for a
  production client.

### 2. Signatures

```text
RemoteAgentRequest +=
  create_session(RemoteAgentCreateSessionRequest {
    auth, request: CreateAgentSessionRequest
  }) -> RemoteAgentCreateSessionResponse { session }
  rename_session(RemoteAgentRenameSessionRequest {
    auth, request: RenameAgentSessionRequest
  }) -> RemoteAgentRenameSessionResponse { session }
  archive_session(RemoteAgentSessionActionRequest { auth, session_id })
    -> RemoteAgentSessionActionResponse { completed }
  delete_session(RemoteAgentSessionActionRequest { auth, session_id })
    -> RemoteAgentSessionActionResponse { completed }

RemoteProviderRequest +=
  list_agent_summaries(RemoteAgentConfigSummaryListRequest {
    auth, include_disabled
  }) -> RemoteAgentConfigSummaryListResponse {
    agents: Vec<RemoteAgentConfigSummary>
  }

RemoteAgentConfigSummary {
  id, label, enabled, installed, configured, config_status,
  runtime_status, model_count, updated_at_ms
}

FileReadResponse { ..., content_revision }
FileWriteRequest { ..., expected_revision, encoding, line_ending }

RemoteMutationContract {
  idempotency_key, expected_revision, expected_generation
}
```

### 3. Contracts

- Session creation accepts only a workspace already published by the authority
  (the Desktop, or the headless `vibex-server` that owns the runtime).
  `crates/remote` canonicalizes the requested root, finds an active
  `WorkspaceRepository::list()` entry with both the same canonical root and
  `WorkspaceMode`, and replaces the client-supplied root with the stored
  authoritative root before calling `AgentManager::create_session`.
- The authority names the recoverable failures instead of collapsing them into
  the unpublished rejection. It reports `remote_agent_workspace_root_missing`
  when an active row carries the requested root and mode but that directory no
  longer resolves on the authority host, and
  `remote_agent_workspace_mode_mismatch` when the root is published with a
  different mode. Both are only reachable for a root the device already sees
  through `ListWorkspaces`, so neither adds a filesystem oracle. Diagnostic
  detail stays limited to the workspace id: a rejection never echoes an
  authority path, and the unpublished case stays indistinguishable from a
  nonexistent path.
- A client may only request the mode the authority recorded for the workspace.
  Changing the mode is a worktree-create operation: the client creates the
  worktree first and targets the workspace that operation returns. Sending a
  `WorkspaceMode` the workspace was never published with is a client bug, and
  the authority reports it as `remote_agent_workspace_mode_mismatch` instead of
  publishing a workspace the client invented.
- Temporary session workspaces are authoritative state, not scratch space: a
  session keeps referencing its root by workspace id, so the root
  `EnsureTemporarySessionRoot` creates and publishes lives beside the
  authoritative database (`<runtime home>/tmp/vibex/sessions`) instead of in
  the operating system's temporary directory. A container recreation or a host
  reboot empties the latter while the workspace row survives in the database,
  which leaves a published workspace whose directory is gone.
- Session create, rename, archive, and delete require
  `RemoteActionClass::MutateAgentSession` (`full_control`). Their audit rows
  contain only operation, stable target id, and success metadata; titles,
  workspace roots, auth tokens, and runtime configuration are excluded.
- File saves carry the revision returned by the last desktop read. A
  `file_external_revision_changed` conflict preserves both the unsaved mobile
  buffer and the newly read desktop version. The UI offers an explicit
  `Use desktop version` action; it must never silently overwrite either side.
- Git stage/unstage and commit use canonical backend mutations. Commit requires
  a visible confirmation step after the user enters the message.
- Terminal create/attach/input/resize/kill always target the desktop
  `TerminalManager`. Attach uses the current transport generation/session epoch
  and a sequence cursor; a generation mismatch or stream gap requires a reset
  snapshot. Killing a terminal requires confirmation, and confirmation is
  rejected if the selected terminal id changed meanwhile.
- Provider/Agent management returns redacted projections only.
  `RemoteAgentConfigSummary` is deliberately distinct from
  `AgentSnapshotEntry`; command lines, environment values, parameters, native
  paths, diagnostics, raw Provider records, and every `Secret` value are
  desktop-only and must not be added to a remote DTO or debug/audit payload.
- Provider health probes, runtime probe mutations, session lifecycle, runtime
  changes, file writes, Git mutations, and terminal mutations require
  `full_control`. Read-only devices may render published summaries and
  read-only workbench state but must not receive an enabled mutation control.
- Mobile management and runtime requests carry local monotonically increasing
  request generations. A completion is applied only when its generation and,
  for runtime calls, its session id still match. Refresh, workspace/session
  changes, and suspend invalidate older completions and clear only the busy
  state owned by the invalidated generation.
- Runtime selectors render unavailable Catalog options as disabled. Reasoning,
  mode, toggle, select, and optional string features expose `Default` by
  omitting the override. Whitespace-only string input removes an override;
  any non-empty input is preserved byte-for-byte and is never replaced by the
  Catalog display default. Applying a runtime sends the authoritative session
  and selection revisions with a fresh idempotency key.

### 4. Validation & Error Matrix

- Session root is not published by the authority, cannot be canonicalized, or
  is no longer active ->
  `validation/remote_agent_workspace_not_published` with no path diagnostic.
- A published workspace's recorded directory no longer resolves on the
  authority host -> `validation/remote_agent_workspace_root_missing`; the
  client is told to open the workspace again or choose another project, and no
  authority path is echoed.
- The requested root is published with a different `WorkspaceMode` ->
  `validation/remote_agent_workspace_mode_mismatch`; a session uses the mode
  the authority recorded, so the client has to select the workspace again
  rather than retarget it.
- `read_only` or `approve_only` attempts any lifecycle/workbench/Provider/
  runtime mutation -> `permission/remote_permission_denied` before side effects.
- File save revision differs from desktop ->
  `conflict/file_external_revision_changed`; preserve both versions for an
  explicit user choice.
- File conflict version was invalidated before reload ->
  `conflict/mobile_file_conflict_version_unavailable`.
- Terminal selection changes after close prompt ->
  `conflict/mobile_terminal_close_target_changed` and do not kill a terminal.
- Runtime Catalog option is unavailable -> it cannot be selected or applied.
- Runtime string override is longer than 256 bytes ->
  `mobile_runtime_feature_value_too_long` and do not submit.
- Stale runtime session/selection revisions -> canonical CAS conflict; refresh
  Catalog and selection state rather than treating the draft as committed.
- Async completion generation or session fence does not match -> discard the
  completion without changing the current surface, error, or authoritative
  state.

### 5. Good / Base / Bad Cases

- Good: a full-control device opens a published workspace, edits a revisioned
  file, stages and commits reviewed changes, operates a desktop terminal,
  checks Provider health, and switches the selected session runtime; all state
  converges from desktop responses and audit summaries remain redacted.
- Base: a read-only device browses files, Git state, terminal snapshots,
  redacted Agent/Provider summaries, and the runtime Catalog with mutation
  controls disabled.
- Bad: mobile creates a session for an arbitrary native path, serializes an
  Agent command/env record, applies a stale runtime response to a newly selected
  session, overwrites a conflicting file, or kills a terminal with one tap.

### 6. Tests Required

- `vibex-core`: serde round trips and stable operation tags for Agent lifecycle
  requests; `RemoteAgentConfigSummary` serialization proves private Agent
  fields are absent.
- `vibex-remote`: lifecycle permission and redacted audit coverage; published
  workspace canonical-root plus `WorkspaceMode` acceptance; unpublished,
  mismatched, and malicious-root rejection without path diagnostics; a
  published workspace whose root directory was removed reports
  `remote_agent_workspace_root_missing` with the workspace id as its only
  diagnostic; the temporary session root is derived from the database location
  and stays usable after the authority publishes it.
- `vibex-remote-client`: lifecycle dispatch/capability mapping, mutation
  revision/generation propagation, and decoded Agent summaries remain the
  dedicated redacted DTO.
- `vibex-ui`: revision-conflict tests preserve local and server buffers and
  support explicit reload; shared workbench controllers retain their existing
  capability and stale-completion tests.
- `vibex-mobile`: native build/tests cover pairing, reconnect, composer
  drafts, generation/session fences, runtime defaults/unavailable options, and
  terminal close confirmation.
- Required integration gates after contract changes: targeted package tests,
  no-dependency Clippy with warnings denied, `pnpm check:mobile-native`, graph
  and license checks, and the local Relay smoke test.

### 7. Wrong vs Correct

#### Wrong

```text
mobile path / secret-bearing AgentSnapshotEntry / local draft
  -> open local files or PTY
  -> mutate without full_control or confirmation
  -> accept whichever async response completes last
```

This makes mobile a second runtime authority, leaks desktop-only configuration,
and permits stale or destructive actions against the wrong resource.

#### Correct

```text
paired mobile request
  -> authenticate + authorize on desktop
  -> resolve a published workspace and canonical service DTO
  -> execute through DesktopRuntime-owned services
  -> return a redacted, revisioned response
  -> apply only when generation and resource fences still match
  -> require explicit resolution for conflicts and destructive actions
```

## Scenario: Remote Agent Default Account Authentication

### 1. Scope / Trigger

- Trigger: a paired mobile client needs the same redacted Agent default
  account state, login methods, operation progress, verification, model refresh,
  logout impact, and logout action as GPUI Desktop.
- `DesktopRuntime` remains the only credential/process authority. Remote and
  Relay carry typed requests and safe progress only; they never authenticate
  directly against an Agent or inspect its state home.

### 2. Signatures

```text
RemoteCapabilitySummary.supportsAgentAccountAuth: bool

RemoteAgentRequest =
  ListAuthContexts { auth }
  | ListAuthMethods { auth, agent_id }
  | AuthenticateContext { auth, request }
  | GetAuthenticationOperation { auth, operation_id }
  | CancelContextAuthentication { auth, request }
  | VerifyAuthContext { auth, request }
  | RefreshAuthModels { auth, request }
  | PreviewAuthLogout { auth, auth_context_id }
  | LogoutAuthContext { auth, request }

trait RemoteAgentAuthContextSource {
  list_auth_contexts() -> Vec<AgentAuthContext>
  list_auth_methods(agent_id) -> AgentAuthCatalog
  authenticate_context(request) -> AgentAuthContextAuthenticateResult
  get_authentication_operation(operation_id) -> AgentAuthenticationOperation
  cancel_authentication(request) -> AgentAuthContextMutationResult
  verify_context(request) -> AgentAuthContextMutationResult
  refresh_models(request) -> AgentAuthContextMutationResult
  logout_preview(auth_context_id) -> AgentAuthContextLogoutPreview
  logout(request) -> AgentAuthContextMutationResult
}
```

### 3. Contracts

- The service advertises `supportsAgentAccountAuth` only when an authoritative
  `RemoteAgentAuthContextSource` is wired. The capability defaults to false for
  old server payloads and clients must hide/disable account actions when false.
- Context and method listing require `ReadAgentSession`. Responses contain
  bounded ids, status, revision, account hint, advertised method metadata,
  action location, model descriptors, and timestamps only.
- Authenticate, operation-status query, cancel, verify, refresh models, logout
  preview, and logout all require `MutateAgentAuthentication`; only
  `full_control` devices have it. Operation status remains mutation-class
  because it can reveal a sensitive login workflow and is polled only by the
  device that controls that workflow.
- Every mutation reuses the canonical context request, including operation id,
  expected context revision, and confirmed affected-session count. Remote does
  not invent an account id, revision, model list, or logout impact.
- Host browser, device-code, host terminal, and remote-attachable terminal are
  explicit execution locations. A remote client renders the returned action;
  it does not assume a PC loopback OAuth callback can run on the phone.
- Authentication operation state is durable and queryable. Disconnecting the
  client does not cancel the host operation; cancellation is an explicit typed
  request with the same operation/context/revision fence.
- Each authentication mutation writes a bounded audit record with target kind
  `agent_authentication`, target context id, safe operation label, device id,
  request/correlation ids, and success/failure. Listing and status polling do
  not copy account payloads into audit details.
- `safe_remote_agent_auth_error` preserves a stable safe code/category and
  replaces diagnostic text. Responses/audit/logs must not contain token,
  cookie, OAuth state, device code, environment values, raw terminal output,
  native state-home path, command, process/native session id, or ACP payload.
- Runtime catalog negotiation is separate: a client must set
  `supportsAgentAccountAuth=true` on `ListRuntimeOptions` before account source
  variants are included. Older clients receive a Provider-only projection.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Account source is not wired | `remote_agent_account_auth_unavailable`; no partial local fallback. |
| Service/client capability is false | hide account actions; catalog response is Provider-only. |
| Unknown/revoked/bad-token device | normal remote authentication error before source call. |
| Read-only device lists contexts/methods | allowed with redacted DTOs. |
| Read-only/approve-only device invokes any account mutation/status/preview | `remote_permission_denied` before source call or audit success. |
| Full-control request has stale context revision | canonical `agent_auth_context_revision_conflict`; client refetches. |
| Logout confirmed count is stale | `agent_auth_context_in_use_changed`; request a new preview. |
| Backend error contains sensitive diagnostics | return the safe mapped error and bounded failed audit only. |
| Remote disconnects during login | host operation continues; client may query by operation id after reconnect. |

### 5. Good / Base / Bad Cases

- Good: a read-only phone lists "Codex default account" and its safe status but
  cannot start login or switch a session's auth source.
- Good: a full-control mobile client starts a remote-attachable terminal login,
  reconnects, queries the same operation id, verifies the account, refreshes
  models, and receives the new context revision.
- Good: logout preview reports two Vibex session ids; logout succeeds only when
  the client echoes count two and an audit row records the safe action.
- Base: an older client omits the capability field and receives the same
  Provider-only catalog shape it already understands.
- Bad: return an OAuth URL/device code in durable operation JSON, let Relay
  launch the Agent, expose a raw terminal transcript, or allow approve-only
  devices to poll/manage authentication.

### 6. Tests Required

- Core serde tests cover every tagged request/response, capability default,
  safe Debug output, and absence of auth tokens in serialized operation queries.
- Remote tests cover read-only context/method listing, full-control mutations,
  denial before dispatch for lower permissions, and the dedicated audit target.
- Compatibility tests assert `ListRuntimeOptions` filters both account source
  summaries and account options when the client capability is false.
- Error tests inject secret-shaped diagnostics and assert response, tracing,
  and audit rows contain only safe codes/labels.
- Reconnect tests start an operation, drop the client transport, query it by id,
  then cancel or complete it without duplicate host authentication.
- Run `cargo test -p vibex-core -p vibex-remote -p vibex-remote-client` and
  `pnpm check:mobile-native` after protocol changes.

### 7. Wrong vs Correct

#### Wrong

```text
mobile -> Relay -> read ~/.codex/auth.json
mobile -> call Agent OAuth endpoint directly
Relay -> cache token and model entitlement
```

#### Correct

```text
remote typed request + device proof
  -> authorize on DesktopRuntime
  -> execute/query host AgentAuthContextService
  -> return redacted context/operation/action DTO
  -> audit bounded mutation outcome
  -> keep Relay as ciphertext transport only
```

## Scenario: Full Local-to-Remote Workbench, Governance, Plugin, and Multimodal Parity (Remote v2)

### 1. Scope / Trigger

- Trigger: modifying remote parity RPCs, capability flags, or binary frame
  multiplexing across Workbench, Settings, Connections, Governance, Plugins,
  Embedded Browser, Phone Control, Computer Use, and Bot Live Stage.

### 2. Capability Flags & Wire Surface

All parity capabilities are conservatively negotiated through
`RemoteServerInfoV2.enabled_features` and projected into
`BackendCapabilitySnapshot`:

- **Workbench & Sessions**: `file_write_bytes`, `git_patch_branch`,
  `agent_tools`, `agent_timeline_display_settings`, `agent_composer_draft`,
  `local_history`, `helper_ai`.
- **Connections & Pairing**: `im_channels`, `compute_workers`,
  `device_connectivity` (with headless-safe route merging and live presence via
  `list_devices_with_presence`), `device_pairing`, `device_lan_pairing`,
  `device_zero_config_lan_pairing`.
- **System Governance & Plugins**: `storage`, `network_proxy`, `agent_updates`,
  `plugins` (confined `plugins/dev/<slug>` scaffold, `.vbxpkg` archive upload,
  enabled plugin theme sync, OAuth loopback callback forwarding with host-side
  Keychain token exchange).
- **Multimodal Live Panels & Binary Streams**:
  - `browser` + `browser_frames` → `RemoteWorkbenchRequest::BrowserRpc` +
    `RemoteAttachmentKind::Browser` / `RemoteBinaryFrameKind::BrowserFrame`
    (wire framing: `[4-byte BE header_len][JSON BrowserFrameWireHeader][image bytes]`).
  - `phone_control` + `phone_frames` → `RemoteDeviceRequest::PhoneRpc` +
    `RemoteAttachmentKind::Phone` / `RemoteBinaryFrameKind::PhoneScreenFrame`
    (raw JPEG frames keyed by `device_id`, with remote viewer ref-count drop
    guard stopping the phone stream on disconnect).
  - `computer_use` + `computer_frames` → `RemoteWorkbenchRequest::ComputerRpc` +
    `RemoteAttachmentKind::Computer` / `RemoteBinaryFrameKind::ComputerFrame`
    (wire framing: `[4-byte BE header_len][JSON ComputerFrameWireHeader][image bytes]`,
    preserving emergency-stop, heartbeat/disconnect key-release guard, and
    honest headless degradation).

### 3. Security & Privacy Invariants

- **BREACH compression safety**: Every secret-, token-, code-, proxy-,
  helper-AI-, page-text-, selection-, find-query-, dialog-, or input-bearing RPC
  must return `is_read_only() == false` so neither Direct `frame_deflate_v1` nor
  Relay `plaintext_deflate_v1` ever compresses attacker-influenced or sensitive
  plaintext alongside credentials. All `DeviceManagement` RPCs (including
  `PhoneRpc`) remain uncompressed unconditionally.
- **Redacted Debug & Audit**: Typed wire actions (`RemoteBrowserAction`,
  `RemotePhoneAction`, `RemoteComputerAction`, `RemoteNetworkProxySetRequest`,
  `RemoteHelperAiCompleteRequest`, IM channel secret updates, plugin OAuth
  exchange) implement redacted `Debug` output and emit action-name-only audit
  summaries with zero secrets, typed text, prompt text, or page contents.
- **Explicit Local vs Remote Scope**: Settings renders a tonal scope indicator
  naming the active remote authority with a one-click `Switch to Local` action,
  and device pairing confirms before disabling the remote route currently
  carrying the operator's own connection.
