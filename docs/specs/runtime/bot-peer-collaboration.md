# Vibex Bot Peer Link & Collaboration Engineering Specification

- **Status**: Implemented Engineering Contract
- **Product Naming**: User-facing feature name is **Bot Link** (`Bot 互联` / `Bot 互聯`) with four plain-language permission presets: **Off** (`不互联` / `不互聯`), **Relay Only** (`只传话` / `只傳話`), **Review First** (`先审后发` / `先審後發`), and **Trusted Link** (`信任互联` / `信任互聯`).
- **Authority**: `DesktopRuntime` (`crates/desktop-runtime`) via `crates/core`, `crates/bot`, `crates/db`, `crates/remote`, `crates/vibex-remote-client`, and `crates/vibex-backend`
- **Related specs**:
  - [Architecture Baseline](../../architecture/baseline.md)
  - [Remote Protocol](remote-protocol.md)
  - [Remote Pairing](remote-pairing.md)
  - [Remote Relay](remote-relay.md)
  - [Agent Session Protocol](agent-session-protocol.md)
  - [Database](database.md)
  - [Error Handling](error-handling.md)
  - [Vibex Bot Peer Link & Collaboration Surface Specification](../surfaces/bot-peer-collaboration.md)

---

## 1. Scope, Positioning & Ownership Invariants

Vibex already ships single-owner cross-instance Bot orchestration (`peer_instances`, `bot_remote_grants`, `bot_remote_delegations`, `RemoteDeviceRole::PeerInstance`, `PeerTrustTier::RestrictedPeer`, `PeerCollaborationEnvelope`, `ReceivePeerCollaboration`, `ExecuteRemoteRoomTurn`, and `bot_events.v1`). That baseline was built primarily for **one operator orchestrating their own remote machines** (`PeerTrustTier::SameOwner`).

**Bot Link (`Bot 互联`)** extends that foundation into **peer-to-peer Bot collaboration across separate Vibex runtimes** — over direct LAN TLS (including zero-config LAN bootstrap), Tailnet, or self-hosted zero-knowledge E2EE Relay (`apps/relay-server`).

The goal is **not** a thin IM Q&A relay. Because each paired Bot connects to its own local workspaces, Git repositories, PRs, memory, and tools, Bot Link enables **bounded agent-to-agent collaboration while strictly preserving each runtime's local security boundary**:

1. **Direct Q&A & Two-Stage Ask-Owner**: Ask a linked peer's Bot directly, or have the peer Bot escalate to its owner via `Needs you` when it does not know or needs confirmation, then deliver the owner-approved answer back.
2. **Bounded Multi-Turn Negotiation**: Allow two linked Bots in `TrustedAuto` mode to exchange bounded read-only turns (e.g., comparing frontend/backend API schemas, correlating cross-service logs, aligning release checklists) and surface one converged proposal to both owners.
3. **Zero-Privilege-Escalation Task Handoff**: Propose a scoped collaboration task to a linked peer; once the receiving owner explicitly claims it in `Needs you`, **their own Bot executes the coding work under their own local authority**, and automatically pushes status/PR completion back to the requester.
4. **Federated Multi-Peer `BotRoom` + Shared Checklist**: Upgrade a multi-party topic into a host-anchored cross-instance `BotRoom` where linked Bots collaborate via `@mention` handoffs and update a shared collaboration checklist.

### 1.1 Architectural & Ownership Invariants

1. **Single authority per runtime (`DesktopRuntime`).**
   - Each participant's `DesktopRuntime` (Desktop app or headless `vibex-server`) remains the sole authority for its own workspaces, files, Git, secrets, Bots, `BotItem`s, and outbound egress decisions.
   - `apps/relay-server` stays zero-knowledge encrypted frame transport only and never inspects collaboration payloads, rosters, or permissions.
2. **Strict separation between `SameOwner` remote devices and `RestrictedPeer` Bot Links.**
   - Pairing a personal cloud/GPU host for remote coding (`SameOwner`) and adding an external Bot Link (`RestrictedPeer`) MUST use separate pairing scopes, permission ceilings, and UI surfaces.
   - A `RestrictedPeer` Bot Link MUST NEVER inherit `ReadProject`, `ReadAgentSession`, file/Git/terminal RPCs, or `DesktopPeerPool` `SameOwner` defaults.
3. **Acyclic crate dependency graph.**
   - `crates/core` owns shared peer link DTOs, preset enums, and wire contracts.
   - `crates/bot` owns pure domain policy evaluation (preset resolution, authority downgrading, egress redaction checks, hop/round/cycle guards).
   - `crates/desktop-runtime` consumes `PeerRuntimePool` via trait injection from host binaries (`apps/desktop`, `apps/server`) and NEVER directly depends on `crates/vibex-remote-client`.
4. **Host-anchored rooms and local-first ledgers.**
   - Federated `BotRoom`s remain strictly host-anchored (single writer at the room host; no multi-master SQLite merge).
   - Every cross-instance Bot Link collaboration ticket is persisted durably in SQLite on **both** the initiator (`bot_remote_delegations`) and responder (`bot_peer_inbound_collaborations`), surviving restarts and reconnects.
5. **Explicit non-goals (M1–M4).**
   - No central public directory, social-graph requirement, or unauthenticated public Bot discovery.
   - No direct remote file editing, terminal execution, or workspace read across peer boundaries.
   - No multi-master synchronization of Bot memory or private chat transcripts.

---

## 2. Four-Tier Permission Presets & Non-Negotiable Engine Guardrails

Vibex Bot prioritizes simplicity over configuration sprawl. Complex ingress ACLs, execution constraints, and egress approval rules are collapsed into **four plain-language presets** (`BotPeerLinkPreset`), mirroring the UX grammar of `BotAutonomyPreset`.

### 2.1 `BotPeerLinkPreset` Definition (`crates/core/src/peer.rs`)

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotPeerLinkPreset {
    /// 不互联 / Off: Hidden from all linked peers; rejects every inbound Bot Link request.
    #[default]
    Off,
    /// 只传话 / Relay Only: Accepts questions/handoffs and forwards directly to owner's `Needs you`;
    /// never reads local context or drafts autonomous answers.
    RelayOnly,
    /// 先审后发 / Review First (recommended default when linking): Runs read-only inspection in an
    /// isolated peer thread and drafts a reply/proposal into owner's `Needs you` for explicit send approval.
    ReviewBeforeSend,
    /// 信任互联 / Trusted Link: Allows bounded read-only auto-replies and multi-turn negotiation within
    /// allowlisted work scopes (with mandatory secret redaction); escalates to `Needs you` whenever
    /// out-of-scope, uncertain, redaction-triggered, or proposing local writes / task claim.
    TrustedAuto,
}
```

### 2.2 Preset Resolution & Behavior Matrix

Effective preset for an inbound request from linked peer `P` to local Bot `B` is resolved deterministically as:

1. If `B.peer_link_preset == Off` → **always reject (`peer_bot_access_denied`)**, regardless of per-peer overrides.
2. Else if an explicit per-peer override `(B, P)` exists → use that override (including `Off` to block a specific peer from Bot `B`).
3. Else → `min(B.peer_link_preset, P.default_peer_link_preset)` (conservative floor: never exceeds either the Bot's ceiling or the peer link's default tier).

| Preset | Discoverable by Linked Peer | Read-Only Context Access | Multi-Turn Negotiation | Egress Policy (B → A) | Task Handoff (`Handoff`) |
| --- | --- | --- | --- | --- | --- |
| **`Off`** (`不互联`) | No | None | Forbidden | Forbidden | Rejected |
| **`RelayOnly`** (`只传话`) | Yes | None (no workspace/memory read) | Forbidden (`max_rounds = 1`, human reply only) | 100% owner-authored via `Needs you` | Surfaces as owner-only claim card |
| **`ReviewBeforeSend`** (`先审后发`) | Yes | Isolated `PeerConsult` thread; allowlisted work memory & read-only project summaries only | Single-round draft per owner approval | Bot drafts reply/proposal → owner clicks `Send to <Peer>` / edits / declines | Bot summarizes scope → owner clicks `Claim & run with my Bot` or declines |
| **`TrustedAuto`** (`信任互联`) | Yes | Isolated `PeerConsult` thread; allowlisted work memory & read-only workspace inspection | Allowed up to `max_rounds` (default `5`, hard cap `8`) within read-only scope | Auto-send when in-scope & redaction-clean; auto-escalates to `Needs you` on uncertainty, redaction hit, or decision needed | Auto-aligns scope across turns → local code mutation / PR still requires owner claim in `Needs you` |

### 2.3 Four Non-Negotiable Engine Guardrails (Not User-Configurable)

Regardless of which preset a user selects (even `TrustedAuto`), the runtime enforces four hard invariants:

1. **Zero Whole-Machine Read**: Linked peer credentials hold `PeerBotOnly` at the gateway — never `ReadProject`, `ReadAgentSession`, file/Git/terminal access, or Provider reads.
2. **Zero Remote Write**: Peer-originated turns always execute with `BotInputAuthority::InfoOnly` (`ProvenancePolicy::can_dispatch_code_mutation == false`, `can_write_instruction_memory == false`, `can_auto_approve == false`). Local code edits or PRs happen **only** after the receiving human owner explicitly claims a task under their own `Owner` authority.
3. **Zero Main-Chat Context Bleed**: Inbound Bot Link requests execute inside an isolated `BotSessionKind::PeerConsult` session (never `bot.home_session_id`), preventing accidental leakage of private owner chat history.
4. **Mandatory Redaction + Return-Path Anti-Injection**: Automated outbound replies MUST pass `crates/bot/src/redaction.rs` (`find_secret_matches`). Any secret match blocks auto-send and forces owner review. Returned payloads arriving at the initiator MUST be ticket-verified and wrapped in `ProvenanceEnvelope::from_peer_bot(..., BotInputAuthority::InfoOnly, ...)` with `escape_forged_headers` before waking the initiator Bot.

---

## 3. Four-Layer Bilateral Zero-Trust Security Architecture

### 3.1 Layer 1: Transport & Gateway Isolation (`crates/core`, `crates/remote`)

1. **New scoped permission level (`RemoteDevicePermissionLevel::PeerBotOnly`)**:
   - Extend `RemoteDevicePermissionLevel` with `PeerBotOnly` (below `ReadOnly`).
   - Update `remote_device_action_allowed` (`crates/core/src/remote_v2.rs`):
     - `(RemoteDeviceRole::PeerInstance, RemoteDevicePermissionLevel::PeerBotOnly)` permits **only** `RemoteActionClass::PeerBotCollaborate` (and tenant-filtered `bot_events.v1` stream).
     - It MUST deny `ReadProject`, `ReadAgentSession`, `ResolvePermission`, `ResolveElicitation`, `MutateAgentSession`, `PeerDelegation`, and all admin/provider/file/git/terminal actions.
2. **Bot Link Pairing Flow (Desktop + Headless Server)**:
   - Pairing an external peer ALWAYS mints a `RemoteDeviceRole::PeerInstance` grant at `RemoteDevicePermissionLevel::PeerBotOnly` and registers `peer_instances.trust_tier = PeerTrustTier::RestrictedPeer`.
   - Desktop supports both one-click LAN discovery handshakes (zero-config application-encrypted LAN bootstrap or direct HTTPS LAN pairing with 6-digit verification code approval) and one-time 10-minute pairing codes / QR links over LAN TLS, Tailnet, or E2EE Relay.
   - Desktop `DesktopPeerPool` (`apps/desktop/src/peer_pool_adapter.rs`) reads `trust_tier` from `peer_instances` (never hard-coding `SameOwner`) and maintains linked peer connections separately from the operator's personal remote development runtimes (`RuntimeConnectionPool`).
   - **One-way / NAT-friendly transport**: Peer A connecting outbound to Peer B (via LAN Pinned TLS or B's E2EE Relay room) receives real-time collaboration state updates over that **same established connection** via `bot_events.v1` (`BotEvent::PeerCollaborationUpdated`), eliminating any requirement for B to open an inbound reverse connection back to A behind NAT. When B *also* holds an outbound link to A, `ReceivePeerCollaborationResult` acts as an optional fast-path push; both paths share identical idempotency keys.

### 3.2 Layer 2: Request Ingress ACL, Isolation & Budgets (`crates/bot`, `crates/desktop-runtime`)

1. **Outbound Initiation Policy (Initiator A)**:
   - Explicit owner prompt mentioning or naming a linked peer Bot dispatches directly when A has an active link to that peer.
   - Autonomous Bot-initiated peer contact (without explicit owner authority) checks `confirm_before_autonomous_ask`:
     - Default (`true`): persists an actionable inline `BotOfferCard` (`kind = "peer_autonomous_ask_confirm"`) on the initiator Bot's session and rejects autonomous dispatch until the owner clicks `发送询问`, which executes via `accept_offer` under `BotInputAuthority::Owner`.
     - Optional per-peer opt-in (`false`): allows autonomous consults for trusted links.
2. **Inbound Discovery & Admission (Responder B)**:
   - `ListDiscoverablePeerBots` accepts the gateway-verified `origin_instance_id` and returns **only** unarchived Bots whose effective preset for that caller is `!= BotPeerLinkPreset::Off`.
   - `ReceivePeerCollaboration` evaluates effective preset before creating any item or waking any Bot; if `Off`, returns `peer_bot_access_denied` without revealing whether the Bot exists.
3. **Isolated `BotSessionKind::PeerConsult` Execution**:
   - `BotSessionKind::PeerConsult` (`external_ref = Some("peer:{origin_instance_id}:{trace_id}")`) isolates peer interactions from `home_session_id`.
   - Prompt assembly includes Bot persona summary + explicitly allowlisted work memory topics / read-only workspace boundaries (`allowed_project_ids`), while excluding `home_session_id` transcript history and private memory topics.
4. **Rate Limits & Loop Prevention**:
   - Per `(origin_instance_id, target_bot_id)` sliding-window rate limit (default: 20 requests / hour, burst 5; returns retryable `peer_rate_limited`).
   - `PeerCollaborationEnvelope` hop limit (default `3`, hard cap `5`) and `visited_nodes` cycle check remain enforced.
   - Multi-turn negotiation enforces a separate `round_index <= max_rounds` counter (default `5`, hard cap `8`) scoped to a `collaboration_id`.

### 3.3 Layer 3: Response Egress Gate (Responder B → Initiator A)

Every outbound reply or consensus proposal from Bot B passes through a single host-enforced `PeerEgressGate`:

1. **Secret Redaction Check**:
   - Run `crates/bot/src/redaction::find_secret_matches` over the candidate outbound text and structured summary.
   - If any secret rule matches:
     - Under `TrustedAuto`: **block auto-send immediately**, persist candidate with redaction warning, record a redacted audit event, and escalate to owner's `Needs you` for manual sanitization or decline.
     - Under `ReviewBeforeSend` / `RelayOnly`: pre-mask matched substrings in the draft editor and display an inline warning banner before the owner can click `Send`.
2. **Preset Egress Enforcement**:
   - `RelayOnly`: Bot never generates an autonomous egress reply; only owner-submitted `ResolvePeerInboundAction::SendReply` may transmit.
   - `ReviewBeforeSend`: Bot output transitions inbound collaboration to `DraftReady` and surfaces a `Needs you` review card; nothing leaves B's runtime until owner explicitly submits `SendReply`.
   - `TrustedAuto`:
     - Clean in-scope reply transmits directly and logs to B's `来访记录` (Visit Log) and redacted audit log.
     - If Bot invokes `vibex_bot_peer_escalate_owner(...)` (uncertain, out-of-scope, decision needed, or handoff claim) → transitions to `AwaitingOwnerReply` and surfaces `Needs you` to owner B.
3. **Explicit Recipient & Non-Leak Decline**:
   - Owner actions in `Needs you` are typed and unambiguous:
     - `SendReply { text }` → sends owner-confirmed reply to the requesting peer;
     - `KeepInternalOnly { note }` → appends note to local `PeerConsult` session without sending anything externally;
     - `ApproveConsensus` / `ApproveConsensusPlanOnly` / `RequestConsensusChanges { feedback }` → approves consensus (with or without immediate local kickoff) or returns structured modification feedback into negotiation;
     - `ClaimHandoff { run_immediately, target_project_id }` → claims a task locally under `Owner` authority;
     - `Decline { polite_note }` → sends a neutral `Declined` outcome without exposing online presence, internal rejection reasons, or local context.

### 3.4 Layer 4: Return-Path Verification & Anti-Prompt-Injection Wake (Initiator A)

1. **Ticket-Bound Redemption**:
   - `ReceivePeerCollaborationResult` (and `BotEvent::PeerCollaborationUpdated` ingestion in `PeerEventPump`) MUST verify:
     1. A matching row exists in local `bot_remote_delegations` by `(trace_id, idempotency_key)`;
     2. The row is non-terminal (`Dispatching`, `Running`, `BlockedApproval`, `Disconnected`);
     3. The gateway-stamped `verified_origin_instance_id` equals `row.instance_id` AND `from_bot_id` equals `row.target_bot_id`.
   - **Never trust remote `callback_session_ref` or `to_bot_id`**. Always route delivery strictly using `row.parent_session_id` and `row.bot_id` from the local ledger.
   - Reject unmatched, mismatched, or already-terminal tickets with `peer_collaboration_ticket_invalid` (logged to redacted audit, zero timeline mutation).
2. **Tenant-Scoped Status & Event Isolation**:
   - `GetPeerCollaborationStatus` verifies that the requested `(trace_id, idempotency_key)` record's `origin_instance_id == verified_origin_instance_id`; otherwise returns `found: false`.
   - `bot_events.v1` stream subscriptions for `PeerBotOnly` / `RestrictedPeer` connections pass through a gateway filter that forwards **only** `BotEvent::PeerCollaborationUpdated` and federated room turn frames explicitly targeted to that authenticated `verified_origin_instance_id`. All other local `BotEvent`s (`NeedsYouUpdated`, `BotUpdated`, local status ticks) are dropped at the gateway.
3. **Safe Wake of Initiator Bot**:
   - Intermediate milestones (`AwaitingOwnerReply`, `DraftReady`, `Negotiating`, `ClaimedWorking`) update the local ledger and inline Collaboration Card without wasting an LLM wake turn.
   - Terminal settlement atomically redeems the ticket via CAS, wraps the bounded payload (max 8 KiB) in `ProvenanceEnvelope::from_peer_bot(..., "peer_collab_result", BotInputAuthority::InfoOnly, ...)` with `escape_forged_headers`, and actively wakes `row.bot_id` in `row.parent_session_id`.

---

## 4. Collaboration Modes & Durable State Machines

### 4.1 Unified Collaboration Lifecycle (`PeerCollaborationPhase`)

```text
                       ┌──────────────────┐
                       │   Dispatching    │ (A reserves local ticket with idempotency_key)
                       └────────┬─────────┘
                                │ RPC delivered (or queued while offline)
                                ▼
                       ┌──────────────────┐
           ┌───────────┤     Running      │ (B runs isolated PeerConsult turn)
           │           └───┬────┬────┬────┘
           │               │    │    │
   TrustedAuto in-scope    │    │    │ TrustedAuto multi-turn (round < max_rounds)
   & redaction-clean       │    │    ▼
           │               │    │  ┌──────────────────┐
           │               │    │  │   Negotiating    │◄──► bounded read-only rounds (B ↔ A)
           │               │    │  └────────┬─────────┘
           │               │    │           │ converged / round budget hit
           │               │    ▼           ▼
           │               │  ┌─────────────────────────┐
           │               │  │ DraftReady / Consensus  │ (Needs you: ReviewBeforeSend or
           │               │  │    AwaitingOwnerReply   │  RelayOnly / Escalated / Claim Handoff)
           │               │  └───┬──────────┬──────────┘
           │               │      │          │
           │     Owner claims     │          │ Owner confirms reply / consensus
           │     Handoff task     │          │
           │               ▼      │          │
           │        ┌─────────────┴──┐       │
           │        │ ClaimedWorking │       │ (B's own Bot runs locally under B's Owner authority)
           │        └───────┬────────┘       │
           │                │ local work done│ (optional review before sync)
           ▼                ▼                ▼
     ┌───────────────────────────────────────────────┐
     │ Completed │ Declined │ Canceled │ Expired (TTL)│  (Terminal; ticket redeemed once)
     └───────────────────────────────────────────────┘
```

### 4.2 Mode 1: Consult & Two-Stage Ask-Owner

1. Initiator A invokes `vibex_bot_message_peer(mode="consult", target="@peer/bot", ...)`, reserving a `bot_remote_delegations` row with a `24h` default TTL (`expires_at_ms`).
2. Responder B persists a `bot_peer_inbound_collaborations` row keyed by `(origin_instance_id, trace_id, idempotency_key)` and resolves `effective_preset`:
   - `RelayOnly`: immediately creates a `NeedsYou` `BotItem` linked to `inbound_collab_id`, sets phase to `AwaitingOwnerReply`, and emits `BotEvent::PeerCollaborationUpdated(AwaitingOwnerReply)` back to A.
   - `ReviewBeforeSend`: wakes Bot B in an isolated `PeerConsult` session. Bot B inspects allowlisted context and drafts a response; the host transitions phase to `DraftReady`, creates a `NeedsYou` review item with the redacted draft, and notifies A.
   - `TrustedAuto`: wakes Bot B in `PeerConsult`. Direct redaction-clean replies settle to `Completed` immediately; `vibex_bot_peer_escalate_owner` or redaction hits escalate to `NeedsYou`.
3. Owner B resolves the `NeedsYou` card via `ResolvePeerInboundAction` (`SendReply`, `KeepInternalOnly`, or `Decline`).

### 4.3 Mode 2: Bounded Multi-Turn Negotiation (`Negotiate`)

1. Initiator A starts `mode="negotiate"` with a structured goal, redacted context, and `max_rounds` (clamped to `1..=8`, default `5`).
2. Under `TrustedAuto`, Bot A and Bot B exchange bounded read-only turns (`<= 4 KiB` per turn, `<= 32 KiB` total).
3. Negotiation converges via `vibex_bot_peer_propose_consensus` into `AwaitingConsensusApproval` (`Needs you` card on both owners, supporting `ApproveConsensus`, `ApproveConsensusPlanOnly`, `RequestConsensusChanges { feedback }`, and `Decline`), or terminates cleanly on round cap / stall breaker.

### 4.4 Mode 3: Cross-Instance Task Handoff (`Handoff`)

1. Initiator A sends `mode="handoff"` with title, scope summary, and acceptance criteria.
2. On Responder B, **every non-`Off` preset (including `TrustedAuto`) requires explicit human owner acceptance** before any local write, code edit, or Worker spawn occurs (`ClaimHandoff { run_immediately, target_project_id }` or `Decline`).
3. Once claimed locally under B's `Owner` authority, completion of B's `BotItem` automatically syncs a redacted delivery summary (and optional `linked_pr_url`) back to A.

### 4.5 Mode 4: Host-Anchored Federated `BotRoom` + Shared Checklist

1. Any active 1-on-1 collaboration card can be promoted via `PromotePeerCollaborationToRoom`, creating a Host-Anchored `BotRoom` seeded with the collaboration summary and `QualifiedBotRef` members.
2. Each remote Bot member executes room turns via `ExecuteRemoteRoomTurn` governed by that member's effective `BotPeerLinkPreset` for the room host:
   - `TrustedAuto`: replies directly in-stream (read-only `InfoOnly`, redacted).
   - `ReviewBeforeSend` / `RelayOnly`: holds the turn in the remote owner's `Needs you` (`held_for_review = true`), persists an inbound record with `trace_id = "room:<room_id>:<turn_id>"`, and causes the Host to track the pending ticket on `bot_events.v1`. Once the remote owner clicks `SendReply`, the confirmed reply is automatically posted back into the Host `BotRoom`!
3. **Shared Collaboration Checklist (`bot_room_shared_items`)**:
   - Stored authoritatively at the Room Host (one-writer invariant).
   - Remote Bots propose status updates inside their structured room turn reply; the Room Host validates assignee ownership and persists them.

---

## 5. Domain Contracts, Persistence & Protocol Extensions

### 5.1 Core Types (`crates/core/src/peer.rs` & `crates/core/src/bot.rs`)

- `BotPeerLinkPreset`: `Off` | `RelayOnly` | `ReviewBeforeSend` | `TrustedAuto`
- `PeerCollaborationMode`: `Consult` | `Negotiate` | `Handoff` | `Status`
- `PeerCollaborationPhase`: `Dispatching` | `Running` | `Negotiating` | `DraftReady` | `AwaitingOwnerReply` | `AwaitingConsensusApproval` | `ClaimedQueued` | `ClaimedWorking` | `Completed` | `Declined` | `Canceled` | `Expired` | `Failed`
- `ResolvePeerInboundAction`:
  - `SendReply { text }`
  - `KeepInternalOnly { note }`
  - `ApproveConsensus`
  - `ApproveConsensusPlanOnly`
  - `RequestConsensusChanges { feedback }`
  - `ClaimHandoff { run_immediately, target_project_id }`
  - `Decline { polite_note }`
- `RemoteRoomTurnReply`: includes `held_for_review: bool` and `shared_item_updates: Vec<BotRoomSharedItemProposal>`.

### 5.2 SQLite Forward Migration (`crates/db/src/peer.rs`, migration `111`)

- Extends `bots` with `peer_link_preset` (`'off'`), `peer_instances` with `default_peer_link_preset` and `confirm_before_autonomous_ask`, and `bot_remote_delegations` with `collab_phase`, `round_index`, `max_rounds`, `turns_json`, `consensus_json`, and `expires_at_ms`.
- Adds `bot_peer_link_overrides`, `bot_peer_inbound_collaborations`, and `bot_room_shared_items`.

### 5.3 Remote v2 Capability, RPC & MCP Tools

- Capability `REMOTE_CAPABILITY_PEER_COLLAB_V2 = "peer_collab.v2"` alongside `bot_events.v1` tenant-scoped `PeerCollaborationUpdatedEvent`.
- MCP tools in `crates/desktop-runtime/src/vibex_use`:
  - `vibex_bot_message_peer` (`mode`, `maxRounds`)
  - `vibex_bot_peer_escalate_owner`
  - `vibex_bot_peer_propose_consensus`

---

## 6. Failure, Offline, Disconnect, Audit & Error Matrix

| Scenario | Wire / Domain Error or State | Required Behavior |
| --- | --- | --- |
| Target Bot preset is `Off` or caller blocked | `peer_bot_access_denied` | Reject closed without revealing Bot existence; write redacted audit event |
| Linked peer attempts `ReadProject` / `ReadAgentSession` / file RPC | `remote_permission_denied` | Rejected at `RemoteGateway` before reaching runtime services |
| Outbound auto-reply matches secret regex (`redaction.rs`) | Phase → `DraftReady` (`redaction_warning` set) | Block automated egress; escalate to owner's `Needs you` with masked preview; write redacted audit event |
| Responder offline when request sent | Phase → `Dispatching` / `Disconnected` | Show explicit offline state in Collaboration Card; auto-reconcile on reconnect |
| Duplicate or forged `ReceivePeerCollaborationResult` | `peer_collaboration_ticket_invalid` | Verify against local `bot_remote_delegations`; reject & log redacted audit |
| Multi-turn negotiation loops or hits `max_rounds` | Phase → `AwaitingConsensusApproval` or `Failed` | Stop autonomous turns deterministically; summarize progress for both owners |
| Inbound collaboration unanswered past TTL (default `24h`) | Phase → `Expired` | Close local & remote tickets cleanly; expire stale `Needs you` cards |
| Either side disconnects Bot Link mid-collaboration | Phase → `Canceled` | Cascade-cancel active outbound delegations, remote approvals, active inbound collaborations & linked `NeedsYou` items; revoke paired `remote_devices` credential; persist redacted `remote_audit_logs` entry |

All Bot Link pairing, disconnection, device revocation, preset/override updates, autonomous ask confirmations, redaction holds, owner resolutions, and rejected security probes are recorded in `remote_audit_logs` after passing through `evaluate_peer_egress_redaction` (never storing private keys, auth tokens, or unredacted secrets).

---

## 7. Implementation Milestones & Verification Gates

| Milestone | Scope | Verification Gate |
| --- | --- | --- |
| **M1: Security Hardening & 4 Presets** | `PeerBotOnly` gateway role, `BotPeerLinkPreset` (`Off` / `RelayOnly` / `ReviewBeforeSend` / `TrustedAuto`), SQLite migration `111`, inbound ACL + `BotSessionKind::PeerConsult` isolation, strict ticket-bound callback + `bot_events.v1` tenant filter | `cargo test -p vibex-core -p vibex-bot -p vibex-remote -p vibex-desktop-runtime` |
| **M2: Two-Stage Ask-Owner & Review-First Loop** | Persistent `bot_peer_inbound_collaborations`, `AwaitingOwnerReply` / `DraftReady` state machine, `vibex_bot_peer_escalate_owner`, `ResolvePeerInboundAction`, `bot_events.v1` single-direction return push + active `InfoOnly` wake + inline autonomous ask confirmation `BotOfferCard` | Two-runtime loopback integration tests covering `RelayOnly`, `ReviewBeforeSend`, `TrustedAuto`, autonomous ask confirmation, and restart durability |
| **M3: Multi-Turn Negotiation & Task Handoff** | `Negotiate` bounded rounds + `vibex_bot_peer_propose_consensus` + 4 consensus resolutions, `Handoff` claim-and-run-locally workflow + automatic PR/summary sync back, `PromotePeerCollaborationToRoom` + `bot_room_shared_items` + review-first room reply push-back | Two-runtime & three-runtime integration tests covering round cap, stall breaker, consensus revision, claim-to-local-worker isolation, room checklist sync, and review-first room auto-post |
| **M4: Multi-Surface UX, LAN Handshake & Hardening** | Desktop one-click LAN discovery handshake + incoming approval UI + pairing code/QR dialog, inline Collaboration Card, `Needs you` review/claim cards (multiline + `Cmd/Ctrl+Enter`, target project picker, 4 consensus buttons), 4-chip preset UI + per-peer project scope picker, cascading disconnect + device revocation + redacted audit logging, Mobile & TUI parity | `cargo test` across `vibex-core`, `vibex-bot`, `vibex-remote`, `vibex-desktop-runtime`, `vibex-bot-ui`, `vibex-mobile-ui`, `vibex-tui`; `pnpm check:mobile-native`; `cargo clippy -- -D warnings`; `rustfmt --check` |
