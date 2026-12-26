# Remote LAN Pairing and Publication Controller

This specification covers nearby LAN discovery pairing, zero-configuration
pinned-TLS LAN bootstrap, and the `RemoteConnectivityController` (managed both
locally and remotely via `DeviceBackend` over Remote v2 when `device_connectivity`
is advertised, with headless-safe route merging and anti-self-lockout
confirmation before disabling the active connection's transport) that manages
`remote-access.json`, Tailscale Serve, Direct, Relay, and local network
publication.

Related references:

- [Remote Protocol v2 and Core Transport](./remote-protocol.md)
- [Self-Hosted Relay and E2EE Transport](./remote-relay.md)
- [Native Mobile Transport and Online Notifications](./remote-mobile-transport.md)
- [Remote Protocol v2 Compatibility and Deployment Guide](../../remote/protocol-v2.md)

## Scenario: LAN Discovery Pairing

### 1. Scope / Trigger

- Trigger: changing LAN pairing DTOs, `_vibex._tcp.local.` advertisement or
  native discovery bridges, the Desktop approval window, or mobile nearby-pairing
  claim flow.
- LAN discovery is a short-lived pairing entry over an existing trusted Direct
  HTTPS route. It is not a long-term transport and does not move authoritative
  state out of `DesktopRuntime` / `RemoteGateway`.

### 2. Signatures

```text
GET  /api/v2/pairing/lan
  -> RemoteLanPairingDiscoverySummary
POST /api/v2/pairing/lan/request
  RemoteLanPairingRequest -> RemoteLanPairingRequestAccepted
POST /api/v2/pairing/lan/status
  RemoteLanPairingStatusRequest -> RemoteLanPairingStatusResponse

RemoteGateway::{start_lan_pairing_window,lan_pairing_window_status,
  approve_lan_pairing_request,reject_lan_pairing_request,
  cancel_lan_pairing_window}
RemoteConnectivityController::{start_lan_pairing_window,
  lan_pairing_window_status,approve_lan_pairing_request,
  reject_lan_pairing_request,cancel_lan_pairing_window}
LanPairingSession::{start,poll,claim_approved}
DNS-SD service type = _vibex._tcp.local.
```

### 3. Contracts

- At most one in-memory Desktop LAN window is active. The default product TTL
  is 90 seconds; offer TTL remains bounded by the existing 60-120 second pairing
  contract. Cancel, expiry, successful claim, Gateway stop/restart, Direct route
  loss, or dialog close clears the window and stops advertisement.
- TXT contains exactly `version=1`, `advertisement_id`, `display_name`,
  `protocol_min=2`, `protocol_max=2`, and `pairing=available`. Service instance
  is at most 63 bytes, display name at most 192 bytes, advertisement id 16-128
  bytes, and the bounded TXT representation at most 512 bytes. Offer/window/
  request ids, challenge, request secret, grant, credentials, workspace data,
  and identity fingerprints are forbidden.
- Mobile treats DNS-SD as untrusted addressing. It builds a credential-free,
  path/query/fragment-free exact HTTPS origin from resolved SRV hostname/port,
  disables redirects, performs normal certificate/hostname validation, then
  validates discovery and `/api/v2/info`. Server id/key and v2 protocol must
  match; deployment mode must be `lan`, TLS policy `trusted_https_proxy`, and
  fixed paths must be `/ws/v2`, `/api/v2/pairing/claim`,
  `/api/v2/pairing/lan`, `/api/v2/pairing/lan/request`,
  `/api/v2/pairing/lan/status`, and `/api/v2/ws-ticket`.
- `RemoteLanPairingRequest` binds window id, X25519 device public key, bounded
  display name, client nonce, request secret, and idempotency key. The client
  generates a 32-byte request secret and retains it only in memory. Desktop
  retains only HMAC-SHA256 under a process-random key. A window permits at most
  eight pending requests; a repeated idempotency tuple returns the same request,
  while any changed binding conflicts.
- Both devices derive the six-digit SAS from the length-prefixed transcript:
  LAN schema version, window id, request id, server id, server identity public
  key, device identity public key, and client nonce. Mobile recomputes and
  compares the returned code before waiting. Desktop must show the same code,
  device name, and short public-key fingerprint before explicit approval.
- Status polling is no faster than once per 500ms and puts the request secret in
  the JSON body, never URL/log/Debug. Pending/rejected/expired/claimed status has
  no offer. Only an approved request with matching secret returns the existing
  `RemotePairingOffer`; approving one request rejects every other pending request.
- Mobile validates the approved offer with the shared offer validator and
  requires exactly one `RemotePairingTransport::Direct` candidate whose
  normalized HTTPS origin equals the validated discovery origin. It then uses
  the existing claim endpoint and persists the unchanged
  `MobileCredentialBundle`, including all validated post-pairing routes.
- Android discovery uses `NsdManager` with local-network/Wi-Fi permissions for
  target SDK 35; iOS declares `NSLocalNetworkUsageDescription` and
  `NSBonjourServices = [_vibex._tcp]`. Browsing runs only in the foreground
  pairing flow and stops on selection, cancellation, success, or page exit.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Malformed/oversized service instance, SRV authority, TXT, unknown TXT key, or non-v2 advertisement | `remote_lan_discovery_invalid`; do not contact or list it as trusted. |
| HTTP origin, credentials, path/query/fragment, TLS failure, or redirect | `remote_lan_discovery_invalid` / normal TLS-network error; never downgrade to HTTP. |
| Discovery and `/api/v2/info` identity differ | `remote_lan_server_identity_mismatch`; submit no request. |
| Fixed path, deployment mode, or TLS policy differs | `remote_lan_gateway_policy_invalid`; submit no request. |
| Window absent/expired or reaches eight pending requests | `remote_lan_pairing_window_unavailable` / `remote_lan_pairing_request_limit`. |
| Idempotency binding changes | `remote_lan_pairing_request_conflict`; create no second request. |
| Request secret is malformed or wrong | `remote_lan_pairing_request_unauthorized`; return no enumerable request detail. |
| Poll interval is below 500ms | `remote_lan_pairing_poll_rate_limited`; retain the request. |
| Returned SAS does not match the shared transcript | `remote_lan_pairing_verification_invalid`; stop the flow. |
| Approved offer identity or Direct origin differs | `remote_lan_server_identity_mismatch` / `remote_pairing_entry_route_mismatch`; do not claim. |
| Native local-network permission is denied | `mobile_local_network_permission_denied` UI state; QR and stored routes remain usable. |

### 5. Good / Base / Bad Cases

- Good: mobile lists two same-name advertisements as distinct candidates, the
  user selects one, both devices show the same SAS, Desktop approves it, and the
  existing claim returns a normal mobile credential bundle.
- Base: Desktop has a valid Direct route but no active LAN window, so it emits no
  advertisement and LAN endpoints return window unavailable; QR/Tailnet/Relay
  pairing remains unchanged.
- Bad: trust TXT identity, auto-select the first service, advertise an offer id
  or challenge, store a plaintext request secret on Desktop, approve without
  SAS comparison, return an offer while pending, follow an HTTPS redirect, or
  replace the offer-owned route with an mDNS URL.

### 6. Tests Required

- Core tests freeze DTO JSON, unknown-safe request state, deterministic SAS, and
  redacted `Debug` for secret-bearing request/status/offer values.
- Coordinator tests cover single-window replacement refusal, eight-request
  bound, idempotent retry/conflict, secret hashing/wrong secret, 500ms polling,
  one approval winner, reject, expiry, cancel, and claim cleanup.
- Gateway integration proves discovery/request/status routing, 8KiB request
  body and 16-request concurrency bounds, pending offer absence, approved offer
  presence, and no secret reflection.
- Desktop tests use a fake advertiser/probe to prove mobile-compatible HTTPS
  validation before start and advertisement stop on every terminal lifecycle.
- Remote-client tests cover strict origin normalization, identity/path/policy
  mismatch, SAS recomputation, exact Direct route match, and secret redaction.
- Native mobile tests cover duplicate display names, malicious/oversized TXT,
  permission/discovering/empty/waiting/rejected/expired/success states, and QR
  fallback. Run `pnpm check:mobile-native`; real iOS and Android same-LAN tests
  remain required before release.

### 7. Wrong vs Correct

#### Wrong

```text
TXT: offer_id=<id>, challenge=<secret>, origin=http://192.168.1.2
first discovered service -> auto approve -> save a new LAN transport
GET /status?requestSecret=<secret> -> offer while pending
```

#### Correct

```text
bounded non-secret TXT -> user selects -> exact HTTPS + info validation
request body secret -> shared SAS -> explicit Desktop approval
approved body-secret status -> existing offer validator + exact Direct route
existing claim transaction -> existing MobileCredentialBundle
```

## Scenario: Zero-Configuration LAN Pairing Bootstrap

### 1. Scope / Trigger

- Trigger: changing zero-configuration discovery, the temporary encrypted HTTP
  bootstrap, the pinned-TLS local Gateway, or mobile LAN credential persistence.
- The UI entry remains separate from Direct/Tailnet/Relay publication. The
  resulting local HTTPS/WSS route is independently usable and must never require
  Tailnet, a user-managed Direct proxy, or self-hosted Relay.

### 2. Signatures

```text
POST /api/v2/pairing/lan-zero/hello
  RemoteZeroConfigLanPairingHello
    -> RemoteZeroConfigLanPairingHelloAccepted
POST /api/v2/pairing/lan-zero/{request,status,claim}
  RelayEncryptedFrame -> RelayEncryptedFrame

RemoteGateway::{start_zero_config_lan_pairing,
  start_local_lan_gateway,stop_local_lan_gateway,local_lan_gateway_info,
  zero_config_lan_pairing_window_status,
  approve_zero_config_lan_pairing_request,
  reject_zero_config_lan_pairing_request,
  cancel_zero_config_lan_pairing}
RemoteConnectivityController mirrors the same lifecycle.
ZeroConfigLanPairingSession::{start,poll,claim_approved}
RemoteZeroConfigLanPairingHelloAccepted {
  lan_gateway_port, lan_gateway_tls_certificate, ...
}
MobileRemoteRouteBundle {
  local_network?: { url, tls_certificate_der }, direct_candidates, relay
}
DNS-SD service type = _vibex._tcp.local.; TXT mode = zero_config
```

### 3. Contracts

- Desktop starts a separate pinned-TLS Gateway on `0.0.0.0:1429` before opening
  the temporary `0.0.0.0:0` HTTP bootstrap. The bootstrap serves only the four
  `lan-zero` endpoints and stops after claim/cancel/expiry; the TLS Gateway serves
  the normal typed `RemoteGateway` router and remains available for paired devices.
- `remote-access.json.localNetworkEnabled` is backward-compatible and independent
  of the three publication methods. Starting zero-config pairing persists it;
  startup reconciliation restores it; global disable clears it and stops both
  bootstrap advertisement and TLS listener. Route reconfiguration must restore
  the local listener after a normal Gateway stop/restart.
- The local certificate/key are deterministically derived from the long-term
  Desktop X25519 private identity with HKDF-SHA256 domain
  `vibex.remote.local-lan-tls.v1`, then encoded as an Ed25519 PKCS#8 key and a
  self-signed certificate for `vibex-lan.local`. A Desktop identity therefore
  yields the same certificate across listener and process restarts without a
  second secret file.
- Zero-config pairing requires the local TLS Gateway, not another published
  route. The encrypted offer includes exactly one Direct placeholder origin
  `https://vibex-lan.local:<lan_gateway_port>` plus any optional existing routes.
  Mobile must never resolve or persist that placeholder.
- TXT is bounded to 512 bytes and contains exactly `version=1`,
  `mode=zero_config`, advertisement/display fields, v2 protocol bounds,
  `pairing=available`, server id, and the Desktop X25519 public identity.
  Treat the advertised identity as an untrusted key-agreement input, not a
  trust root. Offer/window/request ids, challenge, request secret, grant, and
  private keys remain forbidden.
- Desktop emits canonical TXT key spelling. Native DNS-SD bridges normalize
  keys case-insensitively at the Rust event boundary, accept standard
  non-secret `txtvers=1` metadata when a platform supplies it, and reject
  duplicate keys after normalization. A bridge that omits `mode` is accepted as
  zero-config only when both zero-config identity keys are present and the
  remaining key set is exact; desktop advertisements always include
  `mode=zero_config`.
- Both zero-config listeners are currently IPv4-only because Desktop binds
  `0.0.0.0`. Native resolvers must pass a resolved numeric address to Rust
  instead of the advertised `.local`/mDNS hostname and prefer IPv4 when the
  platform returns multiple addresses; Rust must not perform a second mDNS
  lookup for the pairing listener. Android scans
  `NsdServiceInfo.getHostAddresses()` where available and iOS searches for an
  `AF_INET` service address before falling back to another numeric family. Rust
  revalidates loopback/private/link-local IPv4 for zero-config while Direct HTTPS
  retains its existing numeric IPv6 support. If zero-config resolution supplies
  only IPv6, discard that candidate and keep browsing; do not claim zero-config
  IPv6 support until both Desktop listeners are dual-stack.
- A malformed, stale, or incompatible candidate is local to that candidate:
  discard it and continue browsing. Only the native discovery service's own
  permission or browsing failure terminates the active discovery flow. One
  untrusted LAN advertisement must never suppress later valid candidates.
- Mobile constructs one credential-free exact `http` origin from a resolved
  loopback/private/link-local numeric IPv4 DNS-SD address, bypasses all proxies,
  disables redirects, and uses it only for bootstrap. It constructs the durable
  route by replacing only scheme and port with
  `https://<same-numeric-address>:<lan_gateway_port>`.
- Hello carries a fresh mobile peer id, ephemeral X25519 public key, and
  16-256 byte nonce. Public keys use unpadded base64url on this wire. Both peers
  convert the key bytes to the Relay library's standard-base64 representation
  before `RelaySession::establish_with_suite`, so the DirectionalV2 KDF sees an
  identical canonical string on both ends. The length-prefixed KDF context binds
  the hello nonce, LAN Gateway port, and full base64url certificate DER; changing
  any route field makes subsequent encrypted frames fail authentication.
- Mobile validates a nonzero port and bounded valid DER certificate, confirms the
  encrypted offer contains exactly the placeholder for that port, then stores the
  numeric route and certificate in `MobileRemoteRouteBundle.localNetwork`.
  Existing credentials deserialize with `localNetwork = None`. The local route is
  first in Auto candidate order; optional Direct/Tailnet/Relay routes remain
  fallback candidates, not prerequisites.
- Pinned HTTP uses a proxy-free, redirect-free reqwest client whose only root is
  the stored certificate and whose hostname exception applies only to that trust
  store. Pinned WSS uses an exact-leaf rustls verifier, validates chain/time/TLS
  signatures against the same single root, and accepts no intermediates. Both
  paths require HTTPS/WSS plus a local numeric address; an accept-all verifier is
  forbidden.
- The local Gateway accepts only loopback/private/link-local numeric Host or
  HTTP/2 `:authority`, requires HTTPS Origin, and retains normal device grant,
  ticket, identity-proof, permission, and protocol checks.
- Request, status, offer challenge, claim, and grant exist only inside
  `RelayEncryptedFrame`. Desktop still shows device name, fingerprint, and the
  shared six-digit SAS before explicit approval. At most 16 bootstrap sessions,
  16 concurrent requests, one active window, eight pending devices, an 8KiB
  body, and the existing 500ms minimum status interval are permitted.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Local TLS Gateway is absent or its port/certificate is invalid | `remote_local_lan_gateway_unavailable` / `remote_local_lan_route_invalid`; create no bootstrap session. |
| Listener bind/address or advertiser setup fails | `remote_zero_config_pairing_listener_*` / `remote_zero_config_advertisement_failed`; cancel the offer and listener. |
| Unknown/oversized TXT, invalid server id/key, non-v2 mode, or malformed origin | Reject that candidate with `remote_lan_discovery_invalid` / `remote_zero_config_pairing_origin_invalid`, keep browsing, and send no hello. |
| Zero-config resolution has no IPv4 address, or Rust receives an IPv6/hostname origin | Discard that candidate locally and keep browsing; show no pairing-origin error and send no hello. |
| Hello nonce/key is malformed or non-contributory | `remote_zero_config_pairing_hello_invalid` / `remote_zero_config_pairing_hello_rejected`; create no session. |
| Session is unknown, expired, replayed, or frame authentication fails | `remote_zero_config_pairing_session_*` / `remote_zero_config_pairing_frame_invalid`; expose no plaintext payload. |
| Session/request limits are reached | Existing bounded LAN busy/limit response; allocate no unbounded task or session. |
| Advertised, hello, discovery, or offer server identity differs | `remote_zero_config_pairing_identity_mismatch`; do not request, claim, or persist credentials. |
| Offer placeholder, LAN port, or certificate differs from encrypted hello | `remote_zero_config_pairing_route_mismatch` / `_route_invalid`; persist nothing. |
| Pinned route is HTTP, hostname/public IP, oversized/malformed DER, or presents another leaf | `remote_pinned_tls_route_invalid` / `remote_tls_certificate_invalid` / transport TLS failure; do not fall back by weakening verification. |
| HTTP/2 request has no Host header but has valid local `:authority` | Apply the same local numeric allowlist and continue; do not report `remote_host_required`. |

### 5. Good / Base / Bad Cases

- Good: with no Tailnet, Direct publication, or Relay configured, Mobile discovers
  Desktop, compares SAS, claims through the encrypted bootstrap, persists the
  resolved LAN IP/certificate, and reaches v2 Online over pinned HTTPS/WSS.
- Base: the three remote method controls and QR flow work unchanged while no
  zero-config window is active; the fourth entry has its own permission and
  start/stop state.
- Base: an IPv6 result arrives before a usable IPv4 result; Mobile ignores the
  IPv6-only candidate and presents the later IPv4 candidate without surfacing a
  pairing-origin error.
- Bad: attach a nearby button to every transport row, advertise the claim
  challenge, send request/status/claim as plaintext HTTP JSON, save
  `vibex-lan.local`, use the first resolved address without checking the Desktop
  listener family, require Tailnet/Relay, or disable all certificate checks.

### 6. Tests Required

- Core golden JSON freezes the strict hello shape and secret-bearing DTO Debug
  output remains redacted.
- Gateway integration proves encrypted request/status/claim, stable derived
  certificate, local-only offer creation, listener cleanup, bounds, local Host
  and HTTP/2 authority validation, and request secrets whose base64url payload
  contains `-` (prefix parsing removes only the first separator).
- Remote-client integration must start both listeners on random ports, configure
  no published route and no Relay, complete approval/claim, connect with pinned
  HTTPS/WSS, reach Online, and heartbeat. Unit tests cover numeric-address policy,
  malformed pins, proxy/redirect refusal, KDF binding, identity, and SAS.
- Desktop advertiser/controller tests cover strict TXT, start failure cleanup,
  expiry, route-change cancellation, and separate UI state. Native mobile tests
  cover mode filtering, invalid identity metadata, duplicate names, IPv4
  selection, IPv6-only candidate discard, lifecycle, claim persistence, and QR
  fallback. Run `pnpm check:mobile-native`.

### 7. Wrong vs Correct

#### Wrong

```text
_vibex TXT challenge=<secret> -> POST plaintext claim -> save mDNS HTTP as route
pair locally -> save vibex-lan.local -> require Tailnet when DNS fails
first DNS-SD address is IPv6 -> build an origin for an IPv4-only listener
Direct / Tailnet / Relay rows each render "Allow nearby device"
```

#### Correct

```text
bounded TXT -> hello binds nonce + LAN port + certificate -> encrypted claim
resolved IPv4 matching Desktop listener + exact pin -> HTTPS/WSS RemoteGateway v2
Tailnet/Direct/Relay = optional fallback routes; bootstrap HTTP stops after claim
```

## Scenario: GPUI Desktop Remote Publication Controller

### 1. Scope / Trigger

- Trigger: changing `RemoteConnectivityController`, the pinned local-network
  listener, Direct/Tailnet publication, self-hosted Relay publication
  validation, or `RemoteGateway` reconfiguration.
- The GPUI Desktop runtime is the only product consumer.

### 2. Signatures

```text
~/.vibex/remote-access.json -> RemoteConnectivitySettingsV1 {
  schema_version, desired_enabled, local_network_enabled, generation,
  tailscale, direct, relay, last_successful_pairing_entry, updated_at_ms
}
RemoteConnectivityController::{snapshot,reconcile_on_startup,
  enable_direct,enable_tailscale,enable_relay,disable_method,
  disable_all,repair_method,create_pairing_offer,pairing_offer_status,
  cancel_pairing_offer,record_claimed_pairing_entry,
  start_zero_config_lan_pairing,cancel_zero_config_lan_pairing}
RemoteGateway::{current_config,apply_config_while_stopped,set_pairing_routes,
  create_pairing_offer,pairing_offer_status,cancel_pairing_offer,
  start_local_lan_gateway,stop_local_lan_gateway}
LOCAL_LAN_GATEWAY_PORT = 1429
TailscalePublication::{inspect,create,remove_owned}
GET <direct-origin>/api/v2/info -> DirectProbeInfo
GET <relay-origin>/api/info -> RelayPublicationInfo
```

### 3. Contracts

- `remote-access.json` is versioned, atomically replaced, Unix-private, and
  contains intent plus exact non-secret route metadata only. Corrupt, symlinked,
  or future-version state is quarantined and starts fail-closed; pairing grants,
  challenges, private keys, credentials, and raw CLI output are forbidden.
- `localNetworkEnabled` is an independent durable intent, defaults to false when
  absent in an older settings file, and participates in `desiredEnabled` without
  appearing as a Direct/Tailnet/Relay method row. Production binds its pinned-TLS
  Gateway on `0.0.0.0:1429`; startup restores it without probing or enabling any
  other route. Opening zero-config pairing starts and persists this listener;
  closing the pairing window leaves it available to already paired devices.
- A local-network settings transition is committed to disk before replacing the
  controller's in-memory settings. Failed enable persistence cancels bootstrap
  state, advertisement, and the newly started local listener. Failed disable
  persistence preserves the enabled in-memory intent and listener so restart and
  UI state cannot falsely report a completed disable.
- Connectivity mutations use scoped async coordination: startup reconciliation
  and `disable_all` take an exclusive lifecycle gate; enable/disable/repair for
  one connectivity method serialize on that method while unrelated methods may
  probe or transition concurrently. Pairing-window lifecycle has its own
  pairing gate, and Gateway configuration/publication remains serialized on a
  shared Gateway gate. Startup may restore local Gateway/Relay state and inspect
  external systems, but never creates or removes a Tailscale handler or edits a
  user reverse proxy.
- Direct and Tailnet always target `http://127.0.0.1:1428`. The Gateway uses a
  validated immutable config snapshot for each listener epoch. Full config
  replacement is stopped-only and serialized with route replacement; changing
  only the Relay pairing route updates the live server-owned route without
  restarting or advancing the Direct listener epoch.
- Tailscale uses the executable `tailscale` without a shell, `sudo`, Funnel,
  reset, or broad clear. Inspection uses only `status --json` and
  `serve status --json`. Create/remove use exact
  `serve --bg --https=<port> <target>` and `serve --https=<port> off` argv plus
  before/after inspection. Explicit background mode is required because current
  CLI releases otherwise keep the create command attached. Port 443 is
  preferred; a conflict proposes the first free port in 8443-8450 and requires
  confirmation before mutation. Confirmation is operation-local: disabling an
  owned route clears its stored port, so a later re-enable must inspect again
  and may require a new confirmation even when it proposes the same fallback
  port. A previous confirmation never authorizes a new Serve mutation.
- A reused handler is external unless its exact origin, port, root path, target,
  and `desktop_created` ownership were persisted. Removal is idempotent when the
  owned route is already absent, but refuses mutation when the port has a
  mismatched or sibling handler. A failed disable retains cleanup metadata;
  repair retries disable when desired state is false instead of re-enabling.
- Direct and Relay probes accept an exact HTTPS origin without credentials,
  query, fragment, or path. They disable redirects, bound timeout/body size, and
  validate Desktop identity where applicable, protocol, fixed paths, and
  transport features before publishing a pairing candidate. Persistence
  failure after validation withdraws the candidate and exposes the stable
  storage error.
- Tailscale Serve validation always uses a proxy-bypassing HTTP client. A
  user-managed Direct origin also bypasses environment/system proxies when its
  host is loopback, RFC1918 IPv4, private or link-local IPv6, Tailscale CGNAT
  `100.64.0.0/10`, or an exact/child `ts.net` name; public Direct and self-hosted
  Relay origins retain system proxy behavior. Requested bypass must never fall
  back to a proxy-aware client or mutate process proxy variables/global proxy
  configuration.
- A published Direct/Tailscale Gateway separates network Host authority from
  client Origin authority. Allowed Hosts contain only validated published Direct
  origins; configured HTTPS origins are exact entries for claim, ticket, and
  WebSocket requests. An application origin must never add a host to the LAN
  Gateway Host allowlist.
- Native mobile credential storage treats only an absent sandbox file as an
  unpaired device. Writes are atomic and owner-only on Unix; malformed or
  invalid records are removed and reported as typed credential failures rather
  than silently becoming an empty credential store. Auth grants and identity
  private keys stay out of `Debug` output.
- Desktop pairing creates a 90-second offer through the controller with only the
  selected permission level; the Gateway injects every validated route. Status
  polling and cancel use the offer id and return only
  `RemotePairingOfferSummary`. The one-time challenge and composed launch URL
  stay in a private, non-`Debug` GPUI field and are cleared on claim, cancel,
  expiry, regeneration failure, global disable, or dialog close.
- Pairing entry selection is presentation state over one offer. Restore
  `last_successful_pairing_entry` only when that method is still present in the
  offer, otherwise prefer Tailnet and then the first deterministic entry.
  Switching entries recomposes the same fragment and must not create a new
  offer. Persist the preference only after `pairing_offer_status` reports a
  claimed device and the selected method is verified as one of that offer's
  routes; enabling, validating, selecting, copying, canceling, or expiring a
  route must not update it.
- Desktop packages and `RemoteGateway` do not embed or serve mobile application
  assets. Native mobile construction and source identity are owned by the
  Android/iOS package pipeline.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Missing, corrupt, symlinked, or future settings | Quarantine when possible; `remote_connectivity_settings_invalid` or `remote_connectivity_settings_version_unsupported`; enable nothing. |
| Validated method state cannot persist | `remote_connectivity_settings_*`; remove its candidate and expose `retry`. |
| Local listener bind/TLS initialization fails | `remote_local_lan_listener_*` / `remote_local_lan_tls_config_failed`; advertise nothing and do not persist local intent. |
| Enabling the local listener cannot persist | Return `remote_connectivity_settings_*`; cancel bootstrap/advertisement and stop the listener while retaining disabled in-memory state. |
| Disabling the local listener cannot persist | Return `remote_connectivity_settings_*`; retain enabled in-memory state and keep the listener running. |
| Direct identity/protocol/path/security mismatch | `remote_direct_identity_mismatch`, `remote_direct_protocol_incompatible`, `remote_direct_paths_invalid`, or `remote_direct_security_policy_invalid`; publish no candidate. |
| A proxy-bypassing probe client cannot initialize, or a private/Tailnet origin cannot be reached directly | `remote_direct_probe_client_unavailable` or `remote_direct_probe_direct_failed`; publish no candidate and show actionable recovery. |
| Tailscale daemon/DNS/CLI is unavailable | Stable `tailscale_daemon_offline`, `tailscale_dns_unavailable`, `tailscale_binary_missing`, or `tailscale_cli_unsupported`; never mutate Serve. |
| HTTPS 443 is occupied | `tailscale_https_port_confirmation_required` with one free 8443-8450 proposal; no create before confirmation. |
| An owned fallback route was disabled and Tailscale is re-enabled while 443 remains occupied | Return `tailscale_https_port_confirmation_required` again; do not reuse the earlier confirmation or run `serve --bg` before the new confirmation. |
| Owned port has a sibling or mismatched handler | `tailscale_route_ownership_mismatch`; do not run `off`. |
| Relay lacks required device WebSocket/frame or pairing-bridge features | Reject the Relay publication as incompatible; Direct remains online. |
| Offer status references an unknown id | `remote_pairing_offer_unknown`; retain no secret error detail. |
| Entry preference is requested before claim or for a method absent from the offer | `remote_pairing_offer_not_claimed` or `remote_pairing_entry_not_offered`; persist nothing. |

### 5. Good / Base / Bad Cases

- Good: Direct is online, Relay becomes compatible, and only the live Relay
  pairing route changes; the Direct bound address and session epoch are stable.
- Good: with all three publication methods disabled, zero-config pairing enables
  the pinned local listener, and a later process startup restores only that
  listener from `localNetworkEnabled`.
- Good: an interrupted owned Tailscale disable is repaired while desired state
  remains false, then its persisted origin/port/ownership are cleared.
- Good: after an owned fallback Tailscale route is disabled, re-enable performs
  fresh inspection and asks the user to confirm the current fallback proposal
  before recreating the route.
- Good: a user switches an active offer from Tailnet to Direct, Direct completes
  the claim, and only then is Direct stored as the next healthy entry preference.
- Base: default settings perform no process/network side effect and bind no
  listener. An existing exact Tailscale handler is reused as external and is
  never removed by Desktop.
- Base: an older settings file without `localNetworkEnabled` loads it as false
  and retains its existing Direct/Tailnet/Relay intent.
- Bad: follow a probe redirect, publish before durable commit, run `serve reset`,
  infer ownership from target alone, remove a whole port containing sibling
  handlers, restart Direct for a Relay-only route change, store an entry merely
  because it was enabled or selected, or retain a terminal offer's QR material.
  Do not clear proxy environment variables or silently retry a requested proxy
  bypass through the system proxy.
- Bad: treat nearby pairing as a Tailnet enable action, require a pre-existing
  Direct candidate, or mutate local-network memory before a failing disk write.

### 6. Tests Required

- Store tests cover round-trip, atomic/private permissions, corrupt and unknown
  schema quarantine, secret absence, interrupted transitions, and persistence
  failure after successful validation.
- Controller tests must cover a LAN-only persisted startup restore, bootstrap
  cleanup after local enable persistence failure, and listener/state retention
  after local disable persistence failure.
- Adapter tests assert exact Tailscale program/argv, bounded output/timeout,
  daemon and Self DNS parsing, 443 confirmation, deterministic fallback,
  disable/re-enable confirmation renewal, post-mutation verification,
  absent-route idempotency, and sibling refusal.
- Controller/Gateway tests cover duplicate operation serialization, simultaneous
  Direct/Tailnet routes, Relay-only pairing, route-only update without listener
  restart, stopped-only config replacement, immutable epochs, method-independent
  failure/disable, repair of an interrupted disable, offer status/cancel, and a
  real claim proving that only the entry selected at claim time is persisted.
- Probe tests cover proxy bypass for Tailscale and private/Tailnet Direct origins,
  system proxy retention for public Direct origins, and fail-closed behavior when
  the proxy-bypassing client is unavailable.
- Gateway perimeter tests cover exact configured HTTPS preflight origins while
  proving that the published LAN Host allowlist still rejects `localhost`.
- GPUI pairing tests cover the read-only default, all three permission choices,
  healthy preference fallback, entry switching without offer replacement,
  cancel/expiry/regenerate/close cleanup, narrow layout, clipboard failure, and
  safe snapshots whose Debug output contains no fragment, challenge, URL, or QR
  payload.
- Run `cargo test -p vibex-core remote --locked`, `cargo test -p vibex-db remote
  --locked`, `cargo test -p vibex-remote --locked`, `cargo test -p
  vibex-desktop-runtime remote --locked`, `cargo test -p vibex-desktop-runtime
  relay --locked`, `cargo test -p vibex-remote-client --locked`, and
  `pnpm smoke:relay:local`.

### 7. Wrong vs Correct

#### Wrong

```text
tailscale serve reset
nearby pairing -> enable Tailscale -> advertise its route
settings.local_network_enabled = false -> save fails -> stop listener anyway
reuse a previous 8443 confirmation after disabling the owned route
HTTP probe -> follow 302 -> accept copied /api/v2/info
Relay route changed -> stop Direct -> replace config -> start Direct
enable or select route -> persist last_successful_pairing_entry
```

#### Correct

```text
inspect exact handler -> confirm bounded port -> exact create/remove -> verify
start pinned listener:1429 -> persist cloned settings -> publish bootstrap
disable: persist cloned settings -> commit memory -> stop local listener
disable owned route -> inspect again -> request fresh fallback-port confirmation
exact HTTPS origin + redirects disabled + bounded typed probe
Relay route changed -> set_pairing_routes while Direct epoch stays running
offer status reports claimed -> verify offered entry -> persist preference
```
