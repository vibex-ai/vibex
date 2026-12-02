# Vibex Operator Access

Vibex Operator Access lets external orchestrators, CI pipelines, and MCP clients drive a running Vibex runtime (`vibex-desktop` or `vibex-server`) safely through a unified, audited, scoped tool surface.

## Architecture & Security Model

- **Single authoritative runtime**: Operator Access runs inside `DesktopRuntime` (`crates/desktop-runtime`), backed by `crates/operator` and SQLite tables in `<VIBEX_HOME>/vibex.db` (migration `92:operator_access`). It is never a second state authority.
- **Disabled by default**: `OperatorConfig::default()` sets `enabled: false`, `listenHost: "127.0.0.1"`, `listenPort: 8766`, `publicMode: false`. You must opt in explicitly via Settings → Operator Access, `vibex-server operator enable`, or `VIBEX_OPERATOR_ENABLED=true`.
- **Non-loopback guard**: Binding to any non-loopback address (such as `0.0.0.0`) is refused unless **both** `publicMode: true` (`VIBEX_OPERATOR_PUBLIC_MODE=true`) **and** a non-empty `allowedHosts` list (`VIBEX_OPERATOR_ALLOWED_HOSTS`) are configured.
- **HTTP transport protections**:
  - `Host` header is validated against `allowedHosts` (or loopback hosts when `allowedHosts` is empty).
  - Any request carrying a browser `Origin` header is rejected unless explicitly listed in `allowedOrigins`.
  - Bearer tokens in query parameters (`?token=...`, `?access_token=...`, `?api_key=...`) are rejected with `400 operator_query_token_forbidden`; pass tokens via `Authorization: Bearer <secret>`.
- **Hashed tokens, viewable secrets, rotation & instant revocation**:
  - Tokens are authenticated against SHA-256 digests in `vibex.db`. Newly issued/rotated tokens also retain an on-demand viewable secret (`token reveal` / Settings → External Control) while active so users can copy snippets later without regenerating; rotating or revoking clears the superseded secret.
  - Rotating a principal's token preserves the previous token for a configurable grace window (`overlapSeconds`, default `300s`).
  - Revoking a principal immediately rejects new requests and terminates active SSE streams for that principal. Revoked principals can then be deleted cleanly while preserving historical audit records.
- **Least-privilege enforcement**:
  - Every tool enforces its required `OperatorScope`, canonicalized `workspaceAllowlist`, and `agentAllowlist`.
  - List, event poll, and SSE streams filter results to only workspaces and agents allowed for the caller.
  - Per-principal sliding-window rate limiting applies to normal tools; approval tools (`vibex_list_pending_approvals`, `vibex_resolve_permission`, `vibex_resolve_elicitation`) are exempt so approval recovery is never starved.
- **Honest attribution & durable audit**:
  - Messages submitted by an operator are tagged with `MessageProvenance::OperatorInput { principal_id, label }`.
  - Permission resolutions are tagged with `ApprovalResponder::Operator { principal_id, label }`.
  - Every tool invocation writes an `OperatorAuditRecord` in `vibex.db` with outcome, error code, duration, and redacted summary.

## Scopes & Presets

17 fine-grained scopes:

- Sessions: `sessions.read`, `sessions.write`, `sessions.manage`, `sessions.delete`, `sessions.prompt`, `sessions.interrupt`
- Runtime & Team: `runtime.select`, `delegation.manage`, `team.read`
- Approvals: `approvals.read`, `approvals.resolve`
- Workbench: `workbench.read`, `files.write`
- Automation & Scheduling: `scheduled.manage`, `automation.manage`
- Observability: `usage.read`, `events.read`

4 built-in presets (high-risk scopes `files.write` and `sessions.delete` are excluded from all presets and must be granted explicitly via `--scope` or the Desktop permission matrix):

| Preset | Included Scopes | Default Approval Policy |
| --- | --- | --- |
| `observer` | `sessions.read`, `team.read`, `approvals.read`, `usage.read`, `events.read` | `escalate` |
| `operator` | `observer` + `sessions.write`, `sessions.manage`, `sessions.prompt`, `sessions.interrupt`, `runtime.select`, `delegation.manage` | `escalate` |
| `approver` | `operator` + `approvals.resolve` | `allow` |
| `admin` | `approver` + `workbench.read`, `scheduled.manage`, `automation.manage` | `allow` |

## Unified 58-Tool Surface

All 58 tools share identical names, JSON schemas, server-side argument validation, policy checks, and audit records across HTTP JSON, Streamable HTTP MCP, and MCP stdio.

### Sessions, Sidebar Organization & Turns (19)
- `vibex_list_sessions`, `vibex_get_session`, `vibex_fetch_timeline`, `vibex_read_timeline_attachment`
- `vibex_create_session`, `vibex_send_message`, `vibex_continue_turn`, `vibex_interrupt`
- `vibex_fork_session`, `vibex_rename_session`, `vibex_archive_session`, `vibex_unarchive_session`, `vibex_delete_session`
- `vibex_get_sidebar_organization`, `vibex_pin_session`, `vibex_create_folder`, `vibex_rename_folder`, `vibex_delete_folder`, `vibex_move_sidebar_items`

`vibex_send_message` fails fast with an actionable `409` error when a session's desired runtime previously failed to materialize (`failed_using_previous` without an in-flight switch) and surfaces failed/cancelled submission outcomes as errors instead of silently returning `ok: true`. When runtime selection is ready, `vibex_send_message` and `vibex_continue_turn` enqueue work asynchronously and accept an optional `waitMs` (bounded to `25,000ms`), returning early whenever the turn completes, fails, or pauses for `NeedsInput` / pending permission or elicitation approval.

`vibex_read_timeline_attachment` reads image or file attachment content referenced by a stored `UserMessage` or `ImageGeneration` timeline item (enforcing `sessions.read` plus the session's workspace and agent allowlists, never arbitrary paths). Over MCP `tools/call`, non-truncated `image/*` responses include a native MCP `image` content block alongside metadata. `vibex_fetch_timeline` also accepts `inlineAttachments: true` (default `false`) to materialize local attachment URIs into `data:<mime>;base64,...` within safe per-item and per-page caps.

### Runtime, Events & Usage (4)
- `vibex_list_runtime_options`, `vibex_set_runtime`
- `vibex_poll_events`, `vibex_get_usage`

### Team, Delegation, Goal & Approvals (9)
- `vibex_delegate_session`, `vibex_get_team_snapshot`, `vibex_get_session_tree`
- `vibex_control_team_task`, `vibex_control_goal`, `vibex_acknowledge_team_events`
- `vibex_list_pending_approvals`, `vibex_resolve_permission`, `vibex_resolve_elicitation`

`vibex_list_pending_approvals` excludes archived, deleted, and closed sessions on global queries and merges any live runtime attachment pending permissions. `OperatorApprovalPolicy` evaluates ordered `OperatorApprovalRule` entries matching `workspaces`, `agents`, and `PermissionRiskCategory`, checks `allowSessionGrant` before permitting `AlwaysAllowForSession`, and applies `elicitationDecision` to `vibex_resolve_elicitation`. In the Desktop UI, selecting `Approver` or `Admin` (or enabling `approvals.resolve`) defaults external approval authority to `allow` so external approvers can resolve prompts without hitting `operator_approval_escalated`.

### Workbench: Workspaces, Files & Git (11)
- `vibex_list_workspaces`, `vibex_list_files`, `vibex_read_file`, `vibex_search_files`, `vibex_write_file`
- `vibex_create_directory`, `vibex_rename_path`, `vibex_delete_path` (`files.write`)
- `vibex_git_status`, `vibex_git_diff`, `vibex_git_log`

### Automation Graphs (9)
- `vibex_list_automations`, `vibex_create_automation`, `vibex_update_automation`
- `vibex_pause_automation`, `vibex_resume_automation`, `vibex_archive_automation`
- `vibex_run_automation`, `vibex_list_automation_runs`, `vibex_cancel_automation_run`

### Scheduled Tasks (6)
- `vibex_list_scheduled_tasks`, `vibex_create_scheduled_task`, `vibex_update_scheduled_task`
- `vibex_set_scheduled_task_status`, `vibex_delete_scheduled_task`, `vibex_list_scheduled_task_runs`

## Three Transport Surfaces

### 1. HTTP JSON API

- `GET /operator/v1/health` — unauthenticated health probe
- `GET /operator/v1/tools` (alias `/api/operator/v1/tools`) — list tool descriptors permitted for the bearer principal
- `POST /operator/v1/tools/{tool}` (alias `/api/operator/v1/tools/{tool}`) — invoke a tool with `Authorization: Bearer <secret>`
- `GET /operator/v1/sessions/{sessionId}/timeline/{sequence}/attachments/{attachmentIndex}` (alias `/api/operator/v1/...`) — download raw binary bytes of a timeline attachment with `Content-Type`, `Content-Disposition`, `X-Vibex-Audit-Id`, and `X-Vibex-Attachment-Truncated`

Every tool response uses the unified envelope:

```json
{
  "ok": true,
  "result": { "...": "..." },
  "auditId": "opaudit_..."
}
```

Or on failure:

```json
{
  "ok": false,
  "error": {
    "code": "operator_scope_denied",
    "message": "principal lacks required scope approvals.resolve"
  },
  "auditId": "opaudit_..."
}
```

Mutating calls support payload-fingerprinted `idempotencyKey` (SHA-256 over canonical JSON arguments excluding `idempotencyKey`). Reusing an `idempotencyKey` with different arguments returns `409 operator_idempotency_payload_conflict`.

### 2. Streamable HTTP MCP

- `POST /operator/mcp` (alias `/mcp`) — JSON-RPC 2.0 (`initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`), returning `Mcp-Session-Id`.
- `GET /operator/mcp` (alias `/mcp`) — SSE stream pushing `notifications/vibex/event` envelopes (filtered by workspace/agent allowlist and terminated immediately on principal revocation).
- `DELETE /operator/mcp` (alias `/mcp`) — terminate the MCP session.

### 3. MCP Stdio

```bash
VIBEX_OPERATOR_TOKEN="<secret>" vibex-server operator mcp-stdio
```

When a running `vibex-desktop` or `vibex-server serve` already owns `<VIBEX_HOME>`, `mcp-stdio` bridges transparently over HTTP to the bound endpoint in `<VIBEX_HOME>/operator-endpoint.json`. When no daemon holds the home lock, it starts an embedded headless runtime for the lifetime of the stdio session.

## CLI Reference (`vibex-server operator`)

Administrative commands read and write `<VIBEX_HOME>/vibex.db` directly without conflicting with the live daemon lock; a running runtime picks up config and revocation changes automatically.

```bash
# Enable / disable listener
vibex-server operator enable --host 127.0.0.1 --port 8766
vibex-server operator disable
vibex-server operator status --json
vibex-server operator endpoint

# Token lifecycle
vibex-server operator token create \
  --name "CI Bot" \
  --preset approver \
  --ttl-days 30 \
  --workspace /srv/repos/app \
  --agent codex \
  --rate-limit 120
vibex-server operator token list --json
vibex-server operator token reveal <principal_id>
vibex-server operator token rotate <principal_id> --overlap-seconds 300
vibex-server operator token revoke <principal_id>
vibex-server operator token delete <principal_id>

# Approval policy & webhooks
vibex-server operator policy set <principal_id> --file policy.json
vibex-server operator policy set <principal_id> \
  --webhook-url https://hooks.example.com/vibex \
  --webhook-secret "whsec_..."

# Audit log & direct tool call
vibex-server operator audit --limit 50 --json
vibex-server operator audit tail --interval-ms 1000
vibex-server operator call vibex_list_sessions --token "$VIBEX_OPERATOR_TOKEN" --args '{}'
```

## Events & Webhooks

- **Durable cursor polling**: Call `vibex_poll_events` with `afterSeq`, `limit`, and optional `ackSeq`. Event kinds include `session_created`, `session_state_changed`, `turn_completed`, `turn_failed`, `permission_requested`, `elicitation_requested`, `delegation_completed`, `goal_blocked`, and `team_task_changed`.
- **Optional webhooks**: Principals configured with `webhookUrl` receive event JSON `POST`s with retries and a failure circuit breaker. When `webhookSecret` is set, deliveries include `X-Vibex-Signature: sha256=<hex>` computed with HMAC-SHA256 over the raw body.

## Deployment (`deploy/server/`)

In `deploy/server/docker-compose.yml`, Operator Access defaults to `VIBEX_OPERATOR_ENABLED=false`. To expose it behind Caddy over HTTPS:

1. Set `VIBEX_OPERATOR_ENABLED=true`, keep `VIBEX_OPERATOR_HOST=127.0.0.1`, and set `VIBEX_OPERATOR_ALLOWED_HOSTS=<your-public-host>`.
2. Uncomment the `@operator` reverse-proxy block in `deploy/server/Caddyfile` (keeping `flush_interval -1` for SSE).
3. Validate settings with `vibex-server config-check` and issue scoped tokens with `vibex-server operator token create`.
