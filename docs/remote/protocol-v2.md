# Remote Protocol v2

Remote Protocol v2 is the single business protocol for Direct and self-hosted
Relay transports. `crates/core/src/remote_v2.rs` is the wire source of truth;
native clients (desktop, mobile, and TUI) consume those Rust contracts directly.

## Compatibility

- Protocol v2 uses range negotiation and currently selects `2.0`.
- A connection starts with `control/hello` and receives `control/server_info`.
- Unknown client, control, JSON-message, attachment, binary-frame, timeout, close,
  and transport enum values decode as `unknown`. Unknown active messages close
  with a structured protocol reason instead of panicking.
- Existing `0.4` HTTP and `/ws` request/response routes are compatibility
  endpoints. New clients use `/ws/v2`; Direct and Relay wrap the same v2 JSON and
  binary contracts rather than defining separate business APIs.

## JSON And Binary Frames

- JSON `control` frames own hello, ping/pong, subscribe, attach/detach, resync,
  and close state.
- JSON `rpc_request` / `rpc_response` frames preserve request and correlation
  ids. RPC timeout ends only that request, not the socket, and each connection
  has a bounded in-flight RPC limit.
- JSON `event` frames carry a domain generation and monotonic sequence.
- Binary frames begin with `VBX2`, a big-endian JSON-header length, the typed
  header, then raw payload bytes. Terminal bytes are never converted to UTF-8.
- Mutations use a bounded idempotency key. Files additionally use the existing
  content revision/CAS contract. A generation or cursor gap returns
  `resync_required` and points at an authoritative operation.
- Live attachments reauthenticate and authorize their domain before a stream is
  started. Terminal attachments include their workspace scope, and terminal
  input is generation-checked, authorized, and audited without retaining bytes.
- Reverse device RPC (`device_rpc_request` / `device_rpc_response`) and
  client-originated `device_event` messages run over the same Direct and Relay
  v2 transport. A paired client advertises optional capabilities in `hello`
  (such as `android_vscreen.v1`). The server initiates `device_rpc_request`
  with a bounded timeout, binds any companion `phone_screen_frame` binary frame
  to the authenticated `device_id` + `request_id` (preventing cross-device
  spoofing), and fails in-flight requests and emits `phone.device_disconnected`
  if the device drops its last active socket.

## Phone Virtual-Screen RPCs

An Android client that advertises `android_vscreen.v1` answers these
`device_rpc_request` methods. Params and results are snake_case JSON; a failure
carries `{code, message, retryable}` in the RPC error, never a partial result.

- `device.phone.status` — readiness, privilege mode, control state, epoch.
- `device.phone.list_apps` — launcher apps plus work-profile/clone entries, each
  with `user_id`, `profile_label`, and `access_mode` (`allowed` / `read_only` /
  `blocked`).
- `device.phone.launch_app` — `package_name`, `user_id`, `mute_audio`; refuses
  `APP_IN_USE_ON_MAIN` and `APP_BLOCKED`.
- `device.phone.observe` — upright JPEG as a `phone_screen_frame` binary frame
  bound to this `request_id`, plus the numbered accessibility tree.
- `device.phone.act` — `action` plus its params. `require_strong_confirm: true`
  asks the phone for an on-device biometric confirmation the Agent cannot
  satisfy; a refusal is `STRONG_CONFIRM_DENIED`. A task that lands on the user's
  main display reports `opened_elsewhere: true` with the package.
- `device.phone.handoff` — `direction` (`to_user` / `from_user`), `reason`, and
  `move_to_main`. `to_user` fences the Agent and optionally moves the task to
  the main display; `from_user` brings the app back and resumes AI control.
- `device.phone.app_policy_list` / `app_policy_set` / `app_policy_reset` — the
  phone's own per-app access policy, so a Desktop surface can mirror it.
- `device.phone.session_end` — parks or closes the display and restores every
  muted package.
- `device.phone.ocr_status` — `engine_linked`, `model_downloaded`, and the
  sparse-tree threshold. Recognition is an optional plugin; its absence is an
  ordinary answer, not a failure.

`phone.handoff`, `phone.control_state_changed`, and `phone.readiness_changed`
travel back as `device_event`s so both ends converge without polling.

### Live screen stream

A client that advertises `android_vscreen.stream.v1` can ask the phone to push
frames instead of answering one `observe` with one still.

- `device.phone.stream_start` — `fps`, `max_width`, `jpeg_quality`, and
  `skip_unchanged`. Defaults are deliberately modest (5 fps, 480 px, quality 55)
  because a live stream is the one phone feature whose cost grows with how long
  it runs.
- `device.phone.stream_stop` — closes the stream. Safe to call when none is open.

Each frame is a `phone_screen_frame` binary frame whose `stream_id` starts with
`phone-stream-` and which carries **no** `request_id`. That is what tells it
apart from a still: a still is bound to a request, a stream frame is broadcast to
whoever is watching. A frame with neither is rejected.

The desktop only opens a stream while the preview panel is on screen, and the
phone skips a frame whose pixels did not change, so an idle screen costs
nothing. Frames are latest-value at every hop; a consumer that falls behind
drops the oldest picture rather than the sender blocking.

`android_vscreen.ocr.v1` marks a device whose build can merge recognized text
boxes into a sparse accessibility tree. Such nodes carry `source: "ocr"`, and
the observation text says so, because a recognized word is a guess about pixels
rather than a fact the platform stated.

## Session Metadata And History

The `agent_session` list/detail requests accept `timelineLimit: 0` to omit
history previews. The response retains its existing `latestTimeline` page shape
with empty items and no cursors; an omitted preview does not mean the session's
history is empty. Missing limits default to 50, and positive values clamp to
1..=500. Timeline/catch-up operations retain their own pagination rules.

Native Backend clients request metadata without previews and fetch the selected
session's history separately. This prevents the list from accumulating every
session's history into a single oversized WebSocket frame. Older gateways may
return one preview item for a zero limit; clients can ignore it.

## Pairing And Mobile Authentication

- The desktop identity is generated under the runtime home and persisted with
  `0600` permissions on Unix. The current identity/proof primitive uses mature
  X25519, HKDF-SHA256, and HMAC-SHA256 implementations already in the workspace.
- Pairing offers live for 60-120 seconds, are cancelable, and are consumed by a
  conditional update inside the same SQLite transaction that creates the device
  grant. Challenge, grant, nonce, and ticket plaintext are never stored.
- QR/deep-link data uses
  `vibex://open/<transport>#/pair/<base64url-offer>`, where `<transport>` is an
  offered `direct`, `tailnet`, or `self_hosted_relay` route. The mobile host
  parses it locally, removes the fragment before asynchronous work, and passes
  only the transport hint plus offer to Rust for validation.
- A QR contains Direct candidates, an optional user-provided self-hosted Relay,
  the desktop public identity, permission summary, expiry, and one-time
  challenge. It never contains a long-lived grant, provider secret, private key,
  or workspace data.
- WebSocket clients exchange a device grant for a 30-second, single-use
  ticket. The ticket travels in a controlled WebSocket subprotocol and never in
  a URL.
- The hello proof binds the single-use ticket challenge, full hello transcript,
  server identity, session epoch, paired device identity, and client ephemeral
  key. `server_info` returns a server ephemeral key and session-key confirmation.

## Headless Pairing Codes

A headless runtime (`vibex-server`) has no desktop UI to approve SAS pairing,
so it mints an operator-displayed one-time numeric pairing code:

- `RemoteTrustService::create_pairing_code` derives a nine-digit code
  (`NNN-NNN-NNN`) from a UUIDv4 and stores only its SHA-256 hash. Only the
  hash persists, the plaintext never re-appears in logs or Debug output, and
  the default TTL is bounded (`RemoteTrustService::DEFAULT_PAIRING_TTL_MS`).
- A client claims the code at `POST /api/v2/pairing/code/claim` (advertised
  as `pairingCodeClaimPath` in `/api/v2/info`). The code travels only in the
  bounded JSON body — never in a URL — and the endpoint sits behind the same
  per-peer unauthenticated rate limits and auth-failure budget as the
  offer-claim route.
- A claim consumes the code in one shot: reuse, malformed, or expired codes
  return `remote_pairing_code_invalid` / `remote_pairing_code_expired` and
  write a `pairing_code_rejected` audit record. A successful claim returns
  exactly one active device grant with the permission level chosen at code
  creation (`read-only`, `approve-only`, or `full-control`).
- The claim body carries the client's device identity public key; the issued
  device grant binds that key, so the client's private key never crosses the
  wire. Clients pin the `serverIdentityPublicKey` probed from `/api/v2/info`
  before persisting the credential, then speak the standard v2 hello proof.
- A client keeps one device identity and presents it again when it re-pairs, so
  the runtime replaces the grant on the record it already holds for that client
  — same device id, superseded grant, bumped `grantRevision` — instead of
  appending a second device. An unknown key, including a reinstall, still
  creates its own record.
- `vibex-server` prints the code on startup (and can mint more via
  `vibex-server pairing-code`); the native mobile client enters it under
  "Pair with a Cloud Server". Codes are single-use secrets with desktop-code
  semantics: treat them like passwords in transit (HTTPS outside loopback).

## Deployment

- RemoteGateway defaults to disabled and loopback. LAN bind requires explicit
  `Lan` mode plus `TrustedHttpsProxy` policy.
- Recommended private deployment keeps the listener on loopback and publishes it
  through Tailscale Serve or an equivalent controlled HTTPS/WSS reverse proxy.
- A cloud deployment runs `vibex-server` (see `deploy/server/`) with
  `Public` deployment mode. The gateway refuses to bind a Public listener
  without trusted TLS (`trusted_https_proxy` behind an operator proxy, or
  `server_certificate` with PEM files), without an explicit non-loopback
  host allowlist, or with forwarded headers trusted outside a proxy.
- Host and Origin are independently validated. CORS reflects only an accepted
  Origin, supports Private Network Access preflight, and never uses `*`.
- `RemoteGateway` exposes protocol and health endpoints only. It never serves
  the bundled mobile runtime or any browser UI. Workspace file operations retain
  the stricter `WorkspaceFileService` canonicalization and symlink policy.

Example Tailscale deployment (verify syntax against the installed version):

```bash
tailscale serve --bg http://127.0.0.1:1428
tailscale serve status
```

Revoking a device updates durable state and immediately signals every active
connection for that device with `device_revoked`. Revoking is reversible: a
restored device returns to service with the grant it already holds, so a client
that kept its credential reconnects without pairing again, and only a revoked
record can be restored. Deleting a device record revokes an active grant and
disconnects it first, so a live grant is never dropped silently; audit records
are kept and lose only their device link. Which devices are online right now is
read from the Gateway connection registry rather than stored. Runtime shutdown
sends `server_shutdown`, drains the listener, and releases all sockets.

## Runtime And Device Names

The runtime is the authority for the names its clients render, so a rename made
once is what every client of that runtime shows.

- The runtime publishes its own name as `serverDisplayName` in `/api/v2/info`
  and `server_display_name` in `server_info`. It defaults to the machine's device
  name and follows an operator rename; a runtime that predates the field sends
  neither key, and clients then fall back to the route authority. The same name
  is what a LAN pairing advertisement publishes.
- `server_info` also carries `device_display_name`: the name this runtime holds
  for the authenticated client, so a device can show the name an operator set for
  it.
- `device_management` gains `rename_device` (one paired device's display name)
  and `rename_runtime` (the runtime's own name). Both require the
  `mutate_device_management` action, are bounded to
  `REMOTE_DISPLAY_NAME_MAX_CHARS`, reject empty and control-character names, and
  are audited (`device_renamed`, `runtime_renamed`). A device rename leaves the
  grant, its revision, and the device status untouched, so a live device never
  has to pair again.
- Both renames publish a `device` domain event whose payload carries the new
  name — `RemoteRuntimeRenamed` or `RemoteDeviceRenamed`. A connected client
  applies it directly instead of reconnecting or refetching a projection; a
  device rename names its target, and only that device applies it.

