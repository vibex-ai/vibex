# Vibex Cloud Assistants Runtime & Engineering Specification

- **Status**: Proposal / Engineering Contract (3-Phase Roadmap)
- **Product Naming**: User-facing feature name is **Cloud Assistants** (`云端助手` / `雲端助手`), presented inside Bot Space alongside Local Bots and Linked Bots (`Bot 互联`).
- **Authority**: `DesktopRuntime` (`crates/desktop-runtime`) via `crates/core`, `crates/bot`, `crates/db`, `crates/config-switch`, `crates/vibex-backend`, `crates/remote`, and `crates/im-channel`
- **Related specs**:
  - [Architecture Baseline](../../architecture/baseline.md)
  - [ACP Runtime Architecture](../../architecture/acp-runtime.md)
  - [Vibex Bot Peer Link & Collaboration](bot-peer-collaboration.md)
  - [Plugin System, Marketplace & Theme Hot-Reload](plugins.md)
  - [Database](database.md)
  - [Remote Protocol](remote-protocol.md)
  - [Remote Domain APIs](remote-domain-apis.md)
  - [Automation & History](automation-and-history.md)
  - [Error Handling](error-handling.md)
  - [Vibex Cloud Assistants Product & Surface Specification](../surfaces/bot-cloud-assistants.md)

---

## 1. Scope, Positioning & Architectural Invariants

Vibex supports two existing classes of collaborators inside Bot Space: **Local Bots** (long-lived engineering partners backed by local ACP coding Agents and managed Git worktrees) and **Linked Bots** (`Bot 互联`, peer-to-peer collaboration with another Vibex runtime).

**Cloud Assistants (`云端助手`)** introduces a third, cleanly separated Bot archetype: **user-owned accounts on third-party hosted AI assistant services** (services whose execution sandbox, long-term memory, SaaS integrations, and conversation history live in the vendor's cloud).

Connecting a Cloud Assistant into Vibex enables three core capabilities without weakening Vibex's local-first security posture:

1. **Cross-Boundary Task Delegation (Handoff)**: Local Bots and coding sessions can delegate non-coding work (deep web research, external SaaS workflows, long-running cloud tasks) to a connected Cloud Assistant via an explicit text/image brief, receiving the result back into the local thread even across machine sleep or multi-day execution windows.
2. **Unified Inbox & Approval Hub**: Conversations, native-app replies, unsolicited proactive updates (such as scheduled cloud reports), and remote action approvals surface inside Vibex's Bot Space and `Needs you` inbox across Desktop, Mobile (`nsh`), TUI, and paired IM channels (Lark / Telegram).
3. **24×7 Asynchronous Execution & Subscription Reuse**: Long-running cloud tasks continue while the user's machine is asleep or offline, reconciling durably into SQLite upon reconnect and reusing the user's existing cloud assistant subscriptions.

### 1.1 Non-Negotiable Architectural & Ownership Invariants

1. **Strict orthogonality to ACP Coding Agents (`docs/architecture/acp-runtime.md`).**
   - Every online coding Agent in Vibex continues to run over unified ACP.
   - Cloud Assistants are **never** registered in `ACP_AGENT_CATALOG`, `builtin_agent_definitions()`, coding session pickers, `AgentProgramPreference`, or managed ACP adapter registries.
   - Cloud Assistants exist exclusively inside the Bot domain as a dedicated backing kind (`BotBackingKind::CloudAssistant`). Attempting to launch a coding session, worktree worker, terminal session, or ACP runtime switch against a Cloud Assistant MUST fail closed with `cloud_assistant_coding_unsupported`.
2. **Sole runtime authority (`DesktopRuntime`).**
   - `DesktopRuntime` (Desktop authority seat or headless `vibex-server`) is the sole owner of Cloud Assistant account records, connector execution, polling/live streams, deduplication cursors, approval tickets, and handoff ledgers.
   - Desktop remote seats, Mobile (`apps/mobile`), TUI (`apps/tui`), and IM bridges never call third-party cloud APIs directly and never hold raw cloud credentials.
   - `apps/relay-server` remains zero-knowledge encrypted transport only.
3. **Zero local workspace bleed.**
   - A Cloud Assistant connector MUST NEVER receive local workspace paths, Git repositories, local filesystem handles, PTY terminals, local MCP server descriptors, or Model Provider credentials.
   - Outbound payloads consist solely of explicit user text, explicit handoff summaries, and user-selected image bytes.
4. **Stable core engine + pluggable connectors.**
   - `DesktopRuntime` owns one stable, provider-neutral `CloudAssistantSyncEngine` and `CloudAssistantConnector` trait.
   - Official, documented cloud APIs may ship as first-party built-in connectors (Phase 1). Volatile, community, regional, or enterprise SaaS connectors are isolated behind the `vibex-plugin.v1` `cloudAssistants` extension point (Phase 2) so protocol churn never forces desktop releases or destabilizes core runtime.
5. **Durable SQLite authority (no flat sidecar state files).**
   - Account metadata, mirrored conversation cursors, seen message IDs, pending echoes, approval tickets, and multi-day handoffs are stored transactionally in `vibex.db` (`TransactionBehavior::Immediate` for concurrent/read-then-write mutations).
   - Raw API keys and OAuth tokens are stored exclusively in the OS keychain (`vibex-config-switch` `os-keychain`), referenced by opaque `secret_ref` keys in SQLite, and redacted from all logs, `Debug` impls, and diagnostic bundles.
6. **Human-only cloud approvals & zero-escalation return paths.**
   - Cloud side-effect approvals ALWAYS enforce `must_ask = true`, bypassing every local Bot autonomy preset or auto-approve rule.
   - Inbound results returned from a Cloud Assistant to a local Bot are verified against a durable handoff ticket and wrapped in `ProvenanceEnvelope` at `BotInputAuthority::InfoOnly` with forged-header escaping (`escape_forged_headers`) before waking the local Bot.
7. **Local-only deletion invariant.**
   - Removing a mirrored Cloud Assistant chat or disconnecting a Cloud Assistant account clears local Vibex state and revokes local credentials; it NEVER issues destructive delete requests against the user's remote cloud history.

---

## 2. Crate Architecture & Three-Phase Delivery Roadmap

### 2.1 Dependency Direction

```text
crates/core (src/cloud_assistant.rs, src/bot.rs, src/plugin.rs, src/error.rs, src/remote_v2.rs)
  ├── crates/db (migrations v115+: cloud_assistant_* tables & repositories)
  ├── crates/bot (policy evaluation, redaction gate, handoff formatting, BotRoom external routing)
  ├── crates/config-switch (OS keychain credential slots, plugin manifest validation & advisories)
  ├── crates/desktop-runtime (CloudAssistantService, CloudAssistantSyncEngine, built-in connectors,
  │                           plugin connector bridge, BotHandoff & NeedsYou integration)
  ├── crates/im-channel (proactive message delivery & approval card bridging to Lark / Telegram)
  ├── crates/vibex-backend (CloudAssistantBackend trait on NativeBackend & WebRemoteBackend)
  ├── crates/remote (Remote v2 RPCs & bot_events.v1 projections)
  ├── crates/vibex-bot-ui (Desktop Bot UI: Connect flow, direct mirror chat, handoff cards, Needs you)
  ├── crates/vibex-mobile-ui (Mobile compact parity: chat, proactive inbox, approval cards, handoffs)
  └── crates/vibex-tui (TUI parity: list, direct chat, Needs you approvals, handoff status)
```

No UI crate (`vibex-bot-ui`, `vibex-mobile-ui`, `vibex-tui`, `vibex-ui`) may import connector implementations, HTTP clients, or OS keychain libraries directly.

### 2.2 Three-Phase Delivery Matrix

| Phase | Goal | Key Deliverables | Exit Criteria |
| --- | --- | --- | --- |
| **Phase 1 — Core Engine, First Official API Connector & Local Bot Handoff (MVP)** | Ship end-to-end Cloud Assistant experience on a rock-solid, documented API baseline. | • `crates/core` DTOs + SQLite migrations (`v115`)<br>• `CloudAssistantSyncEngine` (idempotent send, echo matching, offline boot, crash recovery, proactive polling, `asleep()` guard)<br>• Built-in **Manus Open API v2** connector (`builtin:manus`)<br>• Direct mirror chat + `Needs you` approval cards (`must_ask`) + `ExternalAppRequired` redirect<br>• Local Bot `@CloudBot` handoff (`vibex_bot_handoff_cloud_assistant`) with redaction gate, consent card, and 72h durable tracking<br>• Remote v2 + Desktop / Mobile / TUI / IM approval & notification parity | Full deterministic mock-server suite passes; restart/crash recovery preserves in-flight handoffs without duplicate sends; Desktop, Mobile, TUI, and IM surfaces render consistent state. |
| **Phase 2 — `vibex-plugin.v1` `cloudAssistants` Extension Point & Connector Ecosystem** | Decouple connector growth and protocol volatility from core releases via Vibex's plugin sandbox. | • `PluginManifest.contributes.cloudAssistants` schema & manifest validator<br>• `PluginCloudAssistantBridge` supporting Layer 2 (`nsh(js)` QuickJS HTTP) and Layer 3 (sandboxed MCP tool-backed) connectors<br>• Plugin OAuth PKCE / Device Flow / API key credential binding<br>• Security Advisory Kill-Switch (`DisabledByAdvisory`) & permission-delta review for connector upgrades<br>• Connector Marketplace category filtering + first-party reference plugin templates (e.g., generic OpenAPI / workflow assistants) | Installing, upgrading, disabling, and advisory-revoking a plugin connector transitions linked Cloud Assistant Bots atomically without data loss or core code changes. |
| **Phase 3 — Multi-Bot `BotRoom` Participation & Scheduled Routine Delegation** | Integrate Cloud Assistants into multi-Bot group workflows and recurring automation under strict egress controls. | • `BotRoom` admission of Cloud Assistant Bots as explicit `@mention`-only external members (never room lead, never unfiltered broadcast)<br>• Bounded, redacted room context projection per addressed turn<br>• Pre-authorized `RoutineRun` delegation (`allow_in_routines`, daily budget cap, redaction hard-stop)<br>• Aggregated Cloud Assistant health, latency, and delegation telemetry in Bot Inspector | Room `@CloudBot` mentions route cleanly without leaking non-addressed messages; Routine delegations respect daily caps and halt immediately on secret-redaction hits or `DisabledByAdvisory`. |

---

## 3. Core Domain Contracts (`crates/core`)

### 3.1 Canonical Identifiers & Enums (`crates/core/src/cloud_assistant.rs`)

All wire structs derive `Debug, Clone, PartialEq, Eq, Serialize, Deserialize` with `#[serde(rename_all = "camelCase")]` (and enum variants `#[serde(rename_all = "snake_case")]`).

```rust
/// Stable local identifier for one connected Cloud Assistant account (`ca_<hex>`).
pub struct CloudAssistantAccountId(String);

/// Stable connector identifier:
/// - Built-in official connectors: `builtin:<slug>` (e.g., `builtin:manus`)
/// - Plugin-contributed connectors: `plugin:<plugin_id>:<connector_slug>`
pub struct CloudAssistantConnectorId(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantConnectionState {
    /// Credentials verified and service reachable.
    Ready,
    /// Credentials missing, expired, or rejected (401/403).
    SignedOut,
    /// Temporary network, DNS, rate-limit, or upstream 5xx outage.
    Unreachable,
    /// User paused background syncing and proactive notifications.
    Paused,
    /// Connector suspended by Vibex security advisory kill-switch (Phase 2+).
    DisabledByAdvisory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantAuthKind {
    ApiKey,
    OAuthPkce,
    OAuthDevice,
    PluginGuided,
}

/// Static capability declaration of a connector; UI hides unsupported actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantCapabilities {
    pub list_conversations: bool,
    pub create_conversation: bool,
    pub image_input: bool,
    pub attachment_download: bool,
    pub approvals: bool,
    pub cancel_turn: bool,
    pub subtasks: bool,
    pub asleep_check: bool,
    pub live_status_stream: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantMessageOrigin {
    /// Authored by the owner directly inside Vibex (Desktop, Mobile, TUI, or IM).
    VibexUser,
    /// Delegated from a local Vibex Bot or coding session via handoff.
    VibexHandoff,
    /// Authored by the owner inside the vendor's own web/mobile app.
    ExternalApp,
    /// Normal assistant reply within an active turn.
    CloudAssistant,
    /// Unsolicited message pushed by the cloud service (e.g., scheduled cloud job).
    CloudProactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantHandoffPhase {
    /// Local ticket reserved; waiting for owner confirmation (`Needs you` / inline offer).
    AwaitingConsent,
    /// Confirmed; outbound dispatch in progress.
    Dispatching,
    /// Message delivered or outcome pending reconciliation; cloud assistant working.
    Running,
    /// Cloud assistant paused awaiting an owner approval in `Needs you`.
    AwaitingApproval,
    /// Terminal: cloud reply captured and delivered back to initiator.
    Completed,
    /// Terminal: owner declined outbound handoff or cloud refused request.
    Declined,
    /// Terminal: cancelled by owner or initiator session.
    Canceled,
    /// Terminal: exceeded handoff TTL (default 72h) without settlement.
    Expired,
    /// Terminal: unrecoverable error (e.g., account signed out / removed).
    Failed,
}
```

### 3.2 Extensions to Existing Bot Contracts (`crates/core/src/bot.rs`)

1. **`BotBackingKind` on `BotRecord`**:
   ```rust
   #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
   #[serde(rename_all = "snake_case")]
   pub enum BotBackingKind {
       /// Standard local Bot backed by an ACP Agent runtime and worktree engine.
       #[default]
       LocalRuntime,
       /// Cloud Assistant Bot backed by a connected `CloudAssistantAccountId`.
       CloudAssistant,
   }
   ```
   - `BotRecord` gains `backing_kind: BotBackingKind` (default `LocalRuntime`) and `cloud_assistant_account_id: Option<CloudAssistantAccountId>`.
   - **Hard domain invariants for `BotBackingKind::CloudAssistant`**:
     - `default_runtime` is always `None`; runtime switching is rejected.
     - `peer_link_preset` is forced to `BotPeerLinkPreset::Off` (a Cloud Assistant account is never re-exported over `Bot 互联` to third parties).
     - `autonomy_preset` does NOT grant auto-approval for cloud actions (`must_ask = true` always wins).
     - Local `RoutineRun`, `LookAroundRun`, `TidyUpRun`, and coding worker delegation are rejected (`cloud_assistant_coding_unsupported`).
2. **`BotSessionKind::CloudMirror`**:
   - Added to `BotSessionKind`. `external_ref` stores `Some("cloud:{account_id}:{remote_conversation_id}")`.
   - Mirrored sessions use Vibex's standard append-only `agent_timeline_items` storage so Desktop, Mobile, TUI, and IM render them through existing timeline projections with zero parallel timeline store.
3. **`BotTimelineEventKind::CloudAssistantHandoffCard`**:
   - Added to `BotTimelineEventKind` so a local Bot's direct timeline renders each delegated cloud job as a single inline collapsible card (parallel to `PeerCollaborationCard`).
4. **`BotWaitKind::CloudAssistantHandoff`**:
   - Added to `BotWaitKind` so multi-day cloud handoffs participate in Vibex's existing durable wait scheduler and startup recovery.
5. **`BotItemQuestion` / `Needs you` Discrimination**:
   - Extend `BotItem` with an optional typed `cloud_action: Option<CloudAssistantNeedsYouPayload>` distinguishing:
     - `ApproveHandoffSend` (review redacted text/images before sending from local Bot to Cloud Assistant)
     - `ApproveCloudAction` (remote Yes/No or option approval with `once_only` enforcement)
     - `ExternalAppRequired` (informational card with validated `https://` URL when the remote confirmation requires vendor-native UI)

---

## 4. Durable SQLite Storage Schema (`crates/db`, Migrations `v115+`)

Following [Database Guidelines](database.md), all Cloud Assistant state lives in `vibex.db` (current schema version `114` -> migration `115` for Phase 1, `116` for Phase 2 plugin binding columns, `117` for Phase 3 room/routine policy columns).

### 4.1 Phase 1 Tables (Migration `v115`)

```sql
-- 1. Connected third-party cloud assistant accounts (one row per connected account; supports multi-account per connector)
CREATE TABLE cloud_assistant_accounts (
    account_id              TEXT PRIMARY KEY,          -- ca_<hex>
    connector_id            TEXT NOT NULL,             -- builtin:manus | plugin:<id>:<slug>
    bot_id                  TEXT NOT NULL UNIQUE,      -- bound BotRecord.id (1:1)
    remote_account_id       TEXT NOT NULL,             -- vendor-stable user/workspace id for duplicate detection
    display_name            TEXT,
    account_email           TEXT,
    accent_color            TEXT,
    secret_ref              TEXT,                      -- opaque OS keychain slot id; NEVER raw secret
    connection_state        TEXT NOT NULL,             -- ready | signed_out | unreachable | paused | disabled_by_advisory
    state_detail            TEXT,                      -- redacted human-readable error detail
    receive_proactive       INTEGER NOT NULL DEFAULT 1,
    last_synced_at_ms       INTEGER,
    connector_meta_json     TEXT NOT NULL DEFAULT '{}',-- payload_version: 1, non-secret connector metadata
    created_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    UNIQUE(connector_id, remote_account_id)
);

-- 2. Mirrored remote conversations mapped onto Vibex sessions (BotSessionKind::CloudMirror)
CREATE TABLE cloud_assistant_conversations (
    account_id              TEXT NOT NULL,
    remote_conversation_id  TEXT NOT NULL,             -- 'main' or vendor conversation/task id
    session_id              TEXT NOT NULL UNIQUE,      -- VibexSessionId
    title                   TEXT NOT NULL DEFAULT '',
    is_primary              INTEGER NOT NULL DEFAULT 0,
    initial_imported        INTEGER NOT NULL DEFAULT 0,
    asking_in_flight        INTEGER NOT NULL DEFAULT 0,-- survives crash mid-turn
    active_handoff_id       TEXT,                      -- optional in-flight handoff owning this conversation
    remote_cursor           TEXT,                      -- opaque vendor pagination/event cursor
    last_used_at_ms         INTEGER NOT NULL,
    last_polled_at_ms       INTEGER,
    archived                INTEGER NOT NULL DEFAULT 0,
    created_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    PRIMARY KEY (account_id, remote_conversation_id),
    FOREIGN KEY (account_id) REFERENCES cloud_assistant_accounts(account_id) ON DELETE CASCADE
);

-- 3. Deterministic remote-to-local message deduplication map (bounded to newest 1,000 rows per conversation)
CREATE TABLE cloud_assistant_seen_messages (
    account_id              TEXT NOT NULL,
    remote_conversation_id  TEXT NOT NULL,
    remote_message_id       TEXT NOT NULL,
    timeline_item_id        TEXT NOT NULL,             -- Vibex agent_timeline_items.id
    content_hash            TEXT NOT NULL,             -- detects streaming/subtask/status mutations
    is_streaming            INTEGER NOT NULL DEFAULT 0,
    seen_seq                INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    PRIMARY KEY (account_id, remote_conversation_id, remote_message_id)
);

-- 4. Pending outbound echo matchers (prevents duplicate user bubbles when cloud echoes back sent text)
CREATE TABLE cloud_assistant_pending_echoes (
    echo_id                 TEXT PRIMARY KEY,
    account_id              TEXT NOT NULL,
    remote_conversation_id  TEXT NOT NULL,
    timeline_item_id        TEXT NOT NULL,
    client_ref              TEXT,                      -- idempotency / request_id if vendor echoes it
    normalized_text_sha256  TEXT NOT NULL,
    created_at_ms           INTEGER NOT NULL,
    expires_at_ms           INTEGER NOT NULL           -- created_at_ms + 24h
);

-- 5. Remote cloud approval tickets bubbled into `Needs you`
CREATE TABLE cloud_assistant_approval_tickets (
    ticket_id               TEXT PRIMARY KEY,
    account_id              TEXT NOT NULL,
    remote_conversation_id  TEXT NOT NULL,
    remote_ask_id           TEXT NOT NULL,
    remote_ask_kind         TEXT NOT NULL DEFAULT '',  -- connector-specific action type for confirm payload
    bot_item_id             TEXT,                      -- linked NeedsYou BotItemId
    handoff_id              TEXT,                      -- non-null when triggered during delegated handoff
    title                   TEXT NOT NULL,
    detail                  TEXT NOT NULL DEFAULT '',
    options_json            TEXT NOT NULL,             -- empty => ExternalAppRequired
    external_url            TEXT,                      -- validated https:// URL when answer_there
    once_only               INTEGER NOT NULL DEFAULT 0,
    status                  TEXT NOT NULL,             -- pending | approved | denied | answered_elsewhere | canceled
    created_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    UNIQUE(account_id, remote_conversation_id, remote_ask_id)
);

-- 6. Cross-Bot handoff ledger (initiator local Bot/session -> Cloud Assistant)
CREATE TABLE cloud_assistant_handoffs (
    handoff_id              TEXT PRIMARY KEY,
    idempotency_key         TEXT NOT NULL UNIQUE,
    source_bot_id           TEXT,                      -- null if initiated directly from a coding session
    source_session_id       TEXT NOT NULL,
    source_origin           TEXT NOT NULL,             -- owner_direct | bot_autonomous | routine_run | room_turn
    target_account_id       TEXT NOT NULL,
    target_bot_id           TEXT NOT NULL,
    remote_conversation_id  TEXT,                      -- populated once dispatched/created
    title                   TEXT NOT NULL,
    outbound_prompt         TEXT NOT NULL,             -- redacted, owner-approved outbound text
    outbound_summary        TEXT NOT NULL DEFAULT '',
    redaction_warning       INTEGER NOT NULL DEFAULT 0,
    phase                   TEXT NOT NULL,             -- CloudAssistantHandoffPhase
    result_summary          TEXT,                      -- bounded <= 8 KiB
    failure_code            TEXT,
    failure_message         TEXT,
    bot_wait_id             TEXT,                      -- linked BotWaitId for multi-day recovery
    expires_at_ms           INTEGER NOT NULL,          -- default created_at_ms + 72h
    redeemed_at_ms          INTEGER,                   -- CAS guard: terminal wake fires at most once
    created_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL
);

-- 7. Per-(source_bot, cloud_account) outbound consent grants
CREATE TABLE cloud_assistant_handoff_grants (
    source_bot_id           TEXT NOT NULL,
    target_account_id       TEXT NOT NULL,
    auto_approve_handoff    INTEGER NOT NULL DEFAULT 0,
    allow_in_routines       INTEGER NOT NULL DEFAULT 0,-- Phase 3
    max_routine_runs_day    INTEGER NOT NULL DEFAULT 5,-- Phase 3
    granted_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    PRIMARY KEY (source_bot_id, target_account_id)
);
```

### 4.2 Concurrency & Backup Rules

- All state transitions across `cloud_assistant_conversations`, `cloud_assistant_pending_echoes`, `cloud_assistant_approval_tickets`, and `cloud_assistant_handoffs` MUST use `conn.transaction_with_behavior(TransactionBehavior::Immediate)` to prevent SQLite read-to-write lock upgrade deadlocks when background polls, user sends, and approval clicks overlap.
- `crates/backup` includes all `cloud_assistant_*` tables automatically as non-secret state. Restoring a backup on a new machine marks accounts whose keychain `secret_ref` is absent as `CloudAssistantConnectionState::SignedOut` with an actionable `Reconnect` prompt.

---

## 5. Phase 1: Connector Trait, Built-In Official Connector & Sync Engine

### 5.1 Provider-Neutral `CloudAssistantConnector` Trait (`crates/desktop-runtime`)

```rust
#[async_trait]
pub trait CloudAssistantConnector: Send + Sync {
    fn connector_id(&self) -> &CloudAssistantConnectorId;
    fn display_name(&self) -> &str;
    fn auth_kind(&self) -> CloudAssistantAuthKind;
    fn capabilities(&self) -> CloudAssistantCapabilities;
    fn poll_profile(&self) -> CloudPollProfile; // turn_poll_ms, idle_poll_ms, long_turn_threshold_ms

    /// Validates credentials and returns vendor-stable account identity.
    async fn verify_account(
        &self,
        ctx: &CloudConnectorContext,
    ) -> Result<CloudRemoteAccountInfo, CloudConnectorError>;

    /// Lists non-primary remote conversations (sorted newest first).
    async fn list_conversations(
        &self,
        ctx: &CloudConnectorContext,
    ) -> Result<Vec<CloudRemoteConversation>, CloudConnectorError>;

    /// Reads the newest `limit` normalized messages, live working indicator, and pending approvals.
    async fn read_conversation(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
        limit: usize,
    ) -> Result<CloudConversationRead, CloudConnectorError>;

    /// Dispatches a message (creating a remote conversation when `remote_conversation_id` is None).
    /// Network ambiguity AFTER request transmission MUST return `CloudConnectorError::UnknownOutcome`.
    async fn send_message(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: Option<&str>,
        payload: CloudOutboundMessage,
    ) -> Result<CloudSendReceipt, CloudConnectorError>;

    async fn cancel_turn(
        &self,
        _ctx: &CloudConnectorContext,
        _remote_conversation_id: &str,
    ) -> Result<(), CloudConnectorError> {
        Err(CloudConnectorError::Unsupported)
    }

    async fn resolve_approval(
        &self,
        _ctx: &CloudConnectorContext,
        _remote_conversation_id: &str,
        _remote_ask_id: &str,
        _remote_ask_kind: &str,
        _decision: CloudApprovalDecision,
    ) -> Result<(), CloudConnectorError> {
        Err(CloudConnectorError::Unsupported)
    }

    /// Downloads an attachment safely (bounded bytes, no auth header leakage to third-party hosts).
    async fn fetch_attachment(
        &self,
        _ctx: &CloudConnectorContext,
        _source: &str,
        _max_bytes: usize,
    ) -> Result<Vec<u8>, CloudConnectorError> {
        Err(CloudConnectorError::Unsupported)
    }

    /// Optional anti-wake check: returning `Ok(true)` skips background idle polling so a
    /// suspended remote VM/sandbox is not woken unnecessarily.
    async fn check_asleep(&self, _ctx: &CloudConnectorContext) -> Result<bool, CloudConnectorError> {
        Ok(false)
    }
}
```

### 5.2 Phase 1 First-Party Built-In Connector: Manus Open API v2 (`builtin:manus`)

Phase 1 ships with one documented, official API connector so the end-to-end architecture is verified against a stable public contract before opening the plugin connector surface:

| Aspect | Specification |
| --- | --- |
| **Connector ID & Origin** | `builtin:manus`; pinned base URL `https://api.manus.ai/v2/`. Authenticated HTTP client sets `redirect::Policy::none()` (refuses redirects so `x-manus-api-key` can never leak to another host). |
| **Authentication** | `CloudAssistantAuthKind::ApiKey`. Validated via `GET user.me` (`user_id`, `name`, `email`). Stored in OS keychain slot `cloud_assistant:<account_id>:api_key`. |
| **Conversations** | `GET agent.list` enumerates account assistants; primary conversation maps to `agent-default-main_task` (`create_conversation = false`, `list_conversations = true`). |
| **Messages & Subtasks** | `GET task.listMessages?task_id=...&limit=N&order=desc&verbose=true` normalized into user, assistant, thought (`explanation`), tool step (`tool_used`), and error messages. Subtasks queried via `GET task.list?scope=agent_subtask&agent_id=...` (cached 6s, max 4 changed subtasks expanded per poll) and interleaved chronologically as collapsible subtask items. |
| **Send & Cancel** | `POST task.sendMessage` supporting UTF-8 text and base64 `data:` image attachments (<= 20 MiB per image). `POST task.stop` for cancellation. |
| **Approvals** | Parses `status_update` (`agent_status == "waiting"`) into `CloudAssistantApprovalRequest`:<br>• Known binary confirmations (email, calendar, terminal, deploy, high-credit notice) or JSON schemas requiring only `accept: boolean` -> actionable `Allow once` / `Deny` via `POST task.confirmAction`.<br>• Secret/browser/multi-field interactive confirmations -> `ExternalAppRequired` with link `https://manus.im/app`. |
| **Attachment Download** | Separate **unauthenticated** HTTP client enforcing `https:` scheme, public non-loopback/non-RFC1918 DNS IP resolution (anti-SSRF), max 5 manually validated redirects, 60s timeout, and 20 MiB hard body ceiling. |
| **Rate-Limit Aware Polling** | `turn_poll_ms = 2_000`, `idle_poll_ms = 45_000`, respecting `429` backoff headers (100 req/min API tier). |

### 5.3 `CloudAssistantSyncEngine` State Machine (`crates/desktop-runtime`)

1. **Offline-First Startup**:
   - On `DesktopRuntime` boot, `CloudAssistantService::start()` loads `cloud_assistant_accounts` from SQLite and schedules background reconciliation asynchronously. An offline or rate-limited cloud service NEVER blocks desktop/server startup.
2. **Idempotent Outbound Send & Echo Reconciliation**:
   - Before invoking `connector.send_message`, an `Immediate` transaction:
     1. Appends the user message item to `agent_timeline_items`;
     2. Inserts a `cloud_assistant_pending_echoes` row (`client_ref = uuid`, `normalized_text_sha256`, `expires_at_ms = now + 24h`);
     3. Sets `cloud_assistant_conversations.asking_in_flight = 1`.
   - If `send_message` returns:
     - `Ok(receipt)` with `remote_message_id`: immediately writes `cloud_assistant_seen_messages`, deletes the pending echo row, and enters active turn polling (`turn_poll_ms`).
     - `Ok(receipt)` without `remote_message_id`: retains the pending echo row and enters active turn polling until the message is read back.
     - `Err(CloudConnectorError::UnknownOutcome)`: **NEVER retries `send_message`**. Retains the pending echo row and transitions to polling; if neither echo nor reply appears within `ARRIVE_TIMEOUT_MS` (`60s`), surfaces an explicit recoverable notice ("Message delivery could not be confirmed; check before resending").
     - `Err(AuthExpired | Refused | Validation)`: rolls back the pending echo row, sets `asking_in_flight = 0`, updates account state if `SignedOut`, and surfaces the typed error on the session.
3. **Deterministic History Merge & Streaming Diffs**:
   - First sync fetches up to `FIRST_READ = 200` messages (downloading inline media only for the newest `12` messages to avoid startup bandwidth bursts; older attachments remain lazy links/cards).
   - Incremental sync fetches `NEXT_READ = 50`; if none of the returned IDs overlap `cloud_assistant_seen_messages`, automatically widens once to `FIRST_READ = 200` to close the gap.
   - Each remote message reconciles by `remote_message_id`:
     - Unseen user message matching an active `PendingEcho` (`client_ref` match first, else `normalized_text_sha256`) -> binds to the existing local timeline item without creating a duplicate bubble.
     - Unseen user message with no matching echo -> appends timeline item stamped with `CloudAssistantMessageOrigin::ExternalApp`.
     - Existing `remote_message_id` whose `content_hash` changed (streaming growth, subtask step completion) -> emits in-place timeline item update.
     - Unseen assistant message arriving after an already-settled turn with `asking_in_flight == 0` -> stamped `CloudAssistantMessageOrigin::CloudProactive`, emits `BotEvent::CloudAssistantProactiveMessage`, updates unread badges, and forwards to bound IM channels when `receive_proactive == 1`.
4. **Turn Settlement Ladder**:
   - When `read.working == Some(true)`: keep polling (`turn_poll_ms`, tapering to `3 * turn_poll_ms` after 3 minutes).
   - When `read.working == Some(false)`: settle once `arrived == true`, `2` consecutive `false` reads occur, and either a reply landed or `NOTICE_MS (20s)` elapsed since send.
   - When `read.working == None`: settle after a non-streaming reply stays quiet for `QUIET_MS (6s)`, or hard-cap quiet timeout `SILENT_MS (10m)` / active stall cap `STALL_MS (30m)` while continuing background polling so late replies still appear.
5. **Background Idle Loop & Anti-Wake**:
   - Every `idle_poll_ms` (default `45s`, exponential backoff `10s -> 5m` on transient errors), the engine checks `receive_proactive`:
     - Calls `connector.check_asleep()` first; if `true`, skips conversation reads for this tick.
     - Otherwise syncs open sessions plus up to `5` most recently active conversations within a 14-day window.
     - Discovered approvals immediately bubble into `Needs you` even while the chat window is closed.

---

## 6. Phase 1: Cross-Bot Handoff & Security Guardrails

### 6.1 Local Bot / Agent Tools (`crates/desktop-runtime` & `crates/agent`)

Local Bots (and top-level user coding sessions when explicitly enabled) receive two bounded host tools:

1. **`vibex_bot_list_cloud_assistants()`**:
   - Returns only non-paused, non-advisory-disabled Cloud Assistants with `{ botId, slug, name, description, connectorName, state, capabilities }`.
   - Never returns private conversation histories, account emails, or credentials.
2. **`vibex_bot_handoff_cloud_assistant(request)`**:
   - Inputs: `target_cloud_bot_id`, `title` (<= 120 chars), `prompt` (<= 16 KiB), `context_summary` (<= 8 KiB), `attachments` (optional explicit image refs), `conversation_mode` (`primary` | `new_if_supported`).
   - Rejects calls from nested cloud handoffs (prevents delegation loops) and rejects any file-path attachment references outside explicit image bytes.

### 6.2 Four-Gate Security Pipeline

1. **Gate 1 — Outbound Secret Redaction (`crates/bot/src/redaction.rs`)**:
   - Every handoff `prompt` and `context_summary` is scanned with `find_secret_matches` BEFORE dispatch.
   - If any secret matches:
     - **Always blocks automatic dispatch**, regardless of `cloud_assistant_handoff_grants.auto_approve_handoff`.
     - Pre-masks matched substrings, sets `redaction_warning = 1`, and routes the handoff to owner `Needs you` (`ApproveHandoffSend`) so the owner can inspect, edit, or decline.
2. **Gate 2 — Owner Outbound Consent**:
   - If the request was initiated autonomously by a Bot (without an explicit owner `@CloudBot` mention) AND `(source_bot_id, target_account_id)` does not hold `auto_approve_handoff == 1`:
     - Reserves the `cloud_assistant_handoffs` row in phase `AwaitingConsent`, emits an inline `CloudAssistantHandoffCard` + `Needs you` `ApproveHandoffSend` card showing the exact outbound text, and waits for owner decision (`SendToCloud` | `SendAndAlwaysAllowForBot` | `Decline`).
   - Explicit owner `@CloudBot` invocation with zero redaction hits dispatches immediately under `Owner` authority.
3. **Gate 3 — Narrowed Runtime Approval (`must_ask` + `once_only`)**:
   - While a delegated handoff is active, any cloud approval raised on that conversation bubbles to `Needs you` with `must_ask = true` and `once_only = true` (filtering out persistent `allow_always` options so a single delegated job cannot permanently widen cloud permissions).
4. **Gate 4 — Ticket-Bound Return & Anti-Prompt-Injection Wake**:
   - When the cloud turn settles (even days later after restarts, reconciled via `BotWaitKind::CloudAssistantHandoff`):
     - An `Immediate` transaction performs CAS (`WHERE handoff_id = ? AND redeemed_at_ms IS NULL`), recording `phase = Completed` and `result_summary` (bounded to 8 KiB).
     - Wraps the returned summary in `ProvenanceEnvelope::from_cloud_assistant(account_id, connector_id, handoff_id, BotInputAuthority::InfoOnly)` after passing `escape_forged_headers`.
     - Updates the initiator's inline `CloudAssistantHandoffCard` and wakes `source_bot_id` in `source_session_id` at `InfoOnly` authority (the local Bot can summarize or propose code edits, but cannot bypass owner approval gates).

---

## 7. Phase 2: `vibex-plugin.v1` `cloudAssistants` Extension Point

To keep core Vibex clean and resilient against rapid third-party API churn, Phase 2 extends the Vibex Plugin System ([plugins.md](plugins.md)) so any cloud assistant (regional SaaS assistants, workflow platforms, enterprise internal bots, or community connectors) can be packaged, signed, installed, upgraded, and revoked independently.

### 7.1 Manifest Extension (`vibex-plugin.json`, `crates/core/src/plugin.rs`)

Add `cloudAssistants: Vec<PluginCloudAssistantContribution>` under `contributes`:

```json
{
  "contributes": {
    "cloudAssistants": [
      {
        "id": "acme-researcher",
        "displayName": "Acme Cloud Assistant",
        "icon": "assets/acme.svg",
        "auth": {
          "kind": "oauth",
          "oauthRef": "default",
          "keyHeader": null,
          "accountHelpUrl": "https://acme.example.invalid/settings/api"
        },
        "capabilities": {
          "listConversations": true,
          "createConversation": true,
          "imageInput": true,
          "attachmentDownload": true,
          "approvals": true,
          "cancelTurn": true,
          "subtasks": false,
          "asleepCheck": true,
          "liveStatusStream": false
        },
        "pollProfile": {
          "turnPollMs": 2000,
          "idlePollMs": 45000
        },
        "execution": {
          "runtime": "plugin_tool",
          "verifyAccountTool": "cloud_verify_account",
          "listConversationsTool": "cloud_list_conversations",
          "readConversationTool": "cloud_read_conversation",
          "sendMessageTool": "cloud_send_message",
          "cancelTurnTool": "cloud_cancel_turn",
          "resolveApprovalTool": "cloud_resolve_approval",
          "checkAsleepTool": "cloud_check_asleep",
          "downloadAttachmentTool": "cloud_download_attachment"
        }
      }
    ]
  }
}
```

### 7.2 Execution Backings & Sandbox Enforcement

`PluginCloudAssistantBridge` implements `CloudAssistantConnector` inside `DesktopRuntime` and supports two execution tiers already defined in `vibex-plugin.v1`:

1. **Layer 2 Headless Connector (`nsh(js)` QuickJS HTTP)**:
   - Runs in an isolated QuickJS runtime with zero filesystem access and host-enforced `capabilities.network.http` host/method/path allowlists.
   - Host injects credentials ONLY into outbound requests matching the plugin's declared `oauth` / `keyHeader` allowlisted origin (`redirect: error` enforced by host; plugin JS never reads raw API keys or refresh tokens from keychain).
2. **Layer 3 MCP-Backed Connector (Out-of-Process MCP Server)**:
   - For connectors requiring custom transports, stateful SDKs, or local helper binaries.
   - Runs with `stdioSandbox = "auto"` and an isolated per-account data directory (`<vibex_home>/cloud-assistants/<account_id>/`), NEVER receiving any project workspace path, NEVER exposing host filesystem/shell tools to the remote service, and pinned by SHA-256 checksums from the signed `.vbxpkg`.

### 7.3 Lifecycle, Permission Diff & Advisory Kill-Switch

- **Manifest permission diff**: Adding `cloudAssistants` or widening `capabilities.network.http` hosts triggers Vibex's existing `PendingApproval` upgrade review gate.
- **Disable / Uninstall**: Disabling a connector plugin pauses its bound `cloud_assistant_accounts` (preserving chat history); uninstalling transitions bound accounts to `SignedOut` and keeps read-only mirrored history until the user explicitly removes the Bot.
- **Security Advisory Kill-Switch**: When Vibex's signed advisory feed revokes a plugin version (e.g., upstream protocol break or security vulnerability), `PluginRuntimeService` marks the plugin `DisabledByAdvisory`, immediately stops all active polling/streams for its bound accounts, sets `connection_state = DisabledByAdvisory`, and surfaces a calm recovery banner with `Update plugin` / `Disconnect`.

---

## 8. Phase 3: `BotRoom` Participation, Routine Delegation & Multi-Surface Parity

### 8.1 `BotRoom` External Member Semantics (`crates/bot/src/room.rs`)

Cloud Assistant Bots may be added to multi-Bot rooms (`BotRoomRecord`) under four strict guardrails:

1. **Explicit `@mention`-only routing**: Even if a room uses `BotRoomReplyMode::Broadcast` or sticky routing, a Cloud Assistant member is invoked **ONLY** when explicitly addressed (`@CloudBot`), preventing accidental leakage of everyday local engineering chatter to third-party clouds.
2. **Never Room Lead**: `lead_bot_id` validation rejects `BotBackingKind::CloudAssistant`.
3. **Bounded Redacted Context Window**: Only the triggering message plus an optional compact summary (max `4 KiB`, passed through `crates/bot/src/redaction.rs`) is sent to the cloud conversation dedicated to that room (or primary thread when `create_conversation == false`). Secret matches block dispatch and raise a room-inline warning / `Needs you` review.
4. **Shared Checklist Compatibility**: Cloud Assistant replies remain advisory (`InfoOnly`); local Bots or owners update local `BotItem` / room checklists based on their output.

### 8.2 Scheduled Routine Delegation (`crates/desktop-runtime`)

- Cloud Assistants **never** own local `ScheduledTask` / `RoutineRun` triggers directly.
- A **Local Bot's** `RoutineRun` may invoke `vibex_bot_handoff_cloud_assistant` ONLY when:
  1. `cloud_assistant_handoff_grants.allow_in_routines == 1` for `(local_bot_id, target_account_id)` (explicitly opted in by owner in Bot Settings);
  2. Daily routine handoff count is below `max_routine_runs_day` (default `5`, hard cap `20`);
  3. Outbound payload passes `redaction.rs` with zero matches;
  4. Target account state is `Ready`.
- If any check fails, the routine step fails cleanly with a typed diagnostic (`cloud_assistant_routine_not_authorized` / `cloud_assistant_routine_budget_exceeded` / `cloud_assistant_redaction_blocked`) without blocking subsequent routine runs.

### 8.3 Remote Protocol v2 & Multi-Surface Contracts

#### `CloudAssistantBackend` Trait (`crates/vibex-backend`)

Implemented identically by `NativeBackend` (in-process) and `WebRemoteBackend` (Remote v2):

```rust
#[async_trait]
pub trait CloudAssistantBackend: Send + Sync {
    async fn list_connectors(&self) -> VibexResult<Vec<CloudAssistantConnectorSummary>>;
    async fn list_accounts(&self) -> VibexResult<Vec<CloudAssistantAccountView>>;
    async fn start_connect(&self, req: CloudAssistantConnectRequest) -> VibexResult<CloudAssistantConnectHandle>;
    async fn poll_connect(&self, connect_id: &str) -> VibexResult<CloudAssistantConnectState>;
    async fn cancel_connect(&self, connect_id: &str) -> VibexResult<()>;
    async fn disconnect_account(&self, account_id: &CloudAssistantAccountId) -> VibexResult<()>;
    async fn update_account_settings(&self, req: CloudAssistantAccountUpdateRequest) -> VibexResult<CloudAssistantAccountView>;
    async fn list_conversations(&self, account_id: &CloudAssistantAccountId) -> VibexResult<Vec<CloudAssistantConversationView>>;
    async fn open_conversation(&self, req: CloudAssistantOpenConversationRequest) -> VibexResult<CloudAssistantOpenConversationResult>;
    async fn retry_sync(&self, account_id: &CloudAssistantAccountId) -> VibexResult<()>;
    async fn resolve_approval(&self, req: CloudAssistantResolveApprovalRequest) -> VibexResult<()>;
    async fn resolve_handoff_consent(&self, req: CloudAssistantResolveHandoffConsentRequest) -> VibexResult<()>;
    async fn update_handoff_grant(&self, req: CloudAssistantHandoffGrantRequest) -> VibexResult<()>;
}
```

- **Bounded payloads**: `list_accounts` and `list_conversations` return metadata summaries only (zero timeline items), respecting Remote v2 frame ceilings.
- **Live events**: Published on `bot_events.v1` (`CloudAssistantAccountUpdated`, `CloudAssistantHandoffUpdated`, `CloudAssistantApprovalUpdated`, `CloudAssistantProactiveMessage`), filtered strictly to same-owner clients (`PeerBotOnly` linked peers NEVER receive Cloud Assistant events).
- **IM Channels (`crates/im-channel`)**:
  - When a Cloud Assistant Bot (or a Local Bot receiving a handoff result) is bound to a Lark or Telegram channel:
    - Proactive cloud replies forward as normal Bot messages (suppressed if `receive_proactive == 0`).
    - Pending `ApproveCloudAction` and `ApproveHandoffSend` items reuse `service_approvals.rs` interactive approval cards (`Allow once` / `Deny`), respecting `once_only` and `must_ask`.

---

## 9. Error Taxonomy (`crates/core/src/error.rs`)

| Wire Error Code | Class | Retryable | Meaning & Recovery |
| --- | --- | --- | --- |
| `cloud_assistant_coding_unsupported` | Validation | No | Attempted coding session, worktree, terminal, or runtime switch on a Cloud Assistant Bot. |
| `cloud_assistant_auth_required` | Auth | No | Account signed out or token revoked; prompt owner to reconnect. |
| `cloud_assistant_invalid_key` | Auth | No | Supplied API key rejected during `verify_account`. |
| `cloud_assistant_duplicate_account` | Conflict | No | Same `(connector_id, remote_account_id)` already connected; surface existing Bot. |
| `cloud_assistant_unreachable` | Transport | Yes | Upstream timeout / 5xx / DNS outage; sync engine backs off automatically. |
| `cloud_assistant_rate_limited` | RateLimit | Yes | Upstream 429; honors `Retry-After` or exponential backoff. |
| `cloud_assistant_unknown_outcome` | Transport | **No (do not replay)** | Ambiguous send failure after dispatch; reconcile via history read before user resends. |
| `cloud_assistant_redaction_blocked` | Security | No | Outbound text matched secret pattern; forced into manual review. |
| `cloud_assistant_handoff_consent_required` | Policy | No | Autonomous handoff held in `AwaitingConsent` pending owner decision. |
| `cloud_assistant_ssrf_blocked` | Security | No | Attachment URL resolved to private/loopback/non-HTTPS host. |
| `cloud_assistant_advisory_disabled` | Security | No | Connector plugin suspended by signed security advisory. |
| `cloud_assistant_routine_not_authorized` | Policy | No | Routine attempted handoff without `allow_in_routines` grant. |
| `cloud_assistant_routine_budget_exceeded` | RateLimit | No | Daily routine delegation cap reached. |

---

## 10. Verification Plan & Required Test Matrix

1. **Unit & Domain Policy Tests (`crates/core`, `crates/bot`, `crates/db`)**:
   - SQLite migration `v114 -> v115/116/117` idempotency and backup/restore missing-keychain downgrade to `SignedOut`.
   - Concurrent `Immediate` transaction stress test (simultaneous send + background poll + approval resolution -> zero `database is locked` errors).
   - Redaction gate tests verifying secrets always force `ApproveHandoffSend` even when `auto_approve_handoff == 1`.
   - Guardrail tests verifying Cloud Assistant Bots reject coding worker dispatch, `Bot 互联` export, room lead election, and unmentioned room broadcasts.
2. **Sync Engine & Mock-Server Contract Tests (`crates/desktop-runtime`)**:
   - Deterministic mock HTTP server exercising `builtin:manus`: connect, duplicate detection, multi-conversation open, text+image send, subtask expansion, `Allow once`/`Deny` confirmation, `ExternalAppRequired` notice, SSRF redirect rejection (private IP / HTTP downgrade / >5 hops / >20 MiB).
   - **Crash & ambiguous-send tests**: simulate `UnknownOutcome` timeout -> assert zero automatic retry and clean echo match on next read; simulate mid-turn process restart (`asking_in_flight = 1`) -> assert seamless turn settlement without duplicate timeline entries.
   - **Anti-wake & proactive tests**: verify `check_asleep() == true` performs zero `read_conversation` calls; verify unsolicited remote reply marks `CloudProactive` and emits unread/IM notification.
   - **Handoff round-trip & anti-injection**: verify CAS ticket redemption fires once, forged headers in cloud replies are escaped under `InfoOnly`, and 72h expiration transitions cleanly to `Expired`.
3. **Phase 2 Plugin Connector Tests (`crates/config-switch`, `crates/desktop-runtime`)**:
   - Manifest validation rejects missing required handler tools or wildcard unauthenticated secret forwarding.
   - Advisory kill-switch immediately terminates polling loops and flips linked accounts to `DisabledByAdvisory`.
4. **Cross-Surface & Gate Verification**:
   - Remote v2 round-trip tests (`WebRemoteBackend` -> `RemoteGateway` -> `DesktopRuntime`) with bounded frame sizes.
   - `cargo test -p vibex-core -p vibex-db -p vibex-bot -p vibex-desktop-runtime -p vibex-im-channel --locked`
   - `pnpm check:rust && pnpm check:licenses && pnpm check:mobile-native`
