# Vibex Self-Hosted Relay Deployment

This directory contains the self-hosted deployment for `vibex-relay-server`.
The Relay is a zero-knowledge room router. The PC and paired devices use
full-duplex WebSocket connections on `/ws`; Remote v2 control, RPC, events, and
binary frames stay E2EE between the device and PC.

The Relay is transport-only. It does not contain or serve native mobile or
desktop application assets.

The HTTP pair and command routes under `/api/rooms/:room_id/*` remain a
versioned compatibility bridge. They are not the primary native mobile transport.
The Relay must not decrypt, authorize, store, or log Vibex business payloads.

## Quick Start

The image is published for every release, so the common path is a pull:

```bash
export VIBEX_RELAY_IMAGE=ghcr.io/vibex-ai/vibex-relay:v0.1.1
docker compose -f deploy/relay/docker-compose.yml pull relay-server
docker compose -f deploy/relay/docker-compose.yml up -d --no-build relay-server
curl -fsS http://127.0.0.1:9700/health
curl -fsS http://127.0.0.1:9700/api/info
```

Building the same image from source works identically and needs no registry:

```bash
docker compose -f deploy/relay/docker-compose.yml up --build -d relay-server
curl -fsS http://127.0.0.1:9700/health
curl -fsS http://127.0.0.1:9700/api/info
```

Stop it with:

```bash
docker compose -f deploy/relay/docker-compose.yml down
```

`ghcr.io/vibex-ai/vibex-relay` is published for `linux/amd64` and
`linux/arm64` alongside the headless runtime image;
[Container images](../server/README.md#container-images) documents the tag
rules (`latest` for stable releases, `rc` for release candidates, `edge` and
`sha-<commit>` for the default branch), the immutability rule, and the one-time
step that makes the registry package publicly pullable.

Compose publishes `127.0.0.1:9700` by default. Keep that default when Caddy or
Tailscale Serve runs on the same host. For an explicitly managed host network,
override `VIBEX_RELAY_HOST_BIND`; do not expose plain HTTP to the public internet.

## Public HTTPS With Caddy

Point a DNS record at the host, then start the Caddy profile:

```bash
VIBEX_RELAY_SITE_ADDRESS=relay.example.com \
  docker compose -f deploy/relay/docker-compose.yml --profile caddy up --build -d
```

Caddy proxies `/ws`, `/health`, and `/api/*` on one HTTPS origin. Root and
static-asset paths return 404. WebSocket upgrades work for both PC and device peers. Use
`https://relay.example.com` as the configured Relay origin; clients derive
`wss://relay.example.com/ws`.

## Private Tailnet With Tailscale Serve

Start the loopback-bound Relay, then publish it only inside the tailnet:

```bash
docker compose -f deploy/relay/docker-compose.yml up --build -d relay-server
tailscale serve --bg http://127.0.0.1:9700
tailscale serve status
```

Use the HTTPS URL shown by `tailscale serve status` as the Relay origin. Serve
terminates tailnet HTTPS and proxies WebSocket upgrades, so PC and device peers
still use `/ws`. Remove only this mapping with
`tailscale serve --https=443 off`.

## Runtime Configuration

The image sets `VIBEX_RELAY_BIND_ADDR=0.0.0.0:9700`. `RELAY_PORT` is a local
shorthand used only when `VIBEX_RELAY_BIND_ADDR` is absent; it binds
`127.0.0.1:{port}`. There is no static-root or Web-build environment variable.

All hard limits are configurable and the effective values are reported by
`/api/info`:

| Variable | Default | `/api/info` field |
| --- | ---: | --- |
| `VIBEX_RELAY_ROOM_TTL_MS` | `3600000` | `roomTtlMs` |
| `VIBEX_RELAY_BRIDGE_TIMEOUT_MS` | `30000` | `bridgeTimeoutMs` |
| `VIBEX_RELAY_HEARTBEAT_TIMEOUT_MS` | `45000` | `heartbeatTimeoutMs` |
| `VIBEX_RELAY_MAX_ROOMS` | `1024` | `maxRooms` |
| `VIBEX_RELAY_MAX_TOTAL_CONNECTIONS` | `4096` | `maxTotalConnections` |
| `VIBEX_RELAY_MAX_PENDING_PER_ROOM` | `64` | `maxPendingPerRoom` |
| `VIBEX_RELAY_MAX_CONNECTIONS_PER_ROOM` | `1` | `maxConnectionsPerRoom` |
| `VIBEX_RELAY_MAX_DEVICES_PER_ROOM` | `8` | `maxDevicesPerRoom` |
| `VIBEX_RELAY_MAX_BODY_BYTES` | `1048576` | `maxBodyBytes` |
| `VIBEX_RELAY_MAX_WEBSOCKET_FRAME_BYTES` | `2097152` | `maxWebsocketFrameBytes` |
| `VIBEX_RELAY_RATE_LIMIT_WINDOW_MS` | `1000` | `rateLimitWindowMs` |
| `VIBEX_RELAY_MAX_REQUESTS_PER_WINDOW_PER_ROOM` | `120` | `maxRequestsPerWindowPerRoom` |
| `VIBEX_RELAY_MAX_QUEUE_BYTES_PER_CONNECTION` | `4194304` | `maxQueueBytesPerConnection` |
| `VIBEX_RELAY_MAX_BANDWIDTH_BYTES_PER_WINDOW` | `16777216` | `maxBandwidthBytesPerWindow` |
| `VIBEX_RELAY_MAX_TRAFFIC_BYTES` | *(disabled)* | `limits.maxTrafficBytes` / `trafficQuota.limitBytes` |
| `VIBEX_RELAY_TRAFFIC_LIMIT_MODE` | `monthly` | `limits.trafficLimitMode` / `trafficQuota.mode` |
| `VIBEX_RELAY_MAX_DAILY_TRAFFIC_BYTES` | *(disabled)* | `limits.maxDailyTrafficBytes` / `trafficQuota.dailyLimitBytes` |
| `VIBEX_RELAY_TRAFFIC_STATE_PATH` | *(in-memory)* | *(not exposed)* |
| `VIBEX_RELAY_MAX_TRAFFIC_BYTES_PER_IP_PER_DAY` | *(disabled)* | `limits.maxTrafficBytesPerIpPerDay` |
| `VIBEX_RELAY_MAX_TRAFFIC_BYTES_PER_ROOM_PER_DAY` | *(disabled)* | `limits.maxTrafficBytesPerRoomPerDay` |
| `VIBEX_RELAY_SUSTAINED_BYTES_PER_SEC_PER_ROOM` | *(disabled)* | `limits.sustainedBytesPerSecPerRoom` |
| `VIBEX_RELAY_BURST_BYTES_PER_ROOM` | *(auto)* | `limits.burstBytesPerRoom` |
| `VIBEX_RELAY_SUSTAINED_BYTES_PER_SEC_PER_IP` | *(disabled)* | `limits.sustainedBytesPerSecPerIp` |
| `VIBEX_RELAY_BURST_BYTES_PER_IP` | *(auto)* | `limits.burstBytesPerIp` |
| `VIBEX_RELAY_IP_PENALTY_THRESHOLD` | *(disabled)* | `limits.ipPenaltyThreshold` |
| `VIBEX_RELAY_IP_PENALTY_WINDOW_MS` | `300000` | *(not exposed)* |
| `VIBEX_RELAY_IP_BAN_BASE_MS` | `600000` | *(not exposed)* |
| `VIBEX_RELAY_IP_BAN_MAX_MS` | `86400000` | *(not exposed)* |
| `VIBEX_RELAY_MAX_CONNECTIONS_PER_IP` | `32` | `maxConnectionsPerIp` |
| `VIBEX_RELAY_MAX_CONNECTION_ATTEMPTS_PER_IP_PER_WINDOW` | `120` | `maxConnectionAttemptsPerIpPerWindow` |
| `VIBEX_RELAY_MAX_ROOM_CREATES_PER_IP_PER_WINDOW` | `20` | `maxRoomCreatesPerIpPerWindow` |
| `VIBEX_RELAY_IP_RATE_LIMIT_WINDOW_MS` | `60000` | `ipRateLimitWindowMs` |
| `VIBEX_RELAY_MAX_TRACKED_CLIENT_IPS` | `65536` | `maxTrackedClientIps` |
| `VIBEX_RELAY_MAX_PUSH_INSTALLATIONS` | `256` | `maxPushInstallations` |
| `VIBEX_RELAY_MAX_PUSH_DEDUP_ENTRIES` | `4096` | `maxPushDedupEntries` |
| `VIBEX_RELAY_PUSH_ADAPTER_TIMEOUT_MS` | `10000` | `pushAdapterTimeoutMs` |
| `VIBEX_RELAY_ALLOW_PHONE_LIVE_PREVIEW` | `true` | `features.phoneLivePreview` |

`VIBEX_RELAY_MAX_CONNECTIONS_PER_ROOM` must remain `1`: one authoritative PC
owns a room, while `VIBEX_RELAY_MAX_DEVICES_PER_ROOM` bounds concurrent paired
device routes. All numeric values must be positive; the push adapter timeout is
also capped at 60 seconds.

### Optional cumulative traffic quota

Cumulative traffic limiting is **disabled by default** (`VIBEX_RELAY_MAX_TRAFFIC_BYTES`
unset or empty). Both the official relay and self-hosted relays can enable it to
cap total relayed bytes across all rooms and connections:

```bash
VIBEX_RELAY_MAX_TRAFFIC_BYTES=100GiB       # raw bytes or B/KB/MB/GB/TB/KiB/MiB/GiB/TiB
VIBEX_RELAY_TRAFFIC_LIMIT_MODE=monthly     # daily, weekly, monthly, or total
VIBEX_RELAY_TRAFFIC_STATE_PATH=/var/lib/vibex-relay/traffic-quota.json
```

- `daily` resets usage automatically at the start of each UTC calendar day
  (`YYYY-MM-DD`, reported in `trafficQuota.period`).
- `weekly` resets usage automatically at the start of each ISO-8601 UTC week
  (Monday `00:00:00Z`, `YYYY-Www`, reported in `trafficQuota.period`).
- `monthly` resets usage automatically at the start of each UTC calendar month
  (`YYYY-MM`, reported in `trafficQuota.period`).
- `total` accumulates across the lifetime of the relay until the operator raises
  the limit or resets the state file.
- `VIBEX_RELAY_TRAFFIC_STATE_PATH` is optional. When configured, usage is
  persisted atomically as JSON so the counter survives container restarts (mount
  a persistent volume for its parent directory).
- Once `usedBytes >= limitBytes`, the relay stops serving everyone:
  - Active WebSocket connections receive a `traffic_limit_exceeded` error frame
    and are disconnected.
  - New `/ws`, HTTP bridge (`/api/rooms/:room_id/*`), and push requests fail
    with HTTP `503` and `code: "traffic_limit_exceeded"`.
  - `/health` and `/api/info` remain `200 OK` with `trafficQuota.exceeded: true`
    so container healthchecks stay green and Desktop / Mobile clients immediately
    surface the quota-exhausted state.
- Dual-layer protection: set `VIBEX_RELAY_MAX_DAILY_TRAFFIC_BYTES` alongside a
  `monthly` or `total` `VIBEX_RELAY_MAX_TRAFFIC_BYTES` so a single day's abuse
  cannot burn an entire month's traffic budget.

### Optional anti-abuse hardening (per-IP/room quotas, token buckets, penalty box)

All anti-abuse controls below are **disabled by default** and recommended for
public relays:

```bash
# Per-IP and per-room UTC daily caps (isolate abusers without affecting others)
VIBEX_RELAY_MAX_TRAFFIC_BYTES_PER_IP_PER_DAY=1GiB
VIBEX_RELAY_MAX_TRAFFIC_BYTES_PER_ROOM_PER_DAY=500MiB

# Dual-speed token buckets (allow short sync bursts, cap sustained flooding)
VIBEX_RELAY_SUSTAINED_BYTES_PER_SEC_PER_ROOM=256KiB
VIBEX_RELAY_BURST_BYTES_PER_ROOM=6MiB
VIBEX_RELAY_SUSTAINED_BYTES_PER_SEC_PER_IP=384KiB
VIBEX_RELAY_BURST_BYTES_PER_IP=8MiB

# Escalating temporary ban box (10m -> 1h -> 6h -> 24h) on repeated violations
VIBEX_RELAY_IP_PENALTY_THRESHOLD=12
VIBEX_RELAY_IP_PENALTY_WINDOW_MS=300000
VIBEX_RELAY_IP_BAN_BASE_MS=600000
VIBEX_RELAY_IP_BAN_MAX_MS=86400000
```

When an IP hits `VIBEX_RELAY_IP_PENALTY_THRESHOLD` violations (rate limits,
bandwidth limits, its own per-IP daily limit, queue limits, or malformed
frames) within the penalty window, the relay logs `relay client ip temporarily
banned` with `client_ip` and rejects that address with HTTP `429` before
touching rooms or global quota. The `429` carries `Retry-After` and
`retryAfterMs` / `bannedUntilMs` in its JSON body.

- A WebSocket connection counts at most one violation per second, however
  many of its frames were refused in that second.
- A room running out of its daily allowance is not a violation by anyone's
  address; the refusal (HTTP `429` or a WebSocket `Error` frame) names the
  00:00 UTC reset in `Retry-After` / `retryAfterMs`.
- A frame refused because the receiver's queue is full is charged to the
  sender's connection, never to the receiver's address. PCs that advertise
  `sender_feedback_v1` are told, at most once per second, with a
  `queue_limit` / `bandwidth_limit` error carrying `retryAfterMs`.

### Per-client-address admission

The relay is a public endpoint, so a single address must not be able to spend
the room or connection budget on its own. Every websocket handshake is charged
to its client address, and every room registration is charged to the address
that opened the PC connection.

The address is resolved from the direct peer. Behind a loopback reverse proxy
(the deployment this directory documents) the right-most `X-Forwarded-For`
entry is used, which is the address that connected to that proxy. A direct,
non-loopback peer is charged to its own address and any forwarding header it
sent is ignored, so it cannot spoof another client's budget. A loopback peer
with no forwarding header — in-process callers and local tooling — is admitted
without per-address accounting.

Entries are pruned two windows after their last connection, and
`VIBEX_RELAY_MAX_TRACKED_CLIENT_IPS` bounds the table; once it is full, new
addresses are refused with `relay_rate_limit` while known addresses keep
working.

## Optional Push Adapter

Push is disabled by default and does not affect Direct or Relay correctness.
Vibex does not use an official Relay or shared provider account. To enable push,
run an operator-owned adapter that implements the selected WebPush, APNs, or FCM
provider protocol, then configure all four values:

```bash
VIBEX_RELAY_PUSH_PROVIDER=web_push
VIBEX_RELAY_PUSH_AUTH_TOKEN='<inbound-random-token-at-least-24-bytes>'
VIBEX_RELAY_PUSH_ADAPTER_URL='https://push-adapter.example.com/v1/dispatch'
VIBEX_RELAY_PUSH_ADAPTER_AUTH_TOKEN='<adapter-random-token-at-least-24-bytes>'
```

`VIBEX_RELAY_PUSH_AUTH_TOKEN` protects the Relay registration and dispatch
endpoints. `VIBEX_RELAY_PUSH_ADAPTER_AUTH_TOKEN` is a separate bearer credential
used only for the outbound adapter request. Store both in a protected deployment
environment or secret manager; never put them in client URLs or screenshots.

The adapter receives one bounded JSON request:

```json
{
  "registration": {
    "installationId": "opaque-installation-id",
    "provider": "web_push",
    "providerToken": "provider-routing-token-or-subscription"
  },
  "notification": {
    "notificationId": "opaque-notification-id",
    "installationId": "opaque-installation-id",
    "opaqueLocator": "short-lived-opaque-locator",
    "expiresAtMs": 0,
    "ciphertext": "optional-e2ee-payload"
  }
}
```

The adapter owns provider credentials, VAPID/APNs/FCM protocol details, and the
generic notification presentation. It must not add prompt text, approval detail,
paths, diffs, Terminal output, or Provider configuration. A notification opens a
`#/notify/<notificationId>/<opaqueLocator>` or equivalent `vibex://notify/...`
link; the app clears that locator and fetches authoritative state from the PC.

The Relay records deduplication only after a 2xx adapter response. Adapter
timeout, network failure, or non-2xx response returns HTTP 502 with
`relay_push_provider_unavailable`; an unconfigured adapter returns HTTP 503.
`/api/info.features.pushProviderConfigured` is true only when the complete
adapter configuration is present.

## Health And Features

```bash
curl -fsS http://127.0.0.1:9700/health
curl -fsS http://127.0.0.1:9700/api/info
```

The primary transport flags should be:

- `pcWebsocket: true`
- `deviceWebsocket: true`
- `websocketFrames: true`

`httpPairBridge` and `httpCommandBridge` remain true for compatibility.
`staticRoomAssets` and `webBuild` are absent. Feature flags never enable Agent,
Git, File, Terminal, or Provider data without the encrypted PC handshake.

## Production Notes

- Use HTTPS/WSS outside explicit loopback development.
- Keep the Relay disabled in the client until the user configures this
  self-hosted origin and room id.
- Treat room ids as routing metadata, not authorization secrets. PC-side device
  auth, permissions, revocation, and audit remain authoritative.
- Expose only `80/443` publicly when Caddy is on the same host. Keep port `9700`
  loopback-bound or on an internal container network.
- Logs may contain bounded room/connection/correlation/status/count metadata.
  They must not contain auth tokens, provider tokens, private keys, opaque
  notification fields, decrypted payloads, raw ciphertext, or nonces.

The Dockerfile builds the Relay binary and copies only that binary into the
runtime image. It does not package the mobile runtime, desktop SDKs, local
databases, device grants, Git configuration, repository objects, or provider
credentials.

## Verification

Run deterministic local checks:

```bash
pnpm smoke:relay:local
cargo test -p vibex-remote-client --test relay_smoke --locked -- --nocapture
docker compose -f deploy/relay/docker-compose.yml config
docker build -f deploy/relay/Dockerfile -t vibex-relay:test .
```

The Rust smoke covers Relay-only pairing, E2EE RPC/event/binary transport,
FileTransfer, Terminal output, Direct fallback and recovery, and device revoke.
Use `docs/smoke/relay-nat.md` for physical NAT, Wi-Fi/cellular, background, and
PC sleep/reconnect verification.
