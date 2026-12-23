# Self-Hosted Relay and E2EE Transport

This specification covers `crates/relay`, the zero-knowledge self-hosted Relay
server (`apps/relay-server`), the PC outbound Relay client and
`RemoteDispatcher` bridge, deployment assets, and NAT smoke verification.

Related references:

- [Remote Protocol v2 and Core Transport](./remote-protocol.md)
- [LAN Pairing and Publication Controller](./remote-pairing.md)
- [Remote Domain APIs](./remote-domain-apis.md)
- [Native Mobile Transport and Online Notifications](./remote-mobile-transport.md)
- [Relay NAT Smoke Checklist](../../smoke/relay-nat.md)

## Scenario: Relay Protocol and E2EE Transport Foundation

### 1. Scope / Trigger

- Trigger: changing `crates/relay`, Relay protocol DTOs in `crates/core/src/relay.rs`,
  or E2EE frame sealing/opening and replay protection.

### 2. Signatures

Core DTO source of truth:

```text
RelayRoomId
RelayConnectionId
RelayPeerId
RelayFrameId
RelaySessionId
RelayProtocolVersion { major, minor }
RelayFrameKind =
  pair_request | pair_response | command | response | event |
  heartbeat | heartbeat_ack | error
RelayErrorCode =
  unsupported_protocol | invalid_frame | invalid_room | invalid_correlation |
  crypto_setup_failed | decrypt_failed | replay_detected | frame_out_of_order
RelayHandshakeHello { protocol_version, room_id, peer_id, public_key,
  supported_versions, timestamp_ms }
RelayHandshakeReady { protocol_version, selected_version, room_id, session_id,
  peer_id, public_key, timestamp_ms }
RelayEncryptedFrame { protocol_version, room_id, session_id, frame_id,
  sender_peer_id, recipient_peer_id, correlation_id, kind, nonce, ciphertext,
  counter, created_at_ms }
RelayPlaintextEnvelope { room_id, session_id, sender_peer_id, recipient_peer_id,
  correlation_id, kind, counter, issued_at_ms, business_payload_json }
RelayHeartbeat { room_id, peer_id, connection_id, sequence, sent_at_ms }
RelayHeartbeatAck { room_id, peer_id, connection_id, sequence,
  acknowledged_at_ms }
RelayError { code, message, correlation_id, retryable, created_at_ms,
  retry_after_ms?, banned_until_ms? }
RelayControlMessage =
  hello | ready | encrypted | heartbeat | heartbeat_ack | error
```

Relay helper API:

```text
RelayKeypair::generate() -> keypair
RelayKeypair::public_key_base64() -> String
RelaySession::establish(local_keypair, remote_public_key_base64,
  RelaySessionConfig { room_id, session_id, local_peer_id, remote_peer_id })
  -> RelaySession
RelaySession::seal_json(kind, correlation_id, business_payload_json)
  -> RelayEncryptedFrame
RelaySession::seal_json_with(kind, correlation_id, business_payload_json,
  compressible) -> RelayEncryptedFrame
RelaySession::seal_binary(kind, correlation_id, bytes) -> RelayEncryptedFrame
RelaySession::open_json(RelayEncryptedFrame) -> RelayPlaintextEnvelope
RelaySession::open_frame(RelayEncryptedFrame)
  -> RelayOpenedFrame { envelope, binary: Option<Vec<u8>> }
RelaySession::{set_compress_outbound, set_binary_outbound}(bool)
deflate_frame(bytes, min_bytes) -> Option<Vec<u8>>   // 0x01 + raw deflate
inflate_frame(bytes, max_bytes) -> Result<Vec<u8>, DeflateFrameError>
```

### 3. Contracts

- `crates/core/src/relay.rs` owns Relay DTOs. GPUI Desktop and native mobile
  Relay mode consume those Rust types through the shared Backend contracts
  instead of redefining frame variants.
- `crates/relay` owns E2EE helpers, encrypted frame encode/decode, room and
  correlation validation, and replay/counter state. It must not depend on
  `crates/remote`, `crates/agent`, `crates/db`, `crates/fs`, `crates/git`,
  `crates/terminal`, or provider SDKs.
- Relay transport wraps existing `RemoteRequestEnvelope`,
  `RemoteResponseEnvelope`, `RemoteLiveEventEnvelope`, and v2 business payloads
  as encrypted JSON payloads. It must not introduce a second Agent/file/Git/
  terminal/provider business API.
- E2EE uses established Rust crypto crates: X25519-compatible key agreement,
  HKDF-SHA256 session key derivation, and XChaCha20-Poly1305 authenticated
  encryption.
- Session key derivation is bound to room id, session id, peer ids, and public
  keys so copied key material cannot silently apply to a different Relay room or
  peer pair.
- Every encrypted frame authenticates visible metadata as AEAD associated data
  and repeats the same metadata inside the decrypted plaintext envelope:
  protocol version, room id, session id, sender peer, recipient peer,
  correlation id, kind, and counter.
- Replay protection is strict and direction-local: each session direction starts
  at counter `1`; the receiver accepts only the next expected counter. Duplicate
  or lower counters fail as replayed. Higher counters fail as out-of-order.
- Plaintext encodings, chosen per peer by handshake capability and told apart
  by their first byte. Every peer opens a JSON plaintext (`{`). A plaintext
  that starts with `0x01` is raw deflate of one of the others
  (`plaintext_deflate_v1`: sent only to a peer that advertised it, only from
  512 bytes and only when smaller; inflating past 16 MiB is
  `relay_invalid_frame`). A plaintext that starts with `0x02`
  (`relay_binary_v1`) is a binary plaintext: a 4-byte big-endian envelope
  length, the envelope JSON (whose `business_payload_json` is
  `{"encoding": "remote_binary_raw"}`), then the raw bytes of one Remote v2
  binary frame. Without `relay_binary_v1` those bytes travel base64url-encoded
  inside the envelope (`{"encoding": "remote_binary_base64url", "bytes"}`), so
  a binary frame is base64-encoded twice (about ×1.78) instead of once
  (×1.34). `seal_binary` picks the form from `set_binary_outbound`; `open_frame`
  returns the raw bytes, and `open_json` refuses a binary plaintext rather
  than dropping its bytes. A binary plaintext is deflated like any other when
  `plaintext_deflate_v1` is on (terminal output shrinks; compressed file
  chunks fall back to raw). The deflate codec (`deflate_frame` /
  `inflate_frame`) is the one Remote codec: Direct `frame_deflate_v1` frames
  use the same bytes.
- Compression safety. `plaintext_deflate_v1` deflates only what the sender
  marks compressible: `seal_json` deflates every frame (when the peer
  advertised the capability), `seal_json_with(..., compressible: false)`
  never does, so a frame that carries a secret is never compressed together
  with text an attacker can influence. The desktop marks what it sends by
  the Direct rule (`RelayRemoteOutbound::Json { message, compressible }`, see
  below); a device marks what it sends by its own (`remote-mobile-transport.md`).
- A plaintext carries either a JSON message or raw bytes, never both. The
  desktop reads a Remote v2 message only from a frame without raw bytes, and
  takes raw bytes only with the `remote_binary_raw` envelope
  (`RELAY_BINARY_PLAINTEXT_ENCODING`); a frame that pairs raw bytes with any
  other envelope (a JSON message, say) is refused (`relay_invalid_frame` to
  the device) instead of the message being handled and its bytes dropped.
- Relay E2EE does not create a `RemoteAuthContext`. After the PC Relay client
  decrypts a business payload, it must still pass the embedded `RemoteAuthProof`
  or v2 authenticated device session through `crates/remote` auth and permission
  helpers.

### 4. Validation & Error Matrix

- Unsupported Relay protocol version -> `remote/relay_unsupported_protocol`.
- Frame room/session mismatch -> `remote/relay_invalid_room`.
- Frame sender or recipient does not match the current session ->
  `remote/relay_invalid_frame`.
- Public key, nonce, ciphertext, plaintext, or associated data is malformed ->
  `remote/relay_invalid_frame` or `remote/relay_crypto_setup_failed`.
- Authenticated decryption fails due to tampering, wrong key, wrong session
  key, or wrong associated metadata -> `remote/relay_decrypt_failed`.
- Duplicate or previously accepted counter -> `remote/relay_replay_detected`.
- Future counter before the expected counter -> `remote/relay_frame_out_of_order`.
- Error/debug output must redact private keys, plaintext business payloads,
  auth tokens, pairing codes, nonce bytes, and ciphertext bytes.

### 5. Good / Base / Bad Cases

- Good: a mobile Relay peer encrypts a `RemoteRequestEnvelope` or v2 message as
  an opaque `RelayEncryptedFrame`; the PC Relay session decrypts it, verifies
  metadata and counter order, then dispatches the recovered business envelope
  through `crates/remote` auth and permission checks.
- Base: Relay control DTOs serialize with stable `type` tags across `crates/core`,
  `crates/relay`, and `apps/relay-server`.
- Bad: Relay server code attempts to parse `business_payload_json`, decide
  whether a Git/file/terminal operation is allowed, or log decrypted payload
  fields. Relay servers must forward opaque encrypted frames only.

### 6. Tests Required

- Core serde tests for Relay ids, protocol version, frame kinds, control-message
  tags, heartbeat, error, and encrypted frame DTOs.
- Relay crate tests for encrypt/decrypt happy path with a serialized
  `RemoteRequestEnvelope`.
- Plaintext-leak tests proving serialized `RelayEncryptedFrame` values do not
  contain prompt bodies, auth tokens, file paths, terminal content, Git diffs,
  or Provider details.
- Debug/error redaction tests proving `Debug` output does not include nonce,
  ciphertext, private keys, or decrypted business payloads.
- Tamper, wrong-key, wrong-room/session, replay, and out-of-order tests with
  exact error-code assertions.
- Codec and binary plaintext tests:
  `deflate_frames_round_trip_above_the_threshold_only_when_smaller`,
  `inflating_past_the_limit_is_refused`,
  `binary_plaintexts_carry_raw_bytes_only_when_enabled` and
  `malformed_binary_plaintexts_are_rejected`, and
  `frames_marked_not_compressible_are_sealed_uncompressed`.
- Regression checks: `cargo test -p vibex-core remote`,
  `cargo test -p vibex-remote`, `cargo test -p vibex-relay`, and `pnpm check:rust`.

### 7. Wrong vs Correct

#### Wrong

```text
Relay server receives /api/rooms/{room_id}/command
  -> decrypt JSON
  -> inspect operation = git
  -> decide permission from room id
  -> forward or reject
```

This makes Relay trusted, leaks business metadata, and creates a second
authorization path outside PC device permissions.

#### Correct

```text
Relay server receives /api/rooms/{room_id}/command
  -> validates room-level transport constraints
  -> forwards RelayEncryptedFrame to PC WebSocket by correlation id

PC Relay client
  -> RelaySession::open_json(frame)
  -> parses business payload
  -> authenticates RemoteAuthProof / v2 session through crates/remote
  -> authorizes RemoteActionClass before local side effects
```

The Relay server sees only room/correlation/timing/size metadata and cannot
decrypt, forge, replay, or authorize business operations.

## Scenario: Self-Hosted Relay Server Room Bridge

### 1. Scope / Trigger

- Trigger: changing `apps/relay-server` routes, room lifecycle, WebSocket bridge,
  traffic quotas/rate limits, push relay endpoints, or `RelayServerInfo`.

### 2. Signatures

Relay server routes (`apps/relay-server/src/lib.rs`):

```text
GET  /health -> RelayHealthStatus
GET  /api/info -> RelayServerInfo
GET  /ws -> PC and device WebSocket room connections
POST /api/push/registrations -> RelayPushRegistration (operator-configured push auth)
POST /api/push/dispatch -> RelayOpaqueNotification -> RelayPushDispatchResult
POST /api/rooms/{room_id}/pair RelayControlMessage::Hello
  -> RelayControlMessage::Ready | RelayControlMessage::Error
POST /api/rooms/{room_id}/command RelayEncryptedFrame(kind = command)
  -> RelayControlMessage::Encrypted(kind = response) |
     RelayControlMessage::Error
```

Advertised feature summary:

```text
RelayServerFeatures {
  pc_websocket: bool,
  device_websocket: bool,
  websocket_frames: bool,
  http_pair_bridge: bool,
  http_command_bridge: bool,
  push_registration: bool,
  push_dispatch: bool,
  push_provider_configured: bool,
  phone_live_preview: bool, // default true; VIBEX_RELAY_ALLOW_PHONE_LIVE_PREVIEW
}
```

Shared bridge wrapper:

```text
RelayBridgeMessage {
  correlation_id: CorrelationId,
  room_id: RelayRoomId,
  message: RelayControlMessage
}
```

### 3. Contracts

- `apps/relay-server` is a workspace package named `vibex-relay-server` with a
  library router builder (`build_router` / `build_router_with_state`) and a
  binary entrypoint.
- The server depends on `crates/core` Relay transport DTOs only. It must not
  depend on `crates/relay` session/decrypt helpers, `crates/remote`,
  `crates/agent`, `crates/db`, `crates/fs`, `crates/git`, `crates/terminal`,
  `apps/desktop`, or provider SDKs.
- PC room registration is the first WebSocket frame and must be
  `RelayControlMessage::Hello`. A room has at most one active PC WebSocket
  connection and may host bounded paired device WebSocket connections over `/ws`.
- HTTP pair and command routes forward a `RelayBridgeMessage` to the room's PC
  WebSocket and wait for the matching `correlation_id`.
- Command routes require the path room to match `RelayEncryptedFrame.room_id`,
  require `kind = command`, and require a visible `correlation_id`.
- Push routes (`POST /api/push/registrations` and `POST /api/push/dispatch`)
  enforce traffic quotas, per-IP limits, and operator-configured push provider
  auth before registering installations or forwarding opaque push notifications.
  Push notifications carry only opaque metadata, never decrypted payloads.
- The Relay server must not decrypt, re-encrypt, mutate, inspect, or authorize
  encrypted business payloads. It forwards `RelayEncryptedFrame` values as
  opaque JSON.
- Heartbeats update room liveness and receive `RelayHeartbeatAck`. Room TTL,
  heartbeat freshness, pending request timeout, body size, WebSocket frame size
  (kept separate from `max_body_bytes` because base64-encoded E2EE envelopes add
  ~33% overhead), pending count, room count, per-IP/per-room bandwidth and
  cumulative traffic quotas (`RelayTrafficQuotaStatus`), and rate limits are
  enforced on the server.
- Unregistering the active PC connection removes the whole room and drops its
  disconnect broadcaster. Every device socket subscribed to that room must then
  leave its receive loop, abort its writer, and unregister its exact connection;
  a device socket must not remain attached to a room with no authoritative PC.
- `allow_phone_live_preview` (`VIBEX_RELAY_ALLOW_PHONE_LIVE_PREVIEW`, default
  `true` for self-hosted deployments) is advertised via
  `/api/info` (`features.phoneLivePreview`) so public or bandwidth-constrained
  Relays can disallow continuous phone preview streaming without blocking normal
  RPCs.
- Wildcard non-credentialed CORS (`*`, `GET, POST, OPTIONS`) applies to Relay
  routes because the Relay carries only E2EE payloads and uses no cookies or
  ambient credentials.
- Address violations and the penalty box (`ip_penalty_threshold` violations
  within `ip_penalty_window_ms` → escalating ban):
  - A WebSocket connection's violations (refused frames, invalid frames,
    per-address bandwidth or daily limits) count against its address at most
    once per second (`CONNECTION_VIOLATION_INTERVAL_MS`), shared by the
    connection's reader and writer. HTTP bridge requests are not
    deduplicated.
  - Running out of a room's daily allowance
    (`max_traffic_bytes_per_room_per_day`) is never an address violation: the
    allowance is spent by every peer in the room, and counting each refused
    retry turned one used-up allowance into a ban for the whole network. An
    address's own daily allowance (`max_traffic_bytes_per_ip_per_day`) still
    counts.
  - A frame refused on its route (the receiver's queue is full, or a room or
    route bandwidth limit) counts against the **sender's** connection, never
    the receiver's address: otherwise a sender could flood a room and get an
    innocent receiver's network banned. The slow receiver keeps
    connection-level handling only: frames to it are refused once its queue
    (`max_queue_bytes_per_connection`, 128 frames) is full, and a socket that
    cannot take a write for 15 s is closed. (Bytes the Relay does deliver
    still count towards the receiving address's own per-address token bucket,
    when one is configured.)
- Refused frames are reported to the sender:
  - PC → device: the frame is dropped and, if the PC's registration `Hello`
    advertised `sender_feedback_v1` (`RELAY_CAPABILITY_SENDER_FEEDBACK_V1`),
    the Relay sends it a peer message from that device carrying
    `Error { code: queue_limit | bandwidth_limit, retryable: true,
    retry_after_ms }`, at most once per second per connection
    (`SENDER_FEEDBACK_INTERVAL_MS`). The PC connection stays open. PCs that
    do not advertise the capability get no notice (as before): desktops
    before 0.1.14 answered any peer `Error` with an `InvalidFrame` error to
    that device, and a device ends its session on any `Error` frame.
  - Device → PC: unchanged, the device gets the `Error` (now with
    `retry_after_ms`) and its connection is closed.
  - `retry_after_ms` is the time left in the bandwidth window, the time for
    the room or address token bucket to refill the frame, or 1 s for a full
    queue, capped at 60 s.
- Ban and daily-allowance refusals carry retry hints. HTTP 429 responses send
  `Retry-After` (whole seconds, rounded up) and the JSON body's
  `retryAfterMs`; bans also send `bannedUntilMs` (Relay clock). A WebSocket
  `Error` frame (for example a room over its daily allowance refused at
  hello, after the 101) carries the same body fields. Daily allowances reset
  at 00:00 UTC, so `retryAfterMs` there is the time to the next UTC day. Both
  fields are optional: older Relays omit them and older clients ignore them.
  HTTP bridge bandwidth/queue 429s and per-address connection-attempt and
  room-creation 429s also carry `retryAfterMs` + `Retry-After` (bucket
  refill, 1 s, or the rest of the rate window). A room's daily-allowance
  refusal is logged at `warn` once, when the allowance runs out, and at
  `debug` for each retry after that.
- Clients treat a zero wait (`retryAfterMs: 0`, or a `bannedUntilMs` that is
  not in the future by their own clock) as no hint and fall back to
  `Retry-After`, then their own defaults.

### 4. Validation & Error Matrix

- Invalid JSON or wrong control-message shape -> HTTP 400 +
  `RelayErrorCode::InvalidFrame`.
- Unsupported Relay protocol version -> HTTP 400 +
  `RelayErrorCode::UnsupportedProtocol`.
- Invalid path room, path/body room mismatch, missing room, expired room, or
  duplicate active room connection -> HTTP 400/404/409 +
  `RelayErrorCode::InvalidRoom` as appropriate.
- Missing command correlation id, pending bridge limit, rate limit, unknown PC
  response correlation, or bridge timeout -> structured
  `RelayErrorCode::InvalidCorrelation`; timeouts are retryable HTTP 504.
- Body size violations -> HTTP 413 + `RelayErrorCode::InvalidFrame`.
- PC responses with an unknown or mismatched correlation id must not complete an
  unrelated HTTP request.
- PC WebSocket close, error, or replacement -> unregister that exact room
  connection and close every device socket registered under it; a stale PC
  connection id must not tear down its replacement.

### 5. Good / Base / Bad Cases

- Good: a paired mobile client posts an encrypted command frame to
  `/api/rooms/{room_id}/command`; the Relay validates room/correlation metadata,
  forwards the opaque frame to the PC WebSocket, receives a correlated encrypted
  response, and returns it without seeing plaintext.
- Good: when the PC outbound socket closes, all device sockets in that room
  observe room teardown and reconnect instead of staying falsely online.
- Base: `/health` and `/api/info` can be tested without opening a public
  listener and report active room, connection, pending request, protocol,
  feature, traffic-quota, and limit metadata.
- Bad: the Relay server imports `crates/remote`, calls `RelaySession::open_json`,
  logs ciphertext/nonce values, inspects `RemoteAuthProof`, or treats a room id
  as business authorization.

### 6. Tests Required

- Health/info route tests for protocol, counts, `RelayServerFeatures`, traffic
  quotas, and configured limits.
- WebSocket room registration and duplicate active room rejection tests.
- Room teardown test proving unregistering the exact PC connection notifies all
  registered device sockets, while unregistering a stale connection id leaves a
  replacement room intact.
- HTTP pair bridge test proving `Hello` reaches the PC WebSocket and a
  correlated `Ready` response completes the HTTP request.
- HTTP command bridge test proving opaque `RelayEncryptedFrame` forwarding and
  correlated encrypted response return.
- Push registration and dispatch auth/bounds tests.
- Missing room, room mismatch, missing correlation, bridge timeout, body limit,
  WebSocket frame limit, pending limit, rate limit, heartbeat, and stale room
  cleanup tests.
- Zero-knowledge regression proving forwarded command JSON and structured
  errors do not contain business payload plaintext.
- Violation and feedback policy:
  `room_daily_allowance_refusals_are_not_address_violations`,
  `ban_and_daily_allowance_429s_carry_retry_hints`,
  `refused_pc_frames_are_reported_and_counted_at_most_once_per_second`
  (one notice and one violation per connection per second; no notice without
  `sender_feedback_v1`), `queue_overflow_never_charges_the_receiver_address`,
  and `interval_gate_lets_one_event_through_per_interval`.

### 7. Wrong vs Correct

#### Wrong

```text
apps/relay-server
  -> accepts RelayEncryptedFrame
  -> calls RelaySession::open_json
  -> parses RemoteRequestEnvelope
  -> rejects read-only device mutation
  -> keeps device sockets open after the PC room disappears
```

This moves E2EE decryption and business authorization into an untrusted Relay
server and creates a second remote permission path.

#### Correct

```text
apps/relay-server
  -> accepts RelayEncryptedFrame
  -> validates room id, kind, correlation id, size, limits, and TTL
  -> wraps as RelayBridgeMessage
  -> forwards to PC WebSocket
  -> returns correlated encrypted PC response
  -> removes the room on PC disconnect and closes its device sockets

PC Relay client
  -> decrypts with RelaySession::open_json
  -> dispatches RemoteRequestEnvelope / v2 frame through crates/remote auth/permissions
```

The Relay server remains a room/correlation bridge. The PC remains the only
business runtime.

## Scenario: PC Relay Client and Dispatcher Bridge

### 1. Scope / Trigger

- Trigger: changing the PC outbound Relay WebSocket client, shared
  `RelayBridgeMessage` handling, `RemoteDispatcher`, heartbeat/reconnect logic,
  or Relay pairing claim envelopes.

### 2. Signatures

Shared bridge DTO:

```text
RelayBridgeMessage {
  correlation_id: CorrelationId,
  room_id: RelayRoomId,
  message: RelayControlMessage
}
```

Remote dispatcher API:

```text
RemoteDispatcher::new(config) -> RemoteDispatcher
RemoteDispatcher::with_agent_manager(config, agent_manager) -> RemoteDispatcher
RemoteDispatcher::with_agent_and_workbench(config, agent_manager, workbench)
  -> RemoteDispatcher
RemoteDispatcher::dispatch(RemoteRequestEnvelope) -> RemoteResponseEnvelope
RemoteDispatcher::health() -> RemoteHealthStatus
RemoteDispatcher::info() -> RemoteServiceInfo
build_router_with_dispatcher(RemoteDispatcher) -> RemoteRouter
```

PC Relay client settings/status shape (persisted via `~/.vibex/remote-access.json`
under `RemoteConnectivityController`; see [LAN Pairing and Publication Controller](./remote-pairing.md)):

```text
RelayClientSettings {
  enabled,
  relay_url,
  room_id,
  pc_peer_id,
  heartbeat_interval_ms,
  reconnect_initial_ms,
  reconnect_max_ms
}

RelayClientStatus {
  state = disabled | disconnected | connecting | connected | retrying |
    degraded | error,
  room_id,
  pc_peer_id,
  relay_url,
  connected_at_ms,
  last_heartbeat_ack_ms,
  reconnect_attempt,
  next_retry_at_ms,
  last_error_code,
  last_error
}
```

### 3. Contracts

- `RelayBridgeMessage` lives in `crates/core` and is the single JSON contract
  shared by `apps/relay-server` and the PC Relay client. The server must not
  keep a private divergent bridge shape.
- `RemoteDispatcher` is the only in-process way to execute a
  `RemoteRequestEnvelope` outside Axum routes. HTTP routes, WebSocket frames,
  and Relay-decrypted commands must call the same dispatcher so request id,
  correlation id, capability, auth, permission, audit, and error behavior stay
  identical.
- The desktop Relay runtime is disabled by default. Starting the Relay client
  must not open a WebSocket when settings remain disabled, and enabled settings
  require a valid `http`, `https`, `ws`, or `wss` Relay URL.
- Durable Relay publication preferences live in `~/.vibex/remote-access.json`
  (`RemoteConnectivitySettingsV1`) managed by `RemoteConnectivityController`.
- The PC client connects to `{relay_url}/ws`, sends
  `RelayControlMessage::Hello` with room id, PC peer id, and PC public key, then
  maintains `RelayHeartbeat` frames and records `RelayHeartbeatAck` timestamps.
- Pair bridge requests are `RelayBridgeMessage` values containing
  `RelayControlMessage::Hello` from the remote peer. The PC validates room and
  protocol, establishes a `RelaySession`, stores the session by
  `RelaySessionId`, and returns a correlated `RelayControlMessage::Ready`.
- A remote pairing claim is encrypted as `RelayFrameKind::PairRequest`. The PC
  returns `RelayFrameKind::PairResponse` whose decrypted business payload is a
  `RemoteRpcResponseV2` result envelope, not a raw device grant. Its
  `request_id` equals the offer id, its `correlation_id` equals the bridge/frame
  correlation, and it contains exactly one of `payload` or `error`.
- Command bridge requests are `RelayBridgeMessage` values containing
  `RelayControlMessage::Encrypted` with `kind = command`. The PC opens the
  frame with `RelaySession::open_json`, parses the plaintext
  `business_payload_json` as `RemoteRequestEnvelope`, dispatches through
  `RemoteDispatcher`, encrypts the resulting `RemoteResponseEnvelope` as
  `kind = response`, and returns it in a correlated `RelayBridgeMessage`.
- Relay E2EE success never creates `RemoteAuthContext`. Business authorization
  still comes from the `RemoteAuthProof` embedded in typed remote request
  payloads (or v2 hello identity proof) and checked by `RemoteTrustService`.
- A Relay refusal at one of its limits is not a dropped link. The PC client
  classifies it with `RelayError::refusal`, both when the WebSocket upgrade is
  refused and when an `Error` frame arrives after the upgrade (a room over its
  daily allowance is refused at hello, after a successful 101). Older Relays
  also count every refused room hello as a violation charged to the
  desktop's address, so fast retries are what turn one limit hit into an
  address ban. The wait is the body's `retryAfterMs` (else the time to
  `bannedUntilMs`) when sent, then `Retry-After`, then the defaults below,
  capped at 24 h:
  - `NetworkBlocked` (429 `rate_limit`, "client address is temporarily
    banned…"): the Relay's hint when sent, otherwise 10 min, then ×6 per
    repeat, capped at 1 h. Attempts against a banned address cost no
    violation, so the cap keeps the desktop from staying offline long after a
    short ban lifts. Status: `retrying` with `last_error_code =
    relay_network_blocked`.
  - `DailyAllowanceExhausted` (`bandwidth_limit`, room or address daily
    traffic): the Relay's hint when sent, otherwise wait until 00:00 UTC.
    Status code
    `relay_daily_allowance_exhausted`.
  - `Limited` (other rate, bandwidth, queue or connection limits): ordinary
    backoff, but never sooner than 60 s, and never the 1 s reconnect a link
    that had heartbeated gets.
  - Every wait gets up to 20 % jitter, applied before the status message is
    written so the wait it names matches `next_retry_at_ms`. A connection
    that heartbeats resets the ban escalation, whether it then disconnects or
    ends in a refusal. `traffic_limit_exceeded` stays fatal, as before.
  - `RemoteConnectivityController` reports the two refusal codes as the Relay
    method's `error_code`. The desktop shows "Blocked by the Relay" / "Daily
    limit reached", and `wait_for_relay_connected` returns the code at once
    instead of timing out.
- The PC registration `Hello` advertises `sender_feedback_v1`. The Relay's
  refused-frame notice arrives as a peer `Error` from the device
  (`queue_limit` / `bandwidth_limit` / `rate_limit`). The refused frame was
  dropped, and the device opens encrypted frames strictly in counter order,
  so that session can carry no further frame and will never acknowledge the
  lost one. The desktop therefore ends every session it holds with that
  peer and sends the device a plaintext peer `Error`
  (`relay_frame_out_of_order`, retryable); the device ends its side on any
  `Error` and reconnects with a fresh session, counter space and flow
  window, and catches up. A `bandwidth_limit` notice also holds the shared
  bucket (below) for its `retry_after_ms` (1 s when absent, clamped to
  100 ms–60 s, the Relay's own cap), because the room and address budgets
  it counts are shared by every peer.
- Binary payloads (`relay_binary_v1`). A device that opens binary plaintexts
  advertises `relay_binary_v1` in its Relay hello; the desktop then seals the
  terminal output and file chunks it sends that device as raw
  bytes (`RelaySession::seal_binary`), and as the base64url envelope to any
  other device. The desktop advertises `relay_binary_v1` in the Relay
  session's `ServerInfo` (never on Direct); a device sends its own binary
  frames (uploads, terminal input, phone screen frames) raw only to a desktop
  that did. The desktop
  opens both forms from any device. The frame still crosses the Relay as a
  JSON text frame (the Relay routes nothing else), so the one base64 of the
  ciphertext remains. Each binary frame is still one sealed frame: the
  pacer's frame budgets are unchanged, its estimate (lane thresholds,
  intake) drops the base64url step for such a peer, and the window and the
  buckets charge the exact sealed size as before.
- Compressibility (`RelayRemoteOutbound::Json { message, compressible }`).
  The gateway marks every JSON frame it hands a Relay session with the rule a
  Direct socket uses for `frame_deflate_v1`: events, and control answers
  other than `ServerInfo`, are compressible; an RPC answer is compressible
  only when its request is read-only and outside device management
  (`rpc_response_compressible`); device RPC requests never are. The desktop
  seals with `seal_json_with` and that mark, so `plaintext_deflate_v1` no
  longer compresses the secret-bearing answers (provider credential and
  profile secret reads, operator token issue, rotate and reveal, pairing
  offers and claims, LAN pairing status) or the device's own `ServerInfo`.
  The rule is conservative: every answer to a request that is not provably
  read-only (`ExportSessionCloneBundle` among them) is now sealed
  uncompressed. Binary frames carry no credential and are deflated as
  before.
- Live event batching (`event_batch_v1`). When a device's Remote hello
  advertised `event_batch_v1` (the gateway's `GatewaySubscriptions` records
  it, and the desktop reads it once the hello is accepted), the paced writer
  seals the events next to each other at the head of a peer's event lane
  (lanes 3 and 5) as one `event_batch` frame: up to
  `REMOTE_EVENT_BATCH_MAX_EVENTS` (64) events and
  `REMOTE_EVENT_BATCH_MAX_BYTES` (256 KiB) of their estimated sealed size,
  stopping at the first frame that is not an event (a `ResyncRequired`
  notice, say), so nothing is reordered. The pacer weighs the batch as a
  whole (`peek_next`), so the window and the buckets see its size, and a
  batch is one sealed frame against the 64-frame window and the Relay's
  128-frame queue. A lone event at the head of an event lane waits up to
  `REMOTE_EVENT_BATCH_WINDOW_MS` (25 ms) from when it was queued for others
  to join it (`PeerPacing::hold_until`), unless its batch is already full or
  something that is not an event is queued behind it. Only the event lanes
  wait, and only when nothing more urgent is queued for that peer: control
  frames and interactive answers never wait for a batch, and a background
  answer queued behind a waiting event waits at most that long. Collapsing
  works on single events as before; a batch is formed only when frames
  leave. A batch is compressible only if every event in it is. Any other
  device gets one frame per event.
- Chunked answers (`chunked_response_v1`, see `remote-mobile-transport.md`).
  The gateway chunks a long answer for a device that advertised it before it
  reaches the writer; every chunk is queued in the lane of its request (the
  request is forgotten with the last chunk), keeps the answer's
  compressibility, and is at most about 1 MiB of plaintext, so no answer
  comes near the Relay's 3 MiB frame limit.
- **Relay writer pacing** (`crates/desktop-runtime/src/relay_pacer.rs`). The
  Relay gives a sender no backpressure: a frame it cannot queue or afford is
  dropped and charged to the desktop's address, and a dropped encrypted frame
  also breaks the device's strict counter order. Every encrypted frame for a
  Relay peer therefore waits unsealed in that peer's lanes and is sealed only
  when three gates let it go, so frame counters always leave in order:
  - *Token bucket* from `/api/info.limits` (read at each connect, with
    `phoneLivePreview`): rate = 0.75 × min(`sustainedBytesPerSecPerRoom`,
    `sustainedBytesPerSecPerIp`), burst = 0.5 × min(`burstBytesPerRoom`,
    `burstBytesPerIp`, `maxQueueBytesPerConnection`). Official Relay:
    384 KiB/s and 3 MiB. Not advertised (older or self-hosted Relay, or
    `/api/info` unreachable): 256 KiB/s and 2 MiB (never deeper than half the
    advertised queue). Zero means "not configured". One bucket is shared by
    every Relay connection in the process that reaches the same Relay URL,
    because the room and address limits count all of them. Heartbeats, pongs
    and plaintext replies are charged to it but never wait, and neither do
    lane-1 (control) frames. A frame larger than the bucket goes when the
    bucket is full and leaves a debt.
  - *Flow window* per peer that advertised `flow_ack_v1` in its Relay hello:
    unacknowledged bytes ≤ 0.5 × `maxQueueBytesPerConnection` (3 MiB
    official, 2 MiB when unknown) and unacknowledged frames ≤ 64 (half the
    Relay's 128-frame queue). A frame larger than the window goes alone.
    `RemoteControlMessageV2::FlowAck { receivedCounter }` releases every frame
    up to that Relay frame counter; it is consumed by the writer and never
    reaches the gateway. Lane-1 (control) frames count toward the window but
    never wait for it, so a pong or `Close` always goes out. A window that
    stays full for 60 s with nothing acknowledged (a frame lost without a
    notice, as an older Relay drops silently) resets the peer's sessions the
    same way a refusal notice does; the writer wakes at that deadline rather
    than waiting without end. A peer that did not advertise `flow_ack_v1`
    has no window and gets its own bucket at 0.5× the shared rate and depth.
  - *Priority lanes* per peer: (1) control (pong, close, subscribe/attach
    answers), (2) responses to requests whose `RemoteRpcRequestV2::is_priority`
    was true (and the desktop's device RPC requests, and unrecorded
    responses), (3) live events (`agent_session`, `runtime`,
    `agent_notification`, other non-invalidation channels) and
    `ResyncRequired`, (4) other RPC responses and binary streams, (5)
    projection invalidations (`sidebar`, `file`, `git`, `provider`, `device`,
    `scheduled`, `automation`). The most urgent lane goes first; peers on the
    same lane take turns.
  - Under pressure nothing is dropped without the device being told. Past
    256 frames or 2 MiB (above `REMOTE_REPLAY_MAX_ITEMS`, 128, so a whole
    event replay never trips it; a compile-time assertion next to
    `LIVE_COLLAPSE_FRAMES` keeps it above), lane 3 collapses in one linear pass:
    `agent_session` events into one marker event per session (channel
    `agent_session`, the outer `sequence` of the last event it replaces,
    payload `{"relayBehind": RemoteRelayBehindV1 { sessionId, afterSequence,
    skippedEvents }}`); `ResyncRequired` to the latest per domain;
    `agent_notification` to the newest 16; any other channel (`runtime`,
    `terminal`, ...) to its latest event, without payload when it stands for
    more than one (a payload-less live event reads as a lag on that domain,
    which the device answers by refetching it). If the markers alone would
    still be over half the threshold, they fold into one marker naming no
    session (a full timeline refetch). The device's cursor sees each gap and
    does what it does on any gap (`Lagged`, refetch); a marker's payload only
    names the session and where to catch up from. Past 32 frames or
    256 KiB, lane 5 collapses each run of events on one channel to its
    latest, without payload when it stands for more than one; `sidebar`
    keeps the latest catalogue revision with `overflow: true`; a `device`
    rename (`RemoteRuntimeRenamed` / `RemoteDeviceRenamed`) is kept with its
    payload and ends the run before it, so no gap lands on it (only if the
    lane is still over half its threshold are renames folded too). Each lane
    collapses next only once it is twice what its last collapse left (and
    never below its threshold), so collapsing is amortised constant work per
    event. Control and responses never collapse.
  - Bulk traffic has its own channel: the gateway sends a Relay session's
    background RPC responses (requests that are not `is_priority`) and
    binary streams on the channel the desktop set with
    `RelayAttachmentTasks::set_bulk_outbound`. The desktop's forwarder
    always reads the session outbound (interactive responses, events,
    keepalives, `Close`), and reads the bulk channel only while the peer's
    queued bulk frames weigh under 4 MiB, counting each one before handing
    it on. Past that, the bulk producers wait on their channel (a background
    RPC keeps its pending slot meanwhile); nothing urgent ever waits behind
    bulk traffic.
- Client transports map the same refusals to `relay_network_blocked` /
  `relay_daily_allowance_exhausted`, and every other limit to "the Relay
  rejected the connection at one of its limits". The copy never says
  "self-hosted": the official Relay sends the same codes. `RelayE2eeTransport::reconnect`
  and `AutoRemoteTransport::reselect_with_backoff` short-circuit immediately on
  Relay limit, ban, daily-allowance, and global traffic-limit refusals (and
  `AutoRemoteTransport` skips background reselection after a Relay refusal
  disconnect), leaving retry timing to the caller's long backoff policy.

### 4. Validation & Error Matrix

- Disabled settings + Relay client start -> status remains `disabled`, no
  WebSocket connection.
- Enabled settings without Relay URL -> validation error `relay_url_required`.
- Relay URL with unsupported scheme -> validation error `relay_url_invalid`.
- Zero heartbeat/reconnect duration -> validation error for the specific Relay
  duration setting.
- Reconnect initial delay greater than max delay ->
  `relay_reconnect_range_invalid`.
- Bridge room mismatch -> `RelayErrorCode::InvalidRoom`.
- Pair request with wrong protocol or wrong room ->
  `RelayErrorCode::UnsupportedProtocol`.
- Pair response that is not encrypted `PairResponse`, is not a valid
  `RemoteRpcResponseV2`, has mismatched request/correlation identity, or has an
  invalid payload/error combination -> `relay_pairing_response_invalid` or
  `remote_pairing_claim_response_invalid`; never accept a raw grant.
- Unknown Relay session for command -> `RelayErrorCode::InvalidFrame`.
- Decrypt, replay, or out-of-order failure -> corresponding Relay crypto error
  mapped from `RelaySession::open_json`.
- Decrypted payload that is not `RemoteRequestEnvelope` ->
  `RelayErrorCode::InvalidFrame`.
- Revoked, unknown, invalid-token, or under-permissioned device after decrypt ->
  encrypted `RemoteResponseEnvelope::error` from `RemoteDispatcher`, not a
  Relay-layer auth decision.

### 5. Good / Base / Bad Cases

- Good: a phone completes Relay E2EE pairing, sends an encrypted
  `RemoteAgentRequest::ListSessions` with a valid `RemoteAuthProof`, and receives
  an encrypted `RemoteResponseEnvelope::ok` produced by the same dispatcher as
  direct HTTP remote mode.
- Good: Relay offer claim success and failure both use the same typed v2 result
  envelope shape, so transport errors cannot be confused with business claim
  errors.
- Base: desktop Relay settings report disabled status until explicitly enabled,
  so direct LAN/native mobile mode remains unaffected.
- Bad: the PC Relay client parses a command payload and directly calls Agent,
  file, Git, terminal, or Provider services without using `RemoteDispatcher`.
  This creates a second auth/permission/audit path and violates the one business
  protocol rule.

### 6. Tests Required

- Core serde/binding test for `RelayBridgeMessage` preserving correlation id,
  room id, and inner `RelayControlMessage`.
- Relay server tests proving the shared bridge DTO keeps existing HTTP-to-PC
  WebSocket correlation behavior.
- Remote dispatcher parity test proving the same `RemoteRequestEnvelope` returns
  matching request id, correlation id, status, and payload through HTTP and
  in-process dispatch.
- Desktop runtime tests for disabled-by-default settings/status and starting
  disabled settings remaining disconnected.
- Desktop Relay pair/command test proving a mobile `RelaySession` can pair with
  the PC, encrypt a remote command, and decrypt a response generated by
  `RemoteDispatcher`.
- GPUI Relay pairing tests must decrypt `PairResponse`, validate the
  `RemoteRpcResponseV2` request/correlation ids and payload/error exclusivity,
  and reject a raw grant or mismatched result envelope.
- Revoked-device Relay test proving decryption succeeds but business dispatch
  returns encrypted `remote_device_revoked` without a Relay auth bypass.
- Refusal tests: `relay_ban_backs_off_for_the_ban_window_then_reconnects`
  (ban → long wait + `relay_network_blocked` status → reconnects once the ban
  lifts), `relay_daily_allowance_refusal_waits_for_the_reset`,
  `refusal_backoff_escalates_like_the_relay_but_stays_bounded`,
  `refusal_after_a_healthy_connection_resets_ban_strikes`,
  `refusal_message_names_the_jittered_delay`,
  `relay_refusals_are_classified_for_retry` (core), and
  `relay_limit_errors_name_the_relay_and_recognise_bans` (client).
- Refusal hint tests: `relay_error_retry_hints_round_trip_and_stay_optional`
  (core), `refusal_body_hints_are_read_and_bounded`,
  `relay_ban_body_hint_sets_the_wait`,
  `relay_ban_past_body_hint_falls_back_to_retry_after`, and
  `relay_hello_refusal_hint_sets_the_wait_and_hello_asks_for_feedback`.
- Pacer tests (`relay_pacer`): `pacing_comes_from_the_relay_limits_with_conservative_fallbacks`,
  `bucket_holds_the_rate_and_lets_an_oversized_frame_go_alone`,
  `window_blocks_at_its_byte_and_frame_limits_and_resumes_on_ack`,
  `control_frames_never_wait_for_the_window_or_a_bucket`,
  `a_window_full_with_nothing_acknowledged_stalls`,
  `a_bandwidth_notice_holds_the_shared_bucket`,
  `a_peer_without_acknowledgements_runs_at_half_rate`,
  `lanes_release_control_then_interactive_then_live_then_background`,
  `background_invalidations_collapse_to_one_per_channel`,
  `background_collapse_keeps_device_rename_payloads`,
  `live_events_collapse_into_per_session_behind_markers`,
  `a_live_flood_on_any_channel_stays_bounded_and_collapses_in_linear_time`,
  `live_events_for_too_many_sessions_fold_into_one_domain_marker`,
  `intake_waits_while_bulk_frames_back_up`,
  `queued_events_leave_in_batches_only_for_a_device_that_reads_them`,
  `a_lone_event_waits_for_company_at_most_the_batch_window`,
  `answer_chunks_share_their_request_lane`, and
  `a_slow_device_never_overflows_the_relay_queue` (a minute of simulated
  traffic at the official limits: no queue or bandwidth violation).
- Writer tests (`relay`): `paced_writer_never_overflows_a_slow_devices_relay_queue`
  (the real writer loop against a stand-in Relay enforcing a per-device queue
  in front of a slow, acknowledging device: no refused frame, every frame in
  order), `handle_pair_sends_raw_binary_only_to_peers_that_advertise_it`
  (negotiation, about three quarters of the base64url size, and the pacer
  estimate following the encoding),
  `without_acknowledgements_a_slower_device_can_still_overflow`
  (the same device without `flow_ack_v1`),
  `sender_feedback_resets_only_the_refused_peers_session`,
  `only_frames_marked_compressible_are_deflated_for_the_relay`,
  `a_frame_with_both_a_json_message_and_raw_bytes_is_refused`, and
  `bulk_backlog_never_holds_back_the_session_outbound`. Gateway:
  `relay_frames_carry_the_direct_compression_rule`,
  `relay_answers_keep_their_compressibility_and_chunk_when_long`,
  `relay_rpc_executes_asynchronously_without_blocking_device_rpc_and_enforces_slots`
  (with a bulk outbound set, background responses go there and interactive
  ones stay on the session outbound).

### 7. Wrong vs Correct

#### Wrong

```text
PC Relay client
  -> RelaySession::open_json(command_frame)
  -> inspect operation = agent_session
  -> call AgentManager::list_sessions directly
  -> synthesize a JSON response
  -> return a raw device grant for PairResponse
```

This duplicates the remote business API and can skip device revocation,
permission audit, request id propagation, and future operation-level checks.

#### Correct

```text
PC Relay client
  -> decrypt PairRequest and claim the one-time offer
  -> wrap claim payload/error in RemoteRpcResponseV2
  -> seal the result as correlated PairResponse
  -> RelaySession::open_json(command_frame)
  -> serde_json::from_value::<RemoteRequestEnvelope>(business_payload_json)
  -> RemoteDispatcher::dispatch(request)
  -> RelaySession::seal_json(kind = response, RemoteResponseEnvelope)
```

Relay transport handles encrypted delivery only. `RemoteDispatcher` remains the
single business execution boundary for direct HTTP, direct WebSocket, and Relay
commands.

## Scenario: Relay Deployment Docs and NAT Smoke

### 1. Scope / Trigger

- Trigger: changing self-hosted Relay deployment assets (`deploy/relay/`), local
  Relay smoke automation (`scripts/smoke-relay-local.mjs`), or the NAT-style
  mobile verification checklist (`docs/smoke/relay-nat.md`).
- Relay is always transport-only and never permits Relay-side payload decryption
  or product-asset hosting.

### 2. Signatures

Deployment assets:

```text
deploy/relay/Dockerfile
deploy/relay/docker-compose.yml
deploy/relay/Caddyfile
deploy/relay/README.md
docs/smoke/relay-nat.md
scripts/smoke-relay-local.mjs
pnpm smoke:relay:local
```

Runtime checks:

```text
GET /health -> RelayHealthStatus
GET /api/info -> RelayServerInfo

RelayServerInfo.features.pcWebsocket = true
RelayServerInfo.features.deviceWebsocket = true
RelayServerInfo.features.websocketFrames = true
RelayServerInfo.features.httpPairBridge = true
RelayServerInfo.features.httpCommandBridge = true
RelayServerInfo.features has no staticRoomAssets field
RelayServerInfo has no webBuild field
```

Transport-only local smoke env vars:

```text
VIBEX_RELAY_BIND_ADDR
RELAY_PORT
```

### 3. Contracts

- `pnpm smoke:relay:local` builds and runs only `vibex-relay-server`. Root,
  asset-like, and extensionless navigation paths return 404; `/api/info`
  exposes no static-asset or Web-build capability.
- Release containers must not package the mobile runtime, generated mobile
  projects, provider home configs, local databases, auth tokens, pairing codes,
  or private keys.
- `apps/relay-server` source must compile with the Docker builder Rust version
  and the workspace `rust-version`; do not use newer Rust syntax there unless
  both the workspace and Dockerfile are updated together.
- Container deployments should use `VIBEX_RELAY_BIND_ADDR=0.0.0.0:9700`.
  `RELAY_PORT` remains a local shorthand that binds to `127.0.0.1:{port}` when
  `VIBEX_RELAY_BIND_ADDR` is unset.
- Compose publishes `127.0.0.1:9700` by default for local testing; operators
  must opt into broader host binding or HTTPS reverse proxy exposure.
- Caddy proxies `/health`, `/api/*`, and `/ws`. The PC Relay client and mobile
  v2 WebSocket transport use `/ws`; mobile HTTP bridge calls use `/api/info`,
  `/api/rooms/{room_id}/pair`, and `/api/rooms/{room_id}/command`.
- `/api/info` is the source for Relay bridge feature/limit checks. It is not PC
  business capability info and must not enable Agent/Git/terminal/Provider UI
  without an encrypted PC remote handshake.
- Relay limits are loaded from the documented `VIBEX_RELAY_*` environment
  variables, validated before bind, and surfaced as effective values by
  `/api/info`.
- NAT smoke evidence may capture Relay URL host, room id, connection state,
  active room/connection counts, feature flags, limits, structured error codes,
  screenshots, and reconnect notes.
- NAT smoke evidence must not capture auth tokens, pairing codes, private keys,
  decrypted payloads, raw ciphertext, nonce values, prompt bodies, file paths,
  terminal content, Git diffs, Provider setting details, or provider secrets.
- Zero-knowledge smoke checks use a disposable non-secret marker only to search
  Relay logs locally. The marker must be absent from Relay logs and should not
  be pasted into captured evidence.

### 4. Validation & Error Matrix

- Local Relay binary cannot start -> `pnpm smoke:relay:local` fails before
  health/info assertions.
- `/health` unreachable -> local smoke failure or deployment health failure.
- `/api/info` missing pair/command/WebSocket bridge features -> Relay mode is
  unsupported for NAT smoke.
- Relay `/api/info` reports a static-asset or Web-build field, or `/` returns
  HTML -> product-boundary regression.
- Public URL serves `/api/info` but not `/ws` -> Caddy/reverse-proxy
  misconfiguration; PC cannot maintain the outbound room connection.
- `activeRooms` stays `0` after PC Relay start -> PC settings, public URL, room
  id, firewall, TLS, or WebSocket proxy problem.
- Mobile connects to Relay but not PC capabilities -> encrypted pair,
  remote handshake, device auth proof, revocation, or permission problem; do
  not treat Relay `/api/info` as PC service info.
- Relay logs contain the disposable business marker or sensitive payload fields
  -> zero-knowledge regression.

### 5. Good / Base / Bad Cases

- Good: an operator deploys `vibex-relay-server` behind Caddy, the PC connects
  outbound to `/ws`, the installed mobile app pairs through
  `/api/rooms/{room_id}/pair`, exchanges encrypted traffic through `/ws` or
  `/api/rooms/{room_id}/command`, and reconnect catch-up restores missed PC
  timeline state without Relay plaintext logs.
- Base: `pnpm smoke:relay:local` starts a local Relay, validates `/health`,
  validates `/api/info` bridge features and limits, and exits without requiring
  DNS, TLS, a PC desktop runtime, or a phone.
- Bad: deployment docs ask users to paste auth tokens into launch URLs, expose
  `9700` publicly without HTTPS guidance, use Relay room ids as authorization
  secrets, or add Relay log collection that stores decrypted business payloads.

### 6. Tests Required

- `pnpm smoke:relay:local`.
- `cargo check -p vibex-relay-server --all-targets`.
- `cargo test -p vibex-relay-server`.
- Run core protocol tests when Relay DTO docs or serialized contracts are touched.
- `git diff --check`.
- Full `pnpm check` before wrapping up significant Relay protocol changes unless
  an unrelated environmental blocker is documented.

### 7. Wrong vs Correct

#### Wrong

```text
Relay deployment guide
  -> expose http://server:9700 publicly
  -> put authToken and roomId in a QR URL
  -> collect full Relay request/response bodies for debugging
```

This treats transport metadata as authorization and leaks business/auth
material into deployment artifacts.

#### Correct

```text
Relay deployment guide
  -> expose HTTPS reverse proxy for /api/* and /ws
  -> prefill only Relay URL and room id where needed
  -> keep device proof in the installed mobile app
  -> collect only health/info/status counts and redacted structured errors
```

The Relay remains an opaque transport bridge. The PC remains authoritative for
business auth, permission, audit, and state.

## Relay Server Boundaries

The Relay server may provide:

- `GET /health`
- `GET /api/info`
- `GET /ws` for PC and device room WebSocket connections
- `POST /api/rooms/{room_id}/pair`
- `POST /api/rooms/{room_id}/command`
- `POST /api/push/registrations` and `POST /api/push/dispatch` (opaque push
  forwarding when operator-configured)
- Room TTL, heartbeat, traffic quotas, connection limits, and rate limits

The Relay server must not decrypt business payloads, inspect file paths, inspect
terminal output, inspect Agent messages, or make authorization decisions beyond
room-level transport rules. It must not host product application assets;
non-API product/static routes return 404.
