# Native Mobile Transport and Online Notifications

This specification covers the `crates/vibex-remote-client` Rust transport
boundary (entry-bound pairing claim, Direct-first `AutoRemoteTransport`,
`WebRemoteBackend`, `DomainSyncEngine`, and bounded Terminal/File streams) and
online mobile Agent notifications hosted on Native Shell (`nsh`).

Related references:

- [Remote Protocol v2 and Core Transport](./remote-protocol.md)
- [LAN Pairing and Publication Controller](./remote-pairing.md)
- [Self-Hosted Relay and E2EE Transport](./remote-relay.md)
- [Remote Domain APIs](./remote-domain-apis.md)

## Scenario: Native Mobile Pairing, Auto Transport, and Bounded Streams

### 1. Scope / Trigger

- Trigger: `crates/vibex-remote-client` pairing/transport code is changed, or
  the native mobile client wires the shared `vibex-backend` facade to v2
  Direct/Relay routes.
- This scenario covers the Rust client boundary: entry-bound one-time pairing,
  Direct-first Auto transport, typed `WebRemoteBackend` mapping, authoritative
  cursor recovery, and Terminal/File binary flow. Product Views remain outside
  the transport adapter.

### 2. Signatures

```text
PairingEntryHint { schema_version, kind, origin?, transport? }
PairingEntryHintKind = mobile_app | origin | untrusted_custom_scheme
select_pairing_claim_route(RemotePairingOffer, PairingEntryHint)
  -> PairingClaimRoute::Direct { claim_base_url, transport }
   | PairingClaimRoute::Relay(RemotePairingCandidate)
claim_pairing_offer(...) / claim_pairing_offer_via_relay(...)
remote_http_client() -> BackendResult<reqwest::Client>
remote_http_client_for_config(RemoteClientConfig {
  base_url, pinned_tls_certificate_der?, ...
}) -> BackendResult<reqwest::Client>
android_websocket_connector() -> BackendResult<tokio_tungstenite::Connector>

DirectWebSocketTransport::probe() -> RemoteGatewayInfo
DirectWebSocketTransport::probe_direct_candidates(Vec<DirectCandidate>)
  -> Vec<CandidateProbeResult>
DirectWebSocketTransport::{connect, reconnect, request, subscribe, attach}
DirectWebSocketTransport::next_domain_event()
DirectWebSocketTransport::next_binary_event_for(stream_id?)
AutoRemoteTransport::{connect,reconnect,request,subscribe,attach,active_route}
DirectCandidate { url, label, priority, tls_certificate_der? }
MobileRemoteRouteBundle {
  local_network?: { url, tls_certificate_der }, direct_candidates, relay
}

WebRemoteBackend::facade() -> BackendFacade
WebRemoteBackend::resolve_unknown_mutation(RequestId) -> MessageSubmissionState
BackendFacade::{capabilities, replace_capabilities}

DomainSyncEngine::{observe, observe_invalidation, apply_replay_page, apply_snapshot,
  reset_for_reconnect, reset_for_session_epoch, rewind_connection_channel}
RemoteEventV2.sequence = connection-scoped channel/domain sequence
TimelineLiveEvent.sequence = authoritative per-session timeline sequence in payload
timeline_domain_event(RemoteLiveEventEnvelope, generation, &mut domain_sequence)
  -> RemoteEventV2
ChunkedFileReceiver::push(FileChunkDescriptor, &[u8])
TerminalBinaryBuffer::{push_frame, take_batch, require_reset}
CredentialStore / ClientIdentityStore
```

### 3. Contracts

- Parse and validate the full server-issued offer before using its candidates.
  A `mobile_app` hint carries exactly one eligible transport and no origin; an
  `origin` hint carries exactly one normalized development-host origin and no
  transport. Either form may select only a Direct, Tailnet, or self-hosted Relay
  route already in the offer. Untrusted schemes, unmatched routes, and ambiguous
  origins fail closed. When several server-owned candidates share the mobile
  hint's transport, claim through the first valid candidate in offer order, then
  retain every validated candidate in the committed Auto route bundle. Never use
  hint data itself as a request URL.
- One confirmation chooses and invokes exactly one claim route. Do not fall back
  to another route after a timeout, write error, malformed response, or other
  failure that could occur after dispatch because the one-time offer may already
  be consumed. A deliberate retry starts from a new offer.
- Validate an active returned device, the provisional public identity, non-empty
  grant, server id/pin, and the complete route bundle before exporting the
  credential to the host. The returned projection contains no challenge or claim
  nonce. Long-lived private/grant material must stay out of `Debug` and public
  runtime snapshots.
- Direct candidate probing performs only bounded `GET /api/v2/info`; it does
  not claim a pairing offer, issue a ticket, or rotate a device grant. Candidate
  count, probe response bytes, and probe time are bounded. Selection is
  deterministic by measured latency then candidate priority.
- Product mobile connections require HTTPS/WSS and reject URL credentials,
  query strings, and fragments. HTTP/WS is accepted only for an explicit
  loopback development exception. The client checks the paired server id and
  static identity key before ticket/WS use.
- Zero-config pairing stores its resolved loopback/private/link-local numeric
  HTTPS origin separately as `localNetwork`, together with the full encrypted-
  transcript-bound certificate DER. It never stores or resolves the offer's
  `vibex-lan.local` placeholder. Credentials written before this field existed
  deserialize with `localNetwork = None` and retain their previous routes.
- A local-network candidate is priority zero and carries its certificate pin
  into every `/api/v2/info`, ticket, and WebSocket connection config. Pinned
  HTTP uses a no-proxy/no-redirect client with only the stored certificate as a
  root and a hostname exception scoped to that store. Pinned WSS requires the
  exact leaf, no intermediates, a valid signature/time chain to that single root,
  and normal TLS handshake signatures. The pin never applies to other Direct or
  Tailnet candidates, which retain their normal WebPKI policy.
- HTTP requests to `localhost` or loopback/private/link-local numeric Direct and
  Relay URLs bypass environment/system proxies and disable redirects; public
  URLs retain the platform proxy policy. URL classification happens before
  building the client and never mutates process proxy variables. Local smoke
  health probes use the same explicit no-proxy boundary.
- Android product HTTP and WebSocket routes use the same bundled Mozilla
  WebPKI roots. The HTTP client installs them with `tls_certs_only`; the WSS
  client supplies an explicit rustls connector backed by the same root set.
  This avoids an Android platform-verifier failure that can map a valid public
  chain with CRL metadata but no OCSP responder to `Revoked`. Hostname, chain,
  signature, validity-window, and trusted-root checks remain mandatory;
  accepting invalid certificates is forbidden. Non-Android clients retain
  their existing platform-root behavior.
- A connection obtains a single-use WS ticket, sends v2 hello first, proves
  the paired X25519 device identity over the ticket challenge and hello
  transcript, and verifies the ephemeral X25519/HKDF/HMAC session confirmation.
  Session keys and ephemeral keys stay in memory.
- `AutoRemoteTransport` receives every validated Direct/Tailnet candidate and the
  optional self-hosted Relay candidate from the committed credential. It prefers
  healthy Direct routes, can fall back to Relay for ordinary transport failure,
  preserves authoritative cursors across handoff, and exposes only the typed
  `ActiveRemoteRoute`. Revoked, authentication-required, incompatible, and
  identity-mismatch outcomes are terminal and must not trigger route reselection.
- `WebRemoteBackend` is the only adapter visible to shared Controllers. It
  delegates all seven Backend domains to typed v2 DTOs, passes idempotency and
  revision/CAS metadata, filters capabilities by server features and device
  permissions, and never exposes wire envelopes to Views.
- `BackendFacade` clones share one synchronized capability snapshot. Every
  successful handshake/reconnect replaces that snapshot from the latest
  `RemoteServerInfoV2`; it must not union with the previous snapshot. Feature or
  permission removals therefore disappear from already-cloned facades before
  controllers refresh their capability-gated actions.
- RPC timeout is request-local. A timeout, write failure, or socket loss marks a
  mutation as unknown and registers an operation-specific result query; the
  client never retries a prompt or other mutation automatically. A caller must
  query the authoritative result before any deliberate retry.
- Domain cursors advance only through contiguous generation/sequence events.
  Gaps, retention misses, queue overflow, reconnect, or session-epoch changes
  emit `Lagged`/`Resync`, rewind local cursors where necessary, and require an
  authoritative snapshot/catch-up before live application resumes. Replay pages
  update authority but are not re-injected into the wire event queue.
- The Agent timeline stream is renumbered per connection: both Gateway pumps
  start their outer counter at 1 on every socket, while the client keeps the
  cursor it last applied for the handshake. A transport must therefore capture
  its cursors for the handshake and then rewind the `agent_session` domain
  (`DomainSyncEngine::rewind_connection_channel`) immediately before
  subscribing on a new connection — Direct and Relay alike. Without the rewind
  the stale cursor outranks the new stream, every live event is dropped as a
  duplicate replay, and the transcript only moves when something else reloads
  it. Only the timeline is rewound: its live events carry authoritative
  payloads, and the resync the handshake earns is answered by a reload. The
  projection domains keep their cursors, which is what the handshake and the
  client-side catch-up read use to notice what a reconnect missed.
- Agent live events have two independent sequence spaces. The outer
  `RemoteEventV2.sequence` is contiguous across every `agent_session` event sent
  on one connection, including events from different sessions. The serialized
  `TimelineLiveEvent.sequence` inside `payload` remains the authoritative
  per-session timeline cursor. Gateway fanout must assign the outer domain
  sequence separately and must never copy a session timeline sequence into it;
  otherwise an established session whose next item is greater than one, or two
  interleaved sessions, creates a false domain gap and repeated mobile refetches.
- Relay flow acknowledgements (`flow_ack_v1`, the connection-wide
  generalisation of `phone_frame_ack.v1`). `RelayE2eeTransport` advertises
  `flow_ack_v1` in its Relay hello, so the desktop windows what it sends this
  device (see `remote-relay.md`, "Relay writer pacing"). The transport's Relay
  reader counts every frame it opens (`RemoteFlowAckTracker`) and, only after
  the desktop's `ServerInfo` advertised `flow_ack_v1`, sends
  `RemoteControlMessageV2::FlowAck { receivedCounter, receivedFrames,
  receivedBytes }` once 256 KiB or 16 frames are unacknowledged, or 250 ms
  after the oldest unacknowledged frame arrived (a timer on a monotonic
  clock, so the last few frames before a pause are acknowledged too, and a
  wall clock stepped backwards cannot hold them). A frame at or below the
  counter already acknowledged owes nothing. The first acknowledgement after
  `ServerInfo` covers the handshake. An acknowledgement goes out only on the
  writer that shares the reader's Relay session; a reconnect starts a new
  counter space. A desktop that did not advertise `flow_ack_v1` never
  receives one (it would reject the unknown control frame and end the
  session), and a Direct connection never sends one. Because every Relay
  client in this repo (phone, desktop-as-client, TUI) uses this transport,
  each of them acknowledges.
- Direct frame compression (`frame_deflate_v1`). The client advertises it
  in its Direct hello only (never in a Relay hello: the Relay compresses
  inside its encryption, `plaintext_deflate_v1`), and the gateway in its
  Direct `ServerInfo` only. A frame is then a binary WebSocket frame whose
  first byte is `0x01` followed by raw deflate of one JSON frame, the codec
  of `plaintext_deflate_v1` (`vibex_relay::deflate_frame`); a Remote v2
  binary frame starts with `VBX2`, so the two never collide. A side
  compresses only toward a peer that advertised it, only frames of at least
  `REMOTE_FRAME_DEFLATE_MIN_BYTES` (1 KiB), each frame on its own, and only
  when that makes it smaller; uncompressed text frames stay valid both ways
  and are what every older peer gets. A receiver inflates at most
  `REMOTE_FRAME_DEFLATE_MAX_INFLATED_BYTES` (64 MiB, the WebSocket message
  limit both ends already apply); a frame that is corrupt or inflates past it
  closes the connection (`ProtocolError` from the gateway,
  `remote_frame_invalid` on the client).
  - A frame must never deflate a credential together with text an attacker
    can influence, because its size would leak the credential. The gateway
    compresses events and control answers (never `ServerInfo`, which
    precedes negotiation) and answers to read-only RPCs
    (`rpc_is_cancellable`, an exhaustive classification) outside device
    management. Every answer that carries a secret is excluded that way:
    provider credential and profile secret reads, operator token issue,
    rotate and reveal, pairing offers and claims, LAN pairing status and
    codes. Device RPC requests are not compressed.
  - The client compresses device answers and device events (a phone's
    screen tree, a worker's command output) and control frames other than
    the hello (which carries the Relay grant and precedes negotiation). An
    RPC request is compressed only when it no longer carries the device's
    `RemoteAuthProof` (`connection_auth_v1`, below) and nothing else secret:
    a read-only request (`RemoteRpcRequestV2::compressible_without_auth`,
    the exhaustive classification the gateway uses) outside device
    management. Every other request goes as text. The same rule decides what
    the client lets `plaintext_deflate_v1` deflate on a Relay session
    (`RelaySession::seal_json_with`).
- Connection authentication for requests (`connection_auth_v1`). The gateway
  authenticates every RPC from the connection (the WS ticket and hello, or
  the Relay hello; see `remote-protocol.md`) and always replaced the
  payload's `data.auth` with the connection's proof before dispatch. It
  advertises `connection_auth_v1` on both routes and now fills that proof in
  as soon as a request arrives, before it classifies or audits it, so a
  request without one is read exactly as one that carried it. Toward a
  server that advertises it, the client leaves `data.auth` out of every RPC
  request (`RemoteRpcRequestV2::strip_auth`): requests carry no bearer token
  (about 120 bytes less each), and the read-only ones may then be
  compressed. Toward an older server the proof stays, and nothing carrying
  it is compressed.
- Live event batching (`event_batch_v1`). A client that advertises it in its
  hello (Direct and Relay) reads `event_batch` frames
  (`RemoteJsonMessageV2::EventBatch { events }`) and applies the events in
  order, each exactly as if it had arrived alone (cursor, gap and resync
  handling included). A frame of another kind never sits inside a batch: a
  batch is only ever consecutive events of the connection's outbound queue,
  so nothing is reordered.
  - Direct: the gateway's writer, on taking an event from the outbound queue,
    keeps reading for at most `REMOTE_EVENT_BATCH_WINDOW_MS` (25 ms) while
    only events arrive, up to `REMOTE_EVENT_BATCH_MAX_EVENTS` (64) events or
    `REMOTE_EVENT_BATCH_MAX_BYTES` (256 KiB) of event JSON; the first frame
    of any other kind (a control answer, an RPC answer, a binary frame) ends
    the wait at once and goes right after the batch. A single event goes as a
    plain `event` frame. Events carry no credential, so a batch is
    compressible (`frame_deflate_v1`), and deflating several deltas together
    is what makes small events compress at all.
  - Relay: the desktop's paced writer batches instead (see `remote-relay.md`,
    "Live event batching"), so the pacer's lanes and collapsing see single
    events.
  - Old clients never advertise it and get one frame per event.
- Chunked RPC answers (`chunked_response_v1`). A client that advertises it in
  its hello reassembles `rpc_response_chunk` frames
  (`RemoteRpcResponseChunkV2 { requestId, index, count, totalBytes, data }`).
  The gateway serializes each answer it sends such a client; one longer than
  `REMOTE_CHUNKED_RESPONSE_CHUNK_BYTES` (512 KiB) goes as consecutive chunks
  of at most that many bytes of its JSON text, cut on character boundaries,
  each carrying the answer's compressibility. An answer longer than
  `REMOTE_CHUNKED_RESPONSE_MAX_BYTES` (64 MiB, the message limit an unchunked
  answer has on Direct) is replaced by a `remote_response_too_large` error.
  Every other client gets every answer whole, as before.
  - This bounds every frame without a per-read field, so it covers the reads
    the server cannot cut (`GitStatus.changes`, `GitBranchList`,
    `GitCommitDetail.files`, the full `FetchTimelineItem` payload,
    `ExportSessionCloneBundle`, the Forge PR file list) along with any other
    long answer: on the Relay an answer of about 2.2 MB or more no longer
    exceeds the 3 MiB frame limit, and on both routes one long answer no
    longer occupies the writer while events and other answers wait.
  - The RPC's execution slot is released before its first chunk is queued
    (the P0 rule); its pending permit is held until the last chunk is queued,
    which bounds how many answers wait for room.
  - The client keeps a chunk only for a request still waiting
    (`chunked.rs`): chunks must arrive in order from index 0, agree on
    `count` and `totalBytes`, and add up to exactly `totalBytes`; an answer
    may have at most `REMOTE_CHUNKED_RESPONSE_MAX_CHUNKS` (128) chunks and
    64 MiB, the connection holds at most 128 MiB of partial answers, and an
    answer must finish within 120 s of its first chunk. A chunk that breaks
    any of these fails its request (`remote_chunked_response_invalid`,
    `_too_large` or `_timeout`) and drops what was held. A request that is
    answered, times out, or whose caller gives up drops its partial answer,
    and a closed or replaced connection drops all of them.
- An `agent_session` event whose payload is `{"relayBehind": {sessionId,
  afterSequence, skippedEvents}}` stands for live events the desktop's Relay
  writer collapsed under pressure. It carries the outer sequence of the last
  event it replaces, so it arrives as a gap (or, when exactly one event was
  collapsed, as the next event) and maps to a timeline `Lagged` whose
  `refetch.session_id` names that session.
- Domain and binary consumers use separate bounded queues. Binary consumers may
  select a stream id so Terminal frames cannot be stolen by another transfer.
  A domain queue overflow publishes one explicit resync marker instead of
  presenting later events as a false contiguous stream.
- `file`, `git`, `provider`, and `device` events are projection invalidations,
  not append-only business streams. Gaps or bursts on one of these channels
  coalesce to the newest invalidation for that channel without pausing Agent or
  Terminal domains. The bounded event queue reserves at most one invalidation
  slot per projection channel and preserves those slots when a business-stream
  overflow emits its explicit resync marker.
- Native mobile paces catalog reads (`ListSessions` + `GetSidebarOrganization`,
  plus `ListWorkspaces` only when forced or a listed session names an unknown
  workspace) in `apps/mobile/src/refresh_policy.rs`. Payload-less `sidebar`
  invalidations are single-flight with at most one queued pass, debounced on
  the trailing edge (750 ms, at most 3 s while invalidations keep arriving),
  started at most once per 3 s in the foreground and 30 s in the background,
  and never within 1 s of the previous pass ending. A burst of N invalidations
  costs at most two catalog reads. Reads the user is waiting on (a mutation
  they made, a resume) are only coalesced (200 ms), not paced. Against a
  runtime with `catalog_delta_v1` a pass reads `ListSessionsSince` first and
  then only the projections it flags (see `remote-domain-apis.md`, "Session
  Catalogue Revisions"), so a resume with nothing new costs one read.
- `remote_rpc_timeout` and `remote_rpc_concurrency_limit` on a catalog read are
  back-off signals: retry after 2 s, 4 s, 8 s ... capped at 60 s with ±25%
  jitter, at most five automatic retries, reset on success. Relay or gateway
  rate limits (`remote_rate_limited`, `relay_rate_limit`,
  `relay_bandwidth_limit`, `relay_queue_limit`, `relay_connection_limit`,
  `relay_network_blocked`, `relay_daily_allowance_exhausted`, and
  traffic-limit codes) hold every later catalog read back for 30 s doubling to
  10 min and are never retried automatically; a spent daily allowance also
  holds catalog reads, live-scope re-drives, and reconnect attempts until the
  next 00:00 UTC (cleared on a later success or manual retry), and
  `relay_network_blocked` backs off the reconnect loop on the same 30 s–10 min
  ladder instead of retrying every 15 s. Every backoff also delays
  invalidation-driven reads.
- Mobile honours `Lagged` refetch hints: a `sidebar` lag re-reads the catalog, a
  `file`/`git`/management lag only stales (or reloads a visible) panel, an
  `agent_session` lag re-reads the open transcript from its trailing turn
  (tracking up to 16 distinct lagged sessions per 150 ms batch before falling
  back to an unnamed refetch of the open session), and a `runtime` lag re-reads
  the open session's runtime selection once. Lags arriving within 150 ms are
  merged into one refetch per stream. The `ResyncRequired` notices a reconnect
  handshake queues ahead of every other event are answered by the reconnect's
  own catalog and transcript reads, not re-read again. A lag never flips the
  connection banner to connecting.
- Against a runtime with `event_replay_v1`, a reconnect names the open
  session's position in the handshake (`set_replay_timelines`, only for a
  settled window: one with a turn in flight is re-read from its turn boundary
  as before). The runtime replays what it missed as live events, so the
  reconnect reads no transcript: it costs one `ListSessionsSince`. A
  `replay_out_of_range` resync from that handshake is not covered by the
  reconnect's reads and re-reads the open transcript.
- Mobile keeps a cache per paired runtime in files under the app's data
  directory (`remote-cache/<host>/`; the key-value storage is capped at 5 MB
  for everything the app keeps):
  - `catalog.json`: the committed catalogue (`SessionCatalogSnapshot`: epoch,
    revision, rows), the workspace list and the sidebar organisation. It is
    written only after a catalogue pass commits, so the revision on disk never
    runs ahead of what the phone installed; a pass dropped or left
    uncommitted leaves the previous file.
  - `timeline/`: the newest transcript window of up to 30 sessions, at most
    20 MB together, evicted least recently used first (opening a window counts
    as a use), indexed by `timeline-index.json` beside the directory. The
    single `vibex.mobile.timeline.v1` storage entry it replaces is removed on
    start. The open window's live growth is written back at most every 5 s.
  - A catalogue pass drops the windows of sessions its listing no longer has
    (deleted while the phone was away). Removing a paired runtime, or the
    runtime revoking the phone, deletes its whole directory.
  - A cold start renders the list, the workspace list, the sidebar and the
    first session's window from this cache before the runtime answers, and
    seeds the backend's mirror with the kept revision. The connection loop
    then treats it like a reconnect: one `ListSessionsSince` delta and one
    transcript delta (or replay) for the open session. The open session's
    desktop draft and token usage are read once connected, as an open would.
- Resume, screen-on, and user-present wakes dedup the socket probe and the
  foreground catalog read in separate 5 s windows: a background screen-on
  `ProbeOnly` wake does not suppress an unlock 1–4 s later (`RefreshOnly` when
  the catalog is stale, without probing the socket a second time). A healthy
  socket is probed; the catalog is read only in the foreground and only when
  the socket was rebuilt since the last successful read or that read is older
  than 30 s. A network change still forces a reconnect.
- After the reconnect listing, mobile narrows the handshake's all-sessions
  subscription with a re-subscribe (no cursors, so no resync): in the
  foreground every topic with `session_ids = [open session]` (`[]` on the
  list); in the background `session_ids = []` and no `runtime`, `terminal`,
  `file`, or `git` topics. A failed scope update is retried inline up to four
  times (1 / 2 / 4 / 8 s, waking early on wanted-scope change or socket
  generation change), and thereafter — or immediately for rate-limited
  refusals — re-driven on successful heartbeats via `LiveScopeRetry` (capped
  at 300 s, reset on success or new socket). When a scope the runtime accepted
  brings back the open session or the panel topics, mobile re-reads the open
  session's trailing turn and stales Files, Git, and runtime caches. Runtimes
  that predate `session_ids` ignore it and keep streaming every session.
- Terminal frames preserve raw bytes and validate stream id, generation,
  sequence, checksum, bounded buffering, and rebuild/reset conditions. File
  chunks validate transfer id, sequence, offset, per-chunk SHA-256, total size,
  maximum size, cancellation, and final size before committing the sink; the
  receiver streams into a sink rather than buffering the complete file.
- Durable credential stores keep grant metadata and the long-lived device
  identity separate. Debug/serde projections never expose auth tokens or
  private keys, and no session key, pairing challenge, prompt, file content, or
  Terminal output is persisted.
- HTTP JSON bodies are consumed incrementally and rejected once the bounded
  response limit is exceeded; a large `Content-Length` fails before body read.
  WebSocket callbacks feed a bounded channel and may force reconnect/resync when
  a slow consumer exhausts capacity.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Entry hint schema/kind/origin/transport is invalid or uses an untrusted custom scheme | `remote_pairing_entry_hint_incompatible`, `remote_pairing_entry_hint_invalid`, or `remote_pairing_entry_untrusted`; send no claim. |
| Mobile transport matches no offered route, or entry origin matches zero or multiple offered routes | `remote_pairing_entry_route_mismatch` or `_route_ambiguous`; send no claim. |
| One-time claim has a possibly post-dispatch failure | Return the typed claim error; do not replay across Direct/Relay. |
| Claim response device/public key/grant or route bundle is invalid | `remote_pairing_claim_response_invalid` or route validation error; export no credential. |
| Candidate list empty/over limit | `remote_candidate_count_invalid`; no probe beyond the bound. |
| Direct URL is insecure outside explicit loopback, contains credentials/query/fragment, or has invalid backoff/queue limits | Structured local validation error; no network request. |
| Pinned route is not HTTPS/WSS, uses a hostname/public IP, or has malformed/oversized DER | `remote_pinned_tls_route_invalid` / `remote_tls_certificate_invalid`; make no request. |
| Pinned HTTP/WSS presents a certificate other than the stored certificate | TLS transport failure; never retry with hostname or certificate checks disabled. |
| A local numeric Direct/Relay URL is configured while environment proxies are present | Use a proxy-free HTTP client; do not send local pairing, probe, or ticket requests to the proxy. |
| Stored credentials omit `localNetwork` | Load it as `None` and continue using the existing Direct/Relay bundle. |
| Android receives a valid public chain with no OCSP responder | Verify both HTTP and WSS through the bundled WebPKI roots; do not publish a false `Revoked` state. |
| Android certificate hostname, chain, signature, validity window, or root trust is invalid | Return the typed HTTP/WS transport failure and remain offline; never bypass certificate verification. |
| `/api/v2/info` identity or v2 range mismatch | `remote_server_identity_mismatch` / `remote_protocol_incompatible`; do not issue a WS ticket. |
| Reconnect removes an enabled feature or permission | Replace the shared facade snapshot and remove the operation; never retain stale UI authority. |
| Pairing claim challenge/nonce/device key is missing or insecure URL is used | `remote_pairing_request_invalid` / `remote_secure_context_required`; challenge is not retained. |
| WS ticket is missing, expired, reused, or server confirmation mismatches | Reject authentication and keep the socket out of `online`. |
| RPC times out while the socket remains usable | `remote_rpc_timeout`; keep socket state separate and require idempotency result query for mutations. |
| Socket closes with an in-flight mutation | `remote_rpc_result_unknown`; mark the mutation unknown and never replay it automatically. |
| Event generation/sequence gaps, queue overflow, or reconnect rewind | `BackendEvent::Lagged` with authoritative refetch metadata; do not deliver a later event as contiguous. |
| Two Agent sessions publish local timeline sequences such as `19` then `3` | Send outer `agent_session` domain sequences `1` then `2` on a fresh connection while preserving `19` and `3` inside their typed payloads. |
| Projection invalidation burst or out-of-order invalidation | Keep one newest `ProjectionInvalidated` event for that channel and leave strict Agent sequence handling active. |
| Binary stream id/generation/sequence/checksum/offset is invalid | Reject the frame, request reset/rebuild, and write no unvalidated bytes. |
| File chunk exceeds chunk/transfer limit or final size does not match | Reject before sink finish; invoke cancellation/cleanup and preserve no partial success claim. |
| Stored credential JSON is malformed or private material appears in Debug | Return storage validation failure; redaction tests fail closed. |
| Auto route reports revoked/authentication-required/incompatible/identity mismatch | Publish the matching terminal state; do not probe or reconnect another route. |
| HTTP response exceeds the JSON byte budget | `remote_http_payload_too_large`; do not allocate the full response. |

### 5. Good / Base / Bad Cases

- Good: a mobile Tailnet entry selects the first valid Tailnet candidate in
  server offer order, performs one claim, commits a credential containing all
  routes, and Auto later uses the same paired device identity across
  Direct/Relay handoff.
- Good: Auto probes LAN and Tailnet candidates in parallel, chooses the healthy
  low-latency path, then uses the same paired device identity for the ticket and
  v2 handshake while exposing the selected active route.
- Good: with no Tailnet, published Direct route, or Relay, the local candidate
  passes pinned HTTPS probe, obtains a WS ticket, reaches v2 Online over pinned
  WSS, and completes a heartbeat.
- Good: an Android client claims and attaches over a publicly trusted Tailnet
  HTTPS/WSS endpoint whose leaf has CRL metadata but no OCSP responder; both
  transports validate the same chain and neither reports `Revoked`.
- Good: a mobile suspend/reconnect or bounded queue overflow produces a lagged
  event and authoritative timeline/runtime refetch; an uncertain Agent send is
  resolved by `GetMessageSubmission` before any retry.
- Good: reconnecting from a server with `device_pairing` to one that advertises
  only `device_management` removes pairing from every existing facade clone.
- Good: 100 file invalidations coalesce into one authoritative Files refetch
  while a contiguous Agent event remains deliverable.
- Good: a running background session and the selected completed session can
  interleave timeline events without changing the selected timeline's loading
  state; the transport domain cursor stays contiguous while each payload keeps
  its own session cursor.
- Good: a Terminal stream with an evicted frame emits `reset_required`, while a
  large file is written chunk-by-chunk into a sink and the final total/checksum
  is checked before commit.
- Base: a loopback HTTP fixture is allowed only when the development host
  explicitly sets the exception; product mobile state remains HTTPS/WSS-only.
- Base: non-Android clients continue using their existing platform trust path.
- Base: a credential created before `localNetwork` existed still connects through
  its prior Direct/Relay candidates.
- Bad: use the entry hint as a URL, try Direct and Relay claims in sequence, probe
  by consuming the offer, put the grant in a URL, treat an RPC timeout as socket
  death, resend a prompt after reconnect, advance a cursor on a dropped event,
  share one binary queue between Terminal and File, or use `Response::bytes()`
  before enforcing the HTTP limit.
- Bad: merge reconnect capabilities into the old snapshot, or let a projection
  invalidation gap pause unrelated sequenced domains.
- Bad: assign `RemoteEventV2.sequence = TimelineLiveEvent.sequence`; timeline
  sequences are local to a session and cannot order a multi-session channel.
- Bad: fix an Android availability failure with
  `danger_accept_invalid_certs`, or configure WebPKI roots for HTTP while
  leaving WSS on the failing platform verifier.
- Bad: discard the local route after claim, resolve `vibex-lan.local` later,
  require Relay when the local probe is healthy, or share the pinned trust store
  with unrelated Direct candidates.

### 6. Tests Required

- `cargo test -p vibex-remote-client --locked` covers secure URL policy, exact
  Direct/Tailnet/Relay entry selection, mismatch/ambiguity/custom-scheme
  rejection, one-route claim smoke, candidate selection, control waiter cleanup,
  bounded domain/binary queues, stream filtering, cursor gap/rewind/reconnect
  behavior, credential redaction, Terminal rebuild, and File chunk cases.
- `local_lan_smoke` must configure no Tailnet, published Direct route, or Relay;
  perform discovery bootstrap, encrypted approval/claim, pinned HTTPS probe,
  pinned WSS v2 Online, and heartbeat. Mobile storage tests must deserialize an
  otherwise valid older credential with no `localNetwork` field.
- Direct and Relay loopback smoke probes must construct no-proxy clients so a
  developer or CI environment proxy cannot turn a healthy local endpoint into a
  false `remote_candidates_unreachable` failure.
- Regression coverage must keep
  `shared_facade_tracks_capability_additions_and_removals_after_reconnect`,
  `projection_invalidation_gaps_coalesce_without_pausing_other_domains`, and
  `projection_invalidation_burst_coalesces_without_pausing_agent_events` green.
- `cargo test -p vibex-remote timeline_live_events_use_a_connection_scoped_domain_sequence
  --locked` must prove interleaved session payload sequences remain unchanged
  while their outer domain sequences are contiguous.
- Direct compression: `direct_frames_are_deflated_only_for_clients_that_negotiate_it`
  (a real socket: the same sidebar event deflated for a client that
  advertised `frame_deflate_v1` and text for one that did not, a deflated
  frame from the client handled, and a frame that inflates past the limit
  closing the socket), `only_read_only_answers_without_secrets_are_compressible`
  and `direct_frames_deflate_only_when_negotiated_and_smaller` (gateway),
  `direct_socket_inflates_and_deflates_only_credential_free_frames` and
  `frame_deflate_is_advertised_only_in_the_direct_hello` (client).
- Requests without their proof (`connection_auth_v1`):
  `request_proofs_come_out_and_go_back_in` (core),
  `requests_leave_their_proof_out_only_for_a_connection_auth_gateway`
  (client: no proof toward a gateway that advertises it, a large read
  deflated and a mutation as text; the proof kept and nothing deflated
  toward an older one) and
  `relay_answers_keep_their_compressibility_and_chunk_when_long` (gateway:
  a request without its proof is answered under the session's). Every
  client smoke test now runs without per-request proofs.
- Event batching: `event_batches_and_answer_chunks_have_their_own_frame_kinds`
  (core), `direct_event_batches_keep_order_and_never_hold_other_frames` and
  `direct_events_are_batched_only_for_clients_that_negotiate_it` (gateway,
  the latter over a real socket: the same 40 events in fewer frames, in the
  same order, only for a client with the capability),
  `event_batches_apply_like_their_events_one_by_one` (client).
- Chunked answers: `answers_split_into_bounded_chunks_on_character_boundaries`
  (core), `long_answers_go_in_chunks_only_to_clients_that_reassemble_them`
  (gateway), the client's `chunked.rs` tests (order, gaps, repeats, sizes
  that disagree, limits, timeout, the buffer cap) and
  `chunked_answers_resolve_their_request_and_hold_nothing_else`;
  `session_reads_smoke` reassembles its 2 MiB timeline answers from chunks
  over Direct and pinned LAN TLS.
- `only_direct_readers_inflate_deflate_frames` (client): a Relay reader never
  inflates a `frame_deflate_v1`-looking binary frame.
- Relay binary payloads (`relay_binary_v1`, see `remote-relay.md`):
  `relay_uploads_go_raw_only_to_a_desktop_that_opens_them` (client), and the
  Relay smoke, whose file and terminal streams travel raw.
- Flow acknowledgements: `flow_ack_tracker_acks_by_bytes_frames_and_time`,
  `flow_ack_tracker_owes_nothing_for_a_counter_it_already_acknowledged` and
  `flow_ack_round_trips_and_older_peers_see_unknown` (core),
  `relay_behind_marker_is_a_timeline_lag_naming_its_session` (client), and the
  Relay smoke's 160 heartbeats after the handshake, which only complete when
  the device's acknowledgements open the desktop's 64-frame window.
- `cargo test -p vibex-mobile` covers the refresh policy: invalidation bursts
  (one read, `sidebar_invalidation_burst_costs_one_catalog_read`), pacing under
  continuous invalidations, retry backoff caps and jitter, resume merging, lag
  storm merging, and live-scope narrowing transitions.
- `cargo check -p vibex-mobile --locked` proves the native mobile transport,
  bounded WebSocket channel, storage traits, and shared Backend graph remain
  native-platform-safe.
- Direct smoke must cover `/api/v2/info` probe without offer consumption,
  pairing claim, device identity, WS ticket, v2 crypto confirmation, subscribe,
  heartbeat, disconnect, and reconnect. Relay smoke covers E2EE claim, handoff,
  revoke, and reconnect without cross-route claim replay. A TLS/WSS fixture is
  required before a production LAN/Tailnet release claim; loopback HTTP is
  development evidence only.
- `pnpm check:mobile-native` must validate the native mobile contract after
  target-reachable remote changes. Its self-test must reject a missing Android
  HTTP root override, missing WSS connector, or disabled certificate
  verification. Run workspace Rust checks and `git diff --check` before commit.
- Android device qualification must claim a real publicly trusted HTTPS offer,
  establish its WSS session, and confirm logs contain neither a false
  certificate `Revoked` result nor a process crash.

### 7. Wrong vs Correct

#### Wrong

```rust
let claim_url = options.entry_hint.origin.unwrap();
for route in [claim_url, offer.relay_candidate.url] {
    if claim_pairing_offer(route, request.clone()).await.is_ok() { break; }
}
let bytes = response.bytes().await?;
if bytes.len() > MAX_JSON_BYTES { return Err(too_large()); }
let client = reqwest::Client::new(); // Android platform verifier on product routes.
let socket = tokio_tungstenite::connect_async(request).await?;
let local = offer.direct_candidates[0].url; // Persist vibex-lan.local.
let event_sequence = timeline_event.sequence; // Wrong sequence space.
// A slow WebSocket consumer advances the cursor before the event is retained.
send_message_again_after_timeout(request).await?;
facade_capabilities.extend(reconnected_server_capabilities);
```

#### Correct

```rust
let route = select_pairing_claim_route(&offer, &entry_hint)?;
let response = claim_exactly_once(route, request).await?;
let info = http_json(remote_http_client()?.get(info_url)).await?;
let socket = connect_async_tls_with_config(
    request,
    None,
    false,
    Some(android_websocket_connector()?),
).await?;
let local = DirectCandidate {
    url: resolved_numeric_lan_origin,
    tls_certificate_der: Some(encrypted_transcript_certificate),
    priority: 0,
    ..candidate
};
validate_claim_response(&offer, &provisional_identity, &response)?;
let event = timeline_domain_event(timeline_event, generation, &mut domain_sequence);
let body = read_chunks_with_limit(response, MAX_JSON_BYTES).await?;
let decision = if is_projection_invalidation(&event) {
    sync.observe_invalidation(event.clone())
} else {
    sync.observe(event.clone())
};
bounded_domain_queue.push_or_resync(event, decision);
facade.replace_capabilities(remote_capabilities(Some(&server_info)));
if mutation_is_unknown {
    query_authoritative_submission(idempotency_key).await?;
}
```

The transport enforces byte/queue bounds before publishing, and mutation
recovery is an explicit authoritative query rather than a best-effort replay.

## Scenario: Online Mobile Agent Notifications

### 1. Scope / Trigger

- Trigger: changing `AgentNotificationIntent`, Remote live-event topics,
  native Android/iOS notification presentation, `com.longbridge.nsh.ConnectionService`,
  or notification-tap routing.
- This scenario covers an installed Native Shell (`nsh`) mobile client with an
  active authenticated Direct or self-hosted Relay Remote v2 connection.

### 2. Signatures

```text
Remote v2 topic/channel = "agent_notification"
BackendEvent::Notification(AgentNotificationIntent)
AgentBackend::resolve_opaque_locator(notification_id, opaque_locator)
Android service = com.longbridge.nsh.ConnectionService
  android:exported="false"
  android:foregroundServiceType="remoteMessaging|connectedDevice"
  START_NOT_STICKY
NativeHost JNI = nativeTakeConnectionService, nativeConnectionServiceDesired,
  nativeConnectionServiceText, nativeConnectionServiceChannelName,
  nativeConnectionServiceChannelDescription
```

### 3. Contracts

- The PC gateway subscribes to the authoritative Agent notification stream and
  emits a typed `agent_notification` live event. Access requires
  `ReadAgentSession`; the topic is available to read-only and stronger paired
  device grants.
- Direct and Relay clients subscribe to the same topic and apply contiguous
  generation/sequence duplicate rules within one connection before exposing a
  typed backend event. The topic is ephemeral: never persist or hand off its
  cursor across reconnect because it has no authoritative catch-up operation;
  stable notification IDs provide replacement across connections. Shared
  timeline controllers ignore this event because it is presentation intent,
  not timeline state.
- Native mobile rejects expired intents and suppresses the OS notification only
  while its target session is visibly selected in the foreground. Otherwise it
  presents generic, localized copy with the stable notification ID so the OS can
  replace a duplicate delivery.
- The Native Shell (`nsh`) host lifecycle callback publishes background state
  and detaches the UI event receiver before enqueueing the UI lifecycle event.
  The connection and its only domain-event subscription run on a
  process-lifetime Tokio runtime, never on a UI-owned task. While backgrounded,
  that reader invokes the native notification presenter directly and drops other
  UI events.
- After an authenticated Android connection succeeds in the foreground,
  `MainActivity` starts the non-exported `com.longbridge.nsh.ConnectionService`
  (`foregroundServiceType="remoteMessaging|connectedDevice"`) with localized
  ongoing notification copy (`ConnectionServiceCopy`). Android backgrounding
  keeps the selected transport online instead of applying `AppBackgrounded`,
  because that signal intentionally degrades and reselects transports that are
  expected to be suspended. Resume may still apply `AppResumed` to recover a
  socket that actually went offline.
- `ConnectionService` owns no credential, socket, event queue, or business
  state. It only keeps the Rust process eligible to run (and refreshes power
  locks when active). Stop it when the user disconnects or replaces the runtime,
  or when the connection becomes revoked or incompatible.
- Non-notification live events received while backgrounded are not queued for the
  paused UI; the background live scope does not request timeline, Runtime,
  Terminal, Files, or Git events at all. Resume restores the foreground scope,
  re-reads the open session's trailing turn, and refetches the catalog when it
  is stale (see the pacing rules in the transport scenario) before applying
  more presentation state.
- Ask for OS notification permission only after a paired backend connects.
  Existing paired installs receive the same one-time Android request on upgrade;
  Android persists that the request was made rather than prompting at every
  launch.
- Notification taps carry only `notification_id + opaque_locator`. Buffer a
  cold-start tap until the Native Shell (`nsh`) host subscribes and the paired
  backend is online, then call the authenticated PC resolver. Navigate only when
  it returns a resolved authoritative session; invalid, expired, deleted, or
  revoked targets never navigate directly from native payload data.
- Lock-screen copy and native payloads must not include prompt/answer text,
  commands, file paths, tool output, approval details, or any auth material.

### 4. Validation & Error Matrix

- On Android, a live Remote event plus a local native notification works while
  `com.longbridge.nsh.ConnectionService` and the process remain alive. The
  service is `START_NOT_STICKY` and does not promise delivery after force-stop,
  process kill, reboot, or credential revocation. iOS can still suspend the live
  connection after backgrounding.
- `apps/relay-server` now ships `POST /api/push/registrations` and
  `POST /api/push/dispatch` (advertised via
  `RelayServerFeatures::{push_registration, push_dispatch, push_provider_configured}`
  and gated by operator-configured APNs/FCM adapter settings and push auth
  tokens). Never copy the Relay operator bearer token into pairing offers or
  mobile credentials; killed-process background push still requires a
  paired-device authenticated push registration/dispatch contract and must not
  be claimed on live-only connections.

| Condition | Required result |
| --- | --- |
| The installed APK predates the background-service build or omits required foreground-service permissions | Device qualification fails before testing delivery; source files and a locally built APK are not evidence about the installed package. |
| The launcher is resumed and the Vibex Activity is `STOPPED`, but `com.longbridge.nsh.ConnectionService` is absent or not foreground | Background delivery qualification fails. |
| The Activity is `STOPPED` and the Vibex process becomes cached/frozen instead of remaining in the foreground-service state | Background delivery qualification fails. |
| The user force-stops Vibex, Android kills the process, or the device reboots | Live-only delivery ends without silently claiming push support. |

### 5. Good / Base / Bad Cases

- Good: install the newly built APK, connect in the foreground, open the system
  launcher, then observe `com.longbridge.nsh.ConnectionService` running as a
  foreground service (`remoteMessaging|connectedDevice`) and a non-cached,
  non-frozen Vibex process while the Activity is `STOPPED`.
- Base: foreground notifications continue through the same Rust subscription and
  native presenter while the Activity is resumed.
- Bad: inspect the new source manifest or compile an APK, then test an older
  installed package whose manifest and process state do not contain the service.

### 6. Tests Required

- Core/Agent tests cover stable privacy-bounded intent production.
- Gateway tests include `agent_notification` in permission-filtered topics.
- Remote-client tests decode the topic into `BackendEvent::Notification`.
- Mobile tests cover bounded action validation, cold-start buffering, foreground
  forwarding, background native notification routing, terminal connection
  shutdown, background UI-event dropping, localized `ConnectionServiceCopy`, and
  recreated-Activity lifecycle state. Android validation covers the non-exported
  `com.longbridge.nsh.ConnectionService`, `remoteMessaging|connectedDevice`
  foreground-service permissions, `START_NOT_STICKY`, and `NativeHost` JNI
  bridge signatures.
- Device qualification installs the freshly built APK and verifies its package
  update time plus foreground-service permissions before launch. After an
  authenticated connection, resume the system launcher and assert with Android
  system state that the Vibex Activity is `STOPPED`,
  `com.longbridge.nsh.ConnectionService` is foreground with type
  `remoteMessaging|connectedDevice`, and the process is neither cached nor
  frozen.

### 7. Wrong vs Correct

```text
Wrong: native payload session id -> open session without backend validation
Correct: buffered id + opaque locator -> authenticated PC resolve -> open session

Wrong: put the self-hosted Relay operator bearer in a pairing bundle
Correct: keep operator push tokens server-side; never leak them into pairing offers or mobile credentials

Wrong: Android background event -> UI-owned task -> native local notification
Correct: ConnectionService + process Tokio reader -> native presenter; resume -> authoritative refetch

Wrong: ConnectionService owns a second socket or credential copy
Correct: ConnectionService keeps process runnable; one Rust manager owns the backend and event subscription

Wrong: build new APK -> leave old APK installed -> report background delivery result
Correct: install new APK -> verify installed manifest/update time -> connect -> background -> inspect Activity/service/process state
```
