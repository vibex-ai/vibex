# Remote Protocol v2 and Core Transport Contracts

Vibex remote access lets paired mobile and remote desktop clients control the
authoritative runtime (`DesktopRuntime` or headless `vibex-server`) without
moving trust to a Relay server. The runtime host remains authoritative for local
files, Git, terminal, Agent sessions, Provider profiles, and timeline history.

Related references:

- [Architecture Baseline](../../architecture/baseline.md)
- [Remote Protocol v2 Compatibility and Deployment Guide](../../remote/protocol-v2.md)
- [LAN Pairing and Publication Controller](./remote-pairing.md)
- [Self-Hosted Relay and E2EE Transport](./remote-relay.md)
- [Remote Domain APIs](./remote-domain-apis.md)
- [Native Mobile Transport and Online Notifications](./remote-mobile-transport.md)

Primary source of truth: `crates/core/src/remote.rs`, `crates/core/src/remote_v2.rs`,
`crates/remote`, `crates/relay`, `apps/server/src/main.rs`, and their tests.

## Connection Modes

Support these modes without changing the business protocol:

- `NativeBackend` in-process desktop access (not a network transport).
- LAN direct access to the PC service.
- User-managed private networks such as Tailscale, ZeroTier, or WireGuard.
- Self-hosted Relay where the PC maintains an outbound connection.
- Cloud/headless `vibex-server` deployments over HTTPS/WSS (`Public` deployment mode).

V1 does not provide or depend on an official/public Vibex Relay. Future protocol
extensibility must not be presented as a shipped endpoint.

The same request, response, and event envelopes work across Direct and Relay
transports.

## Pairing and Device Trust

First pairing uses QR code, nearby LAN discovery, or a one-time pairing code.
Pairing exchanges device public keys and creates a named device record.

A client keeps one device identity for its whole lifetime, and the trust store
keys a client on that identity key. A re-pairing presents the same key and
reuses the row the client already has — same device id and creation time,
replaced grant and permission level, cleared revocation, and a bumped
`grant_revision` so cached responses and Relay permission contexts bound to the
old grant cannot be replayed. A client that presents an unknown key, including
a reinstall, still gets its own row. The phone stores that identity per install
and falls back to the key inside its most recently used credential, so a phone
that paired before the identity existed is still recognised on its next pairing.

Device records need:

- Device id and public key.
- Display name.
- Last online time.
- Revocation state.
- Permission level: `read_only`, `approve_only`, or `full_control`.
- Audit log references.

Revoked devices cannot reconnect even if they still know old Relay room data.
Revoking is reversible: a revoked record can be restored, and it returns to
service with the grant it already holds, so a client that kept its credential
reconnects without pairing again. Only a revoked record restores — an active one
is refused rather than silently re-versioned — and the restore moves
`grant_revision` so nothing negotiated before the revocation is reused. Both
directions are audited.

A record can also be deleted, which is not the same as revoking it. Deleting an
active record revokes its grant and disconnects the client first, so a live
grant is never dropped silently; a revoked record is removed as it stands. Both
actions are audited, and the audit `device_id` foreign key clears instead of
cascading, so deleting a record never deletes its history.

Presence is not stored. The device list reads which device ids currently hold a
live connection from the Gateway connection registry, so "online" cannot drift
from the sockets that exist and no write is needed to display it.

## Transport Envelope

Use a single WebSocket connection for JSON-RPC style requests/responses and live
events. Required fields:

- Message id or correlation id for requests and responses.
- Session/workspace context where applicable.
- Event sequence for live events.
- Timestamp.
- Protocol version.
- Capability/version metadata during handshake.

Terminal high-throughput data, browser frames, file chunks, and phone virtual
screen frames use binary frames, scoped to an authenticated session or request.

## Direct WebSocket Attach and Reconnect

Direct LAN/mobile WebSocket mode supports the same attach semantics as the
Agent timeline service:

- The client authenticates during handshake using the current remote auth proof,
  token, or protocol-specific subprotocol.
- The client attaches subscriptions with stable ids and `since_sequence` values.
- The PC service returns replay or snapshot before sending new live events.
- Ping/pong or heartbeat/ack tracks liveness.
- `auth_expired` is a structured protocol condition that asks the client to
  refresh credentials or re-pair; it must not look like an arbitrary socket
  close.
- Reconnect uses exponential backoff and a bounded send queue with idempotency
  keys for user messages, permission resolutions, file/Git mutations, and
  terminal commands.
- Installed mobile registers its Native Shell (`nsh`) host lifecycle callback
  (`onPause`/`onResume` on Android, `UIApplication` lifecycle on iOS). Entering
  the background updates the remote transport owner (`AppBackgrounded` when not
  kept online by Android's foreground service), stops foreground-only
  discovery/polling work, and preserves the credential bundle. Mobile operating
  systems may suspend or close a background WebSocket, so the product must
  preserve pairing and recover the route rather than claim that a socket remains
  permanently runnable in the background.
- Returning to the foreground sends `AppResumed` to that same transport owner.
  After the transport reports `Online`, mobile replaces the domain-event
  consumer, triggers an authoritative session/timeline/workspace refetch, and
  only then treats the background disconnect as recovered. A disconnect event
  observed while the app is hidden must not leave a stale "connection lost"
  notice after this recovery completes.
- A resume the transport never recovers must not keep the workspace it left.
  Mobile polls the transport for a bounded window; a state the runtime has
  already refused (`Revoked`, `Incompatible`) ends that wait at once, and the
  window's expiry ends it otherwise. Either ending drops the dead connection —
  and with it the foreground service and any attempt still in flight — and
  shows the pairing page, where every saved runtime stays listed and its own
  row is what connects again. The same landing replaces the retry page when a
  connect attempt ends in a refused credential: a phone killed in the
  background must come back to a page that can start a connection, never to a
  control that cannot succeed.
- The resume window must cover the transport's own reconnect budget, not just
  look long. Eight attempts with backoff up to fifteen seconds spend ~46s
  sleeping before a single attempt sends a byte, and every attempt may then
  spend its own connect time. A window shorter than that gives up on a
  transport that is still working: it drops a connection that would have come
  back and paints the pairing page while the abandoned socket reconnects behind
  it. Resume polling also stops while the app is backgrounded again, so a wait
  left behind cannot decide for a phone that went back to the pocket.
- A lifecycle signal is delivered synchronously from a host thread, and that
  thread is not a Tokio worker: Android calls `onResume`/`onPause` on the
  main/host thread. Work a signal starts must therefore never call bare
  `tokio::spawn`, which panics with "there is no reactor running"; a panic on
  the Android host thread unwinds into a looper callback that cannot unwind and
  aborts the process, which surfaces as the app flashing closed or repainting
  black the moment a phone returns to a dropped connection. A host with a
  process-lifetime runtime installs it once (`install_background_runtime`), and
  the transport prefers the ambient runtime so work started on its own reactor
  stays there.

Do not let feature hooks own independent reconnect loops. One transport layer
owns reconnect, replay, auth refresh, and queue draining.

## Scenario: Remote Protocol v2 Gateway and Pairing

### 1. Scope / Trigger

- Trigger: changing protocol v2 wire types, the Direct `RemoteGateway`,
  pairing-offer persistence, WS tickets, device identity proof, reverse device
  RPCs, headless pairing codes, `Public` deployment TLS policy, or remote binary
  streams.
- [Remote Protocol v2](../../remote/protocol-v2.md) documents the externally
  consumed compatibility and deployment contract. This scenario owns
  implementation invariants.

### 2. Signatures

```text
RemoteJsonMessageV2 =
  control | rpc_request | rpc_response | event |
  device_rpc_request | device_rpc_response | device_event | unknown
RemoteBinaryFrame = "VBX2" + header_length + RemoteBinaryFrameHeader + raw bytes
RemoteBinaryFrameKind =
  terminal_input | terminal_output | terminal_snapshot |
  browser_frame | browser_input |
  file_upload_chunk | file_download_chunk | file_snapshot |
  phone_screen_frame | computer_frame | unknown
RemoteAttachRequestV2 { attachment_id, kind, resource_id, scope_id,
  generation, after_sequence }
RemoteGateway::{start, stop, restart, status, disconnect_device, call_device_rpc}
RemoteGatewayPairingRoutes { direct_candidates, relay_candidate }
RemoteGatewayDeploymentMode = Loopback | Lan | Public
RemoteGatewayTlsPolicy = LoopbackOnly | TrustedHttpsProxy | ServerCertificate | PinnedCertificate
RemoteTrustService::{create, cancel, claim}_pairing_offer
RemoteTrustService::{create_pairing_code, claim_pairing_code}
RemoteTrustService::{rename_device, rename_runtime, runtime_display_name}
RemoteServerInfoV2 { server_display_name, device_display_name, ... }
GET  /api/v2/info -> serverDisplayName, serverIdentityPublicKey, pairingCodeClaimPath, tlsPolicy
POST /api/v2/pairing/claim
POST /api/v2/pairing/code/claim
POST /api/v2/ws-ticket
GET  /ws/v2
SQLite migration v29 = pairing-offer fields + remote_devices.grant_revision
SQLite migration v56 = runtime_identity(display_name)
SQLite migration v100 = remote_audit_logs.event_count (default 1)
RemoteAuditRecord { ..., event_count }  // wire `eventCount`, omitted when 1
```

### 3. Contracts

- Keep legacy `0.4` envelopes frozen while new clients use version-range-negotiated
  `2.0`; Direct and Relay wrap the same v2 business frames.
- A WS connection must consume a short-lived single-use ticket, send `hello`
  first, prove possession of the paired X25519 device identity, and bind the
  proof to the ticket challenge, hello transcript, desktop identity, and session
  epoch.
- Use X25519 + HKDF-SHA256 + HMAC-SHA256 from reviewed crates; never invent a
  string-concatenated or unhashed proof. Each connection uses a fresh client and
  server ephemeral key and confirms the derived session key.
- Pairing offers live 60-120 seconds. SQLite stores only challenge/grant/claim-nonce
  hashes. Device creation, conditional offer consumption, and audit append share
  one transaction; concurrent claim has one winner.
- Pairing routes are server-owned deployment configuration. A remote
  `create_pairing_offer` request may select permission/TTL, but
  `RemoteGatewayPairingRoutes` replaces any client-supplied Direct/Relay
  candidates before offer creation. `server_info.enabled_features` advertises
  `device_pairing` only when at least one validated Direct/Tailnet or self-hosted
  Relay route exists; `device_management` alone must not enable pairing UI.
- `RemoteGateway` is disabled and loopback by default. `Lan` requires explicit
  opt-in plus `TrustedHttpsProxy` policy. Validate `Host`, exact/same-authority
  `Origin`, CORS/PNA, URL secret keys, and WebSocket subprotocol.
- RPC timeout is request-local and per-connection RPC concurrency is bounded.
  Mutation retries require an idempotency key. Revision/generation/cursor gaps
  surface structured resync contracts.
- RPC slots (`max_in_flight_rpcs_per_connection`, default 32) are owned by the
  connection, Direct socket or Relay session:
  - A slot is taken with `try_acquire` (refusal: `remote_rpc_concurrency_limit`,
    before any handler runs) and released as soon as the response exists. It is
    never held while the response waits for room in the outbound queue, which
    it shares with live events.
  - A second, independent budget bounds what waits for that queue: each
    admitted RPC also holds a pending permit (2 per slot, so 64 by default)
    from admission until its response is queued. When a peer stops reading,
    finished responses use up the budget and new RPCs are refused with
    `remote_rpc_concurrency_limit`, even with execution slots free, so the
    tasks and buffered responses a connection holds stay bounded.
  - One slot in eight (at most four) is reserved for priority RPCs:
    `RemoteRpcRequestV2::is_priority`, meaning `interactive` requests and
    non-mutating catalogue reads (`info`, `health`, `handshake`, `catch_up`,
    `list_sessions`, `list_sessions_since`, `list_runtime_options`,
    `list_workspaces`, `get_sidebar_organization`). A burst of session reads therefore cannot
    lock out the catalogue.
  - The timeout class (10 s interactive, 30 s standard/unknown, 120 s
    long-running, the budgets the client waits) bounds the whole RPC, not only
    the dispatcher call. At the deadline the client gets `remote_rpc_timeout`
    and the slot is freed even if the handler is stuck in synchronous work.
  - RPCs run as tasks the connection owns. When the socket closes, idles out or
    the Relay session is dropped, every in-flight RPC is aborted. A read is
    also cancelled at its next await point on its deadline. Anything else is
    left to finish on its worker, so a mutation is never cut in half and its
    idempotency record can answer a retry. "Read" is decided on the gateway
    from the operation (`rpc_is_cancellable`: the request types'
    `is_read_only`, an exhaustive match), never from whether the client
    attached a mutation contract; a contract only makes a read run to the end
    too, and an undecodable or unknown request is never cancelled.
  - There is no client cancel frame yet. A client that stops waiting only frees
    its own gate slot, and the gateway's slot frees at the deadline. Adding one
    needs a capability both sides advertise, because an older gateway closes
    the socket on an unknown control frame.
- The client keeps one `RemoteRpcGate` per transport (connection), shared by
  every `WebRemoteBackend` built over that transport or its clones. It allows 24
  in flight, below the gateway's 32, so requests the client has abandoned while
  the gateway finishes them do not push the connection over the limit. Four of
  the 24 are for priority RPCs. On `remote_rpc_concurrency_limit` it retries at
  most five times, waiting 250 ms × 2ⁿ (capped at 8 s) ±50 % jitter.
- Catalogue revisions (`catalog_delta_v1`, advertised by the gateway) and
  `sidebar` event payloads (`sidebar_event_payload_v1`, advertised by the
  client in `hello`):
  - The runtime keeps a monotonic catalogue revision per `catalog_epoch` (an id
    of the log's lifetime, not the connection's `session_epoch`) and a ring of
    the last 4096 changes: a session row changed (`SessionUpserted`), a session
    was deleted (`SessionRemoved`), the workspace list changed, the sidebar
    projection changed, or changes were lost (`Reset`, from a lagged session
    broadcast). Every `publish_sidebar_invalidation` records a sidebar change;
    session snapshots and removals record their ids
    (`publish_session_catalog_changes`); workbench workspace mutations record a
    workspace change.
  - `ListSessionsSince { catalog_epoch?, since_revision? }` (agent operation,
    read-only, priority, standard deadline) answers `{ catalog_epoch, revision,
    full, upserted: [AgentSession], removed: [id], sidebar_changed,
    workspaces_changed }`. `full: true` (the whole `ListSessions
    { include_archived: false }` list in its order) when the client sent no
    revision, another epoch, a revision ahead of the log or out of the ring, or
    a span holding a `Reset`. Otherwise `upserted` is the current row of each
    named session still in the root catalogue and `removed` every named id that
    is not (deleted, archived, delegated). The revision is read before the rows,
    so a change racing the read is answered again, never skipped. `upserted`
    keeps the full `AgentSession` row: both clients store and act on whole rows
    (Agent, workspace root, terminal facts), so a lite summary would force a
    second read.
  - A `sidebar` event carries `RemoteSidebarEventPayload { catalog_epoch,
    revision, changed_session_ids[≤32], removed_session_ids[≤32], overflow }`
    only on connections whose hello advertised `sidebar_event_payload_v1`; the
    gateway strips it for every other connection, so an older client receives
    the payload-less invalidation unchanged. The 250 ms leading/trailing
    coalescing is unchanged; the trailing event names everything its window
    recorded (or `overflow`) at the revision current when it leaves.
  - A client sends `ListSessionsSince` only to a runtime advertising
    `catalog_delta_v1` (an older one rejects the unknown variant) and keeps
    `ListSessions` otherwise. The optional `session_summary` push topic is not
    part of this revision.
- Event replay (`event_replay_v1`, advertised by the gateway):
  - A subscription may carry `replay: RemoteReplayCursors { timelines:
    [(session_id, after_sequence)], catalog?: (catalog_epoch, revision) }`, the
    positions the client already holds. A client sends it only to a gateway
    advertising the capability; an older gateway never sees the field
    (`replay` is omitted when absent).
  - The `agent_session` handoff `ResyncRequired` is dropped only when
    `timelines` names at least one session in the subscription's scope. For
    each (at most 16) the gateway reads the stored timeline after the cursor
    and sends the items as ordinary `agent_session` live events, through the
    connection's timeline pump, so they share the live events' sequence. One
    budget covers the whole replay, across sessions: 256 KiB and 128 items,
    half the client's 256-event queue, which the replay fills before the
    client starts draining it. A session is replayed whole or not at all. A
    session the gateway cannot answer (unknown, a cursor past the stored end,
    a backlog over what is left of the budget, or one item larger than it)
    puts one `ResyncRequired { domain: "agent_session", reason:
    "replay_out_of_range" }` in the `Subscribed` answer itself, never as a
    loose control frame. A `replay` without timelines keeps the handoff
    resync.
  - Ordering: the pump holds the named sessions' live events from before the
    subscription takes effect; `Subscribed` is queued on the connection's
    outbound queue (the one the pump writes to; on the Relay, the session's
    outbound queue) and only then is the batch released. The pump sends the
    batch, then the held events: those below the newest replayed row of
    their session are dropped (only a session's newest row changes in place),
    only the last held version of a row is sent, and the newest replayed row
    is sent again only when it changed after the read. A live-queue lag while
    holding sends its `agent_session` resync after the batch, never ahead of
    `Subscribed`. One replay is held at a time: a second replaying
    subscription before the first is released keeps its handoff resync. A
    Relay path without a session outbound queue (the legacy bridge) does not
    replay and keeps the resync.
  - The item cap is `vibex_core::REMOTE_REPLAY_MAX_ITEMS` (128). A desktop
    Relay pacer that collapses a backlog into a resync must collapse only
    above it, so a whole replay never trips the collapse.
  - `sidebar` is not resynced only when the client's catalogue revision is
    the current one. A revision behind it keeps the handoff resync, so a
    client whose route changed under it (Auto) still learns to read
    `ListSessionsSince`; one outside the change log is answered with a
    `sidebar` resync with the out-of-range reason. Every other topic keeps
    its handoff resync; those domains carry no replayable state.
  - The transport fills `replay` on a handshake to a replaying gateway when
    it holds something: the timeline cursors the app set
    (`RemoteTransport::set_replay_timelines`) or the committed catalogue
    position of the connection's `SessionCatalogMirror` (Auto hands its own
    mirror's position to each route). Holding neither, it sends no `replay`.
  - A client queue overflow keeps the queued resync notices (and projection
    invalidations) next to its own overflow marker.
- Wire compression and binary payloads (see `remote-mobile-transport.md` and
  `remote-relay.md`):
  - `frame_deflate_v1` (Direct only, advertised by both sides): JSON frames of
    at least 1 KiB may travel as binary WebSocket frames holding `0x01` plus
    raw deflate, toward a peer that advertised it and only when smaller. The
    gateway deflates events, control answers and answers to read-only RPCs
    outside device management; the client deflates device answers, device
    events, control frames other than the hello, and read-only requests
    outside device management once they leave their proof out
    (`connection_auth_v1`). Text frames stay valid in both directions
    indefinitely. On the Relay the same marks decide what
    `plaintext_deflate_v1` may deflate, so secret-bearing answers are sealed
    uncompressed there too.
  - `relay_binary_v1` (Relay only: the device's Relay hello, the Relay
    `ServerInfo`): binary frames are sealed as raw bytes instead of base64url
    inside the encrypted envelope, toward a peer that advertised it.
  - `connection_auth_v1` (server, both routes): every RPC is authenticated
    from the connection and its `data.auth` filled in from it on arrival, so
    a client may leave the per-request `RemoteAuthProof` out.
  - `event_batch_v1` (client hello, both routes): live events may arrive
    several to an `event_batch` frame, consecutive and in order; the client
    applies them one by one.
  - `chunked_response_v1` (client hello, both routes): an answer whose JSON
    is longer than 512 KiB arrives as ordered `rpc_response_chunk` frames,
    reassembled within fixed limits (64 MiB and 128 chunks per answer,
    128 MiB per connection, 120 s).
- Bounded reads. Every remote read that can grow with the runtime is bounded
  on the server, for every client, without a capability, keeping the "at least
  one item" rule:
  - `FetchTimeline`: each page ≤ 256 KiB (`AgentManager::fetch_timeline_remote`).
  - `CatchUp { cursors, limit, max_bytes? }`: one budget for the whole answer,
    `max_bytes` clamped to 256 KiB; only the answer's first item may exceed
    it. A cursor the budget did not reach comes back unchanged in
    `next_cursors`, and `has_more: Some(true)` says to ask again from there.
    An older runtime omits `has_more`; a reader then continues until a page is
    empty. `WebRemoteBackend::catch_up_timeline` reads at most eight answers
    and otherwise fails with `agent_timeline_catch_up_truncated`, so its
    caller reads a newest window instead.
  - `ListSessions { timeline_limit > 0 }`: the per-session previews share one
    1 MiB budget; a session past it gets the omitted preview `timeline_limit:
    0` asks for. Current clients ask for no previews.
  - `TerminalSnapshot`: the newest 1 MiB of scrollback (the newest chunk
    always); the live stream continues from `next_sequence`.
  - `FileRead`: `max_bytes` clamped to 8 MiB (the desktop editor's limit); the
    response says `truncated` past it, as it does past the 1 MiB default.
  - Already bounded: `GetSessionTree` (40 rows by default, at most 100, with
    `next_cursor`), `FetchTurnIndex` (≤ 1000), `ListArchivedSessions` (≤ 500),
    `GitDiff` / `GitCommitDetail` patches (≤ 512 KiB), `GitHistory` (≤ 100),
    `ReadUiSurfaceHtml` (≤ 256 KiB).
  - Not bounded here, because the response has no field to say it was cut:
    `GitStatus.changes`, `GitBranchList`, `GitCommitDetail.files`, the full
    payload of `FetchTimelineItem`, `ExportSessionCloneBundle`, and the Forge
    PR file list. For a client with `chunked_response_v1` these (and any
    other long answer) travel as chunks of at most 512 KiB, so no single
    frame grows with them; an older client still gets them whole.
- Terminal binary frames carry raw bytes and sequence/generation. File binary
  framing is frozen but upload remains capability-gated until its transactional
  sink is implemented. Live attachments reauthenticate and validate their
  workspace/domain scope before streaming; Terminal input is generation-checked,
  separately authorized, and audited without retaining bytes.
- Revoke signals every active device connection immediately. Stop/restart drains
  listeners and connections and advances `session_epoch`.
- A connection authenticates once. The WS ticket and hello (or the Relay hello)
  prove the device; the connection then holds a `ConnectionAuth` established
  from the trust store, and every RPC, attach, and live frame on it is checked
  against that context instead of authenticating from scratch. The check reads
  the device row (a primary-key lookup, no write) and compares status,
  credential hash, `grant_revision`, permission level, role, and identity key
  with what the connection was established on. Any difference refuses the
  request before it runs, writes a `device_auth_failed` row, and latches the
  context closed; a restore does not revive it. Because the check reads the
  store, a change made by another process on the same database (`vibex-server
  revoke`, a restored backup) is refused on the next request too.
- Every trust-store change that alters what a device may do — revoke, delete,
  restore, rename, and a code or offer claim that replaces a grant — bumps
  that device's in-process epoch after it commits. A Direct socket watches the
  epoch and re-validates at once, so it closes on revocation (`device_revoked`,
  retry `never`) or on a changed grant (`authentication_required`, retry
  `refresh_authentication`) without waiting for a request. An idle socket also
  re-reads its grant at the keepalive cadence, which is how a change from
  another process closes it; a Relay session already re-reads its grant every
  500 ms. A rename keeps the grant and the connection.
- A connection writes its device's `last_seen` at most once per 30 s, and its
  latest activity when it closes.
- The runtime owns the names clients render. Its published name defaults to the
  machine's device name, an operator rename is stored in `runtime_identity` and
  overrides it, and `/api/v2/info`, `server_info`, and a LAN pairing
  advertisement all publish the same resolved name. `server_info` also carries
  the name the runtime holds for the authenticated device. `rename_device` and
  `rename_runtime` require `mutate_device_management`, validate through
  `normalize_remote_display_name`, leave the device grant and its revision
  untouched, are audited, and broadcast a `device` domain event whose payload is
  `RemoteRuntimeRenamed` / `RemoteDeviceRenamed` so connected clients apply the
  name without reconnecting. A device rename event names its target; only that
  device acts on it.

### Reverse Device RPC and Phone Virtual-Screen RPCs

Reverse device RPC runs over the same Direct and Relay v2 transport without
introducing a second connection:

- **Wire types** (`crates/core/src/remote_v2.rs`):
  - `RemoteDeviceRpcRequestV2 { request_id, method, params?, timeout_ms (default 15_000), session_id?, created_at_ms }`
  - `RemoteDeviceRpcResponseV2 { request_id, ok, result?, error?, frame_attached, completed_at_ms }` (failure carries `{ code, message, retryable }` and never a partial result)
  - `RemoteDeviceEventV2 { event_id, kind, payload?, emitted_at_ms }`
  - `RemoteBinaryFrameKind::PhoneScreenFrame` (`phone_screen_frame`)
- **Capability advertisement**: paired Android clients advertise optional
  capabilities in `hello`: `android_vscreen.v1` (core phone virtual-screen RPCs),
  `android_vscreen.stream.v1` (live pushed frames), and `android_vscreen.ocr.v1`
  (optional on-device OCR merging `source: "ocr"` nodes into sparse trees).
  A compute worker (`clientType = compute_worker`) advertises `compute_exec.v1`.
  The gateway honours `compute_exec.*` capabilities only from a device whose
  stored role is `compute_worker`, and drops them from any other hello; a
  worker's hello keeps nothing else, and its device events and phone screen
  frames are refused. See
  [Workspace Snapshot, Compute Worker, and Project Port](./workspace-snapshot-compute-port.md)
  §B.8.
- **Routing and liveness** (`crates/remote/src/gateway.rs`):
  - `RemoteGateway::call_device_rpc` dispatches only to connections of the role
    the method's namespace names (`device.exec.*` to compute workers, everything
    else to clients), then to the authenticated device
    connection that carries the capability the method's namespace needs. For
    `device.exec.*` that is `compute_exec.v1`, and a call fails with
    `remote_device_capability_unavailable` when no connection carries it. For
    `device.phone.*` that is `android_vscreen.v1`, which is preferred but not
    required. Among equal candidates the gateway picks Direct over Relay. It tracks the
    in-flight call in `pending_device_rpcs` with a bounded timeout, and surfaces
    `remote_device_rpc_timeout` / `remote_device_rpc_aborted` /
    `remote_device_rpc_encode_failed` on failure.
  - Relay RPC execution runs asynchronously so inbound client RPCs do not block
    server-initiated reverse device RPCs while enforcing bounded concurrency slots.
  - If the device drops its last active socket, all pending reverse device RPCs
    fail immediately and the runtime emits `phone.device_disconnected`.
- **Binary frame binding**:
  - A still `phone_screen_frame` (e.g. from `device.phone.observe`) is bound to
    the authenticated `device_id` and `request_id` on the gateway, preventing
    cross-device spoofing.
  - A live stream `phone_screen_frame` carries `stream_id` prefixed
    `phone-stream-` and **no** `request_id`. Frames with neither binding are
    rejected. Live stream frames use latest-value drop semantics, tolerate
    sequence gaps, and reject replays.
- **Phone RPC methods (`device.phone.*`)**:
  - `device.phone.status` — readiness, privilege mode, control state, epoch.
  - `device.phone.list_apps` — launcher plus work-profile/clone apps with
    `user_id`, `profile_label`, and `access_mode` (`allowed` / `read_only` / `blocked`).
  - `device.phone.launch_app` — `package_name`, `user_id`, `mute_audio`; refuses
    `APP_IN_USE_ON_MAIN` and `APP_BLOCKED`.
  - `device.phone.observe` — upright JPEG as a request-bound `phone_screen_frame`
    plus numbered accessibility tree.
  - `device.phone.act` — action + params; `require_strong_confirm: true` requires
    on-device biometric confirmation (`STRONG_CONFIRM_DENIED` on refusal);
    main-display launches report `opened_elsewhere: true`.
  - `device.phone.handoff` — `direction` (`to_user` / `from_user`), `reason`,
    `move_to_main`.
  - `device.phone.app_policy_list` / `app_policy_set` / `app_policy_reset` —
    mirror/manage per-app phone access policy.
  - `device.phone.session_end` — park/close virtual display and restore muted
    packages.
  - `device.phone.ocr_status` — `engine_linked`, `model_downloaded`, sparse-tree
    threshold (absence is a normal answer, not an error).
  - `device.phone.stream_start` / `device.phone.stream_stop` — live push stream
    (modest defaults: 5 fps, 480 px, quality 55, `skip_unchanged`; opened only
    while preview is visible).
- **Client events (`device_event`)**: `phone.handoff`,
  `phone.control_state_changed`, and `phone.readiness_changed` keep desktop and
  phone converged without polling.

### Headless Pairing Codes and `Public` Deployment Mode

Headless `vibex-server` deployments (`apps/server/src/main.rs`, `deploy/server/`)
have no desktop UI to approve SAS pairing, so they use one-time numeric pairing
codes and `Public` deployment mode:

- **Pairing code creation**: `RemoteTrustService::create_pairing_code` derives a
  nine-digit code (`NNN-NNN-NNN`) from a UUIDv4 and persists only its SHA-256
  hash with a bounded TTL (`RemoteTrustService::DEFAULT_PAIRING_TTL_MS`).
  Plaintext codes are never stored or printed in logs or `Debug` output
  (`PairingJson` redacts `pairing_code`, `pairing_link`, and
  `tls_certificate_der`). `vibex-server` prints a startup code unless
  `--no-pairing` is passed and mints new codes via
  `vibex-server pairing-code [--json]`.
- **Code claim endpoint**: `POST /api/v2/pairing/code/claim` (advertised as
  `pairingCodeClaimPath` in `/api/v2/info`) carries the code only in the bounded
  JSON body — never in a URL — behind the same per-peer unauthenticated rate
  limits and auth-failure budget as `/api/v2/pairing/claim`.
- **Single-shot binding**: consumption is atomic in SQLite. Reuse, malformed, or
  expired codes return `remote_pairing_code_invalid` /
  `remote_pairing_code_expired` and write a `pairing_code_rejected` audit row. A
  valid claim binds the client's X25519 `deviceIdentityPublicKey` (re-pairing
  with the same key reuses the existing device record and bumps `grantRevision`)
  and returns one active device grant at the code's permission level. Clients pin
  `serverIdentityPublicKey` probed from `/api/v2/info` before saving credentials.
- **`Public` deployment mode**: `RemoteGatewayDeploymentMode::Public` (`"public"`)
  refuses to bind unless:
  1. TLS is explicitly trusted via `TrustedHttpsProxy` (`trusted_https_proxy`)
     behind an operator reverse proxy or `ServerCertificate`
     (`server_certificate`) backed by operator PEM certificate/key files;
  2. An explicit non-loopback `Host` allowlist is configured; and
  3. Forwarded headers are never trusted outside a proxy policy.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Protocol ranges do not overlap | Close with `unsupported_version`; do not enter active state. |
| WS ticket is missing, expired, or reused | Reject upgrade with `remote_ws_ticket_*`; a consumed ticket never returns to the map. |
| Device key is malformed/non-contributory, proof is invalid, or device is revoked | Reject hello with the matching `remote_device_*` / `remote_client_ephemeral_key_invalid` error. |
| `Lan` mode lacks trusted HTTPS proxy policy or uses a loopback/default Host allowlist | Configuration fails before binding. |
| `Public` mode lacks `trusted_https_proxy` / `server_certificate` PEM TLS, lacks a non-loopback Host allowlist, or trusts forwarded headers without a proxy | Configuration fails before binding. |
| Host/Origin is rejected or a secret-like query key is present | Reject before routing; never echo the URL value. |
| Pairing offer is expired, canceled, tampered, replayed, or loses a concurrent claim | Return the stable `remote_pairing_offer_*` error and create no orphan device. |
| Headless pairing code is malformed, expired, or already consumed | Return `remote_pairing_code_invalid` / `remote_pairing_code_expired` and record `pairing_code_rejected`. |
| Pairing routes are empty, use the wrong transport kind, exceed eight Direct candidates, or advertise Direct while the listener is disabled | Reject with `remote_pairing_routes_unavailable`, `remote_pairing_*_candidate_invalid`, `remote_pairing_candidates_too_many`, or `remote_pairing_direct_gateway_disabled`; create no offer. |
| Mutation omits a required idempotency key or exceeds the per-connection RPC limit | Return `remote_idempotency_key_required` or `remote_rpc_concurrency_limit`; keep the socket alive. |
| A rename is empty, over `REMOTE_DISPLAY_NAME_MAX_CHARS`, or contains control characters | Return `remote_display_name_invalid` and store nothing. |
| A rename arrives from a read-only or approve-only grant | Return `remote_permission_denied`; the stored name is unchanged. |
| Live Terminal scope differs from its workspace or binary generation is stale | Return `remote_terminal_scope_mismatch` or `remote_binary_generation_stale`; write zero bytes. |
| Reverse device RPC times out or device drops its last socket | Return `remote_device_rpc_timeout` / `remote_device_rpc_aborted` and emit `phone.device_disconnected`. |
| `phone_screen_frame` lacks both request binding and `phone-stream-` prefix, or replays a stream sequence | Reject frame; never associate a frame across different `device_id`s. |

### 5. Good / Base / Bad Cases

- Good: a paired device exchanges its grant for one WS ticket, proves its static
  identity, confirms an ephemeral session key, attaches to a workspace-scoped
  Terminal, and every input write is authorized and audited without bytes.
- Good: a full-control device requests a new pairing offer while the Gateway
  injects its validated LAN/Tailnet/self-hosted Relay routes; client-supplied
  routes never enter the launch fragment.
- Good: a cloud `vibex-server` runs in `Public` mode with `server_certificate`
  PEM TLS and an explicit host allowlist, mints a one-time `NNN-NNN-NNN` code,
  and binds the mobile client's X25519 key via `POST /api/v2/pairing/code/claim`.
- Base: `RemoteGateway` remains disabled on loopback; legacy `0.4` routes still
  serve migration clients while v2 contracts remain authoritative.
- Bad: put a long-lived grant or pairing code in a query string, accept default
  loopback hosts in `Lan`/`Public` mode, stream a Terminal by id without
  workspace scope, accept an unbound `phone_screen_frame`, compare HMAC with
  ordinary equality, or permit unlimited spawned RPC tasks.

### 6. Tests Required

- Core golden JSON and binary round-trip, including unknown enum/message safety
  and `device_rpc_and_phone_screen_frame_round_trip`.
- Offer success, cancel, expiry, wrong desktop identity, challenge tamper, replay,
  and concurrent claim; plaintext secrets must be absent from SQLite/debug/audit.
- Headless pairing code creation, single-shot claim via
  `POST /api/v2/pairing/code/claim`, reuse/expiry rejection, `Public` mode +
  `server_certificate` validation, and `PairingJson` `Debug` redaction.
- Host/Origin/PNA/secret-query negative tests.
- Real WebSocket single-use ticket, hello identity proof, `server_info`, RPC
  error, revoke close, and listener start/stop/restart tests.
- Reverse device RPC tests:
  `connection_registry_routes_reverse_device_rpc_with_frame_and_events`,
  `live_phone_screen_frame_tolerates_sequence_gaps_and_rejects_replays`, and
  `relay_rpc_executes_asynchronously_without_blocking_device_rpc_and_enforces_slots`.
- RPC slot tests: `rpc_timeout_answers_cancels_the_read_and_frees_its_slot`,
  `closing_a_direct_socket_aborts_its_in_flight_rpcs`,
  `ending_a_relay_session_aborts_its_in_flight_rpcs`,
  `finished_rpc_frees_its_slot_while_the_outbound_queue_is_full`,
  `stalled_reader_bounds_pending_responses_and_refuses_new_rpcs`,
  `rpc_cancellability_comes_from_the_operation_not_the_mutation_contract`,
  `priority_rpcs_keep_reserved_slots_when_ordinary_reads_fill_the_rest`; client:
  `rpc_burst_from_backends_sharing_a_transport_stays_below_gateway_limit`,
  `transport_clones_share_one_rpc_gate`,
  `rpc_gate_keeps_reserved_slots_for_critical_rpcs`.
- Device-management tests must prove that route-less servers omit
  `device_pairing`, read-only devices cannot create/cancel offers, and a malicious
  client route is replaced by server configuration without appearing in Debug or
  the resulting offer.
- Re-pairing with the identity a client already presented keeps exactly one
  device row and invalidates the superseded grant, while an unknown identity
  creates its own row. Deleting a device revokes an active grant before the row
  goes away and leaves the audit history readable.
- Restoring a revoked device reinstates the grant it already holds and refuses
  an active one; the connection registry reports each connected device once,
  even when it holds several sockets.
- Renaming a device keeps its grant, revision, and status and is audited;
  renaming the runtime stores one replaceable row; both reject invalid names and
  broadcast the new name in the `device` event payload; `/api/v2/info` reports
  the renamed runtime name; a read-only grant is refused.
- Catalogue revision tests: `catalog::tests` (no revision / other epoch / ahead
  -> full, ring overflow -> full, `Reset` -> full, delta names each id once,
  event payload caps at 32 ids), gateway
  `sidebar_events_carry_the_catalogue_change_behind_them`,
  `sidebar_payloads_go_only_to_clients_that_advertise_them` (real sockets, old
  and new hello), `list_sessions_since_answers_a_delta_or_the_whole_catalogue`;
  client `an_older_runtime_is_never_sent_a_catalogue_delta_read`,
  `a_sidebar_event_at_a_held_revision_is_not_passed_on`, and the
  `catalog_delta_smoke` integration test (one event + one small delta read per
  session update).
- Run `cargo test -p vibex-core remote`, `cargo test -p vibex-db remote`,
  `cargo test -p vibex-remote`, and `cargo test -p vibex-desktop-runtime remote`.

### 7. Wrong vs Correct

#### Wrong

```text
wss://desktop/ws/v2?grant=<long-lived-secret>
POST /api/v2/pairing/code/claim?code=123-456-789
attach { kind: terminal, resourceId: terminal_id }
spawn one unbounded task per inbound RPC
create_pairing_offer { directCandidates: [client_controlled_url] }
```

#### Correct

```text
POST /api/v2/ws-ticket with authenticated body -> one-use subprotocol ticket
POST /api/v2/pairing/code/claim with JSON body -> single-shot hash check -> device grant
hello -> constant-time identity proof -> server_info key confirmation
attach { kind: terminal, resourceId: terminal_id, scopeId: workspace_id }
bounded per-connection RPC semaphore + bounded outbound queue
create_pairing_offer request -> Gateway injects RemoteGatewayPairingRoutes
```

## Reconnect Semantics

Clients must not rely on live event delivery for correctness. After reconnect:

1. Client authenticates and presents last known sequence per session/channel.
2. Server returns authoritative missed events or a compacted timeline slice.
3. Client subscribes to live events only after catch-up completes.

This applies to Agent timelines, terminal summaries, Git changes, and permission
state.

### Relay Session Replacement and Terminal States

- The PC Relay runtime keeps one active `RelaySession` per device peer. When a
  new `RelayHandshakeHello` arrives for a peer that already has a session, the
  old session and its outbound forwarder are dropped before the new session is
  installed. A stale forwarder must not seal a notification or binary frame
  with an old session id, room route, counter, or permission context.
- `AutoRemoteTransport` may reselect Direct or Relay after an ordinary socket
  loss, timeout, or recoverable close. `DeviceRevoked`, `AuthenticationRequired`,
  and `UnsupportedVersion` are terminal outcomes: publish the control/close
  event, expose `Revoked` or `Incompatible`, and do not start Direct-to-Relay
  fallback or reconnect attempts.
- A terminal close must not be hidden behind queued `ResyncRequired` or other
  stale domain controls. The bounded domain queue is cleared before the
  terminal event is delivered, and subsequent operations fail with the stable
  terminal error code.

#### Validation Matrix

| Condition | Required result |
| --- | --- |
| Same device peer sends a new Relay hello | Retire the previous session/forwarder before installing the new one. |
| Old session emits an asynchronous outbound frame after replacement | Drop it; do not route or encrypt it for the new peer session. |
| Relay/Remote close is `device_revoked` or `authentication_required` | State becomes `Revoked`; no automatic route reselection. |
| Relay/Remote close is `unsupported_version` | State becomes `Incompatible`; no automatic route reselection. |
| Terminal close arrives while resync controls are queued | Clear stale domain controls and deliver the terminal close first. |

#### Tests Required

- Relay v2 smoke must cover Direct -> Relay handoff, device revoke, and a
  reconnect attempt while an older session's outbound task is still draining.
- Assert that revoke remains `Revoked` across repeated `next_event()` calls and
  that no new route is selected after the terminal close.
- Assert that a same-peer replacement cannot deliver a frame from the retired
  session and that the serialized frame retains only the current route/session
  metadata.

## Large Payloads

Large files, screenshots, and logs should use chunked transfer. Chunks must be
authenticated, ordered, resumable where practical, and scoped to an authorized
request id.

Project Port (`project_port.v1`, advertised by the gateway) is the reference
chunked transfer: `project_port_export_start` / `project_port_release` are
mutations (idempotency key, per-call audit, `FullControl`), while
`project_port_export_status` / `project_port_download_chunk` are read-only
RPCs whose transfer is bound to the device and grant revision that started it.
Chunks are 512 KiB raw with a per-chunk SHA-256 (under 1 MiB per response) and
a receiver keeps at most three in flight. See
[Workspace Snapshot §11](./workspace-snapshot-compute-port.md).

## Audit Logs

Audit remote actions that can affect local state:

- Pairing, pairing-code rejections, and device revocation/restoration/deletion/renames.
- Permission approvals and denials.
- Agent message sends and interrupts.
- File writes/deletes/moves.
- Git operations.
- Terminal input and process kill operations.
- Provider config export or dynamic switch.

Audit logs must avoid storing secrets and should reference timeline or command
ids instead of duplicating sensitive payloads.

Every row above is written per call: each state-mutating request (messages,
approvals, file/Git/Terminal actions, pairing and device management, provider
mutations, and anything else not provably read-only) writes its
`permission_allowed`/`permission_denied` decision and its own
`mutation_allowed`/`mutation_denied` row; every permission denial, every
authentication failure (`device_auth_failed`), and every pairing event is its
own row. A connection's authentication is audited when it is established (the
ticket and the hello write `device_authenticated`), not on each request.

Reads are audited in aggregate. On a Remote v2 connection, an allowed request
for a read action class (`read_project`, `read_agent_session`,
`read_provider_settings`, `read_device_management`) inside an RPC the gateway
classified as read-only — `rpc_is_cancellable`, the request types' exhaustive
`is_read_only`, with no mutation contract — is counted in memory, not written.
The counts are written as one `permission_allowed` row per (device, action
class, minute) when the minute ends, when the connection closes, and on
shutdown. The row has no request id, its `event_count` holds the number of
reads, its `created_at_ms` is the latest of them, and its summary states the
total (`Device 'X' requested ReadAgentSession: allowed (37 reads in this
minute, aggregated)`). Its audit id is derived from the device, action class
and minute, so every flush for that minute — from any connection of the
device — adds to the same row. Requests that do not arrive on a Remote v2
connection (the legacy HTTP envelopes) are still audited per call. Rows
written before the count existed read as one event.

## Optional Chat and IM Channels

Chat/IM integrations such as Telegram, Lark/Feishu, Weixin/WeCom, or DingTalk
are weaker-trust control surfaces than paired installed mobile clients. They belong
behind a channel plugin/gateway boundary and must dispatch into the same
`RemoteRequestEnvelope`/timeline/permission path as direct remote clients.

Channel integrations require local approval, pairing code or equivalent proof,
whitelist controls, per-channel permissions, rate limits, encrypted secret
storage, audit logs, and platform-specific card/button mapping. Channel button
presses may resolve permission requests only through the normal permission
service, and duplicate notifications across channels/devices must not create
duplicate resolutions.

## Anti-Patterns

- Do not implement a separate mobile-only API shape.
- Do not let Relay room ids act as authorization secrets by themselves.
- Do not send plaintext business payloads through Relay.
- Do not restore Relay/Desktop static hosting for the mobile runtime.
- Do not skip timeline catch-up after reconnect.
