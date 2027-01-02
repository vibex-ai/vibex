# Engineering Specifications Index

This directory holds the durable, source-backed engineering contracts for Vibex.
Read the relevant architecture doc and layer spec before changing code in that
subsystem. When a layer spec and an architecture doc disagree, the architecture
doc wins on boundaries and the layer spec wins on signatures and error matrices.

## Architecture

| Document | Scope |
| --- | --- |
| [Architecture Baseline](../architecture/baseline.md) | Product surfaces, sole-authority invariant, ownership rules, remote/cloud data flow, security posture, required gates |
| [ACP Runtime Architecture](../architecture/acp-runtime.md) | Unified ACP online transport, host capability surface, process pooling, detached daemon reclamation, replay compatibility |
| [Workspace Map & Reference](../architecture/workspace-map.md) | All 5 apps and 50 crates by domain, dependency direction, and in-repo reference map |
| [UI Architecture Boundary](../architecture/ui-boundary.md) | Desktop/mobile shared code boundary, `vibex-mobile-ui` isolation, semantic token pipeline |
| [Model Routing & Gateway](../architecture/model-routing.md) | Model route groups, aliases, routing strategies, rules/classifier, patience, and gateway observability |
| [TUI Client Architecture](../tui/architecture.md) | Character-grid client dependency boundary, seats, threading, rendering/idle invariants, cross-window sync, notifications, security |

## Runtime Specifications (`runtime/`)

Authoritative backend, protocol, storage, and host-integration contracts:

### Agent & ACP Runtime
- [Agent Session Protocol](runtime/agent-session-protocol.md) — logical sessions, timeline items, approvals, elicitation, turns
- [Zero-Config Agent Harness](runtime/zero-config-agent-harness.md) — user-CLI-first resolution, Tier-0/1/2 discovery, config hot-watching, quota push, mode ceilings, anti-pollution probes, cache-aware reaping
- [ACP Runtime Callbacks](runtime/acp-runtime-callbacks.md) — ACP host callbacks, streaming updates, lifecycle hooks
- [ACP Auth & Terminal](runtime/acp-auth-and-terminal.md) — `auth.terminal`, permissioned terminal host, secret redaction
- [ACP Options & Quirks](runtime/acp-options-and-quirks.md) — session config options, adapter compatibility quirks, fallback ladder
- [Automation & History](runtime/automation-and-history.md) — scheduled tasks, automation runs, external transcript import
- [Runtime Switch Coordinator](runtime/runtime-switch.md) — atomic hot-switch, leases, compare-and-set revisions
- [Runtime Lifecycle Bridge](runtime/runtime-lifecycle-bridge.md) — process lifecycle, startup/shutdown bridges, event fan-out
- [Agent Usage Statistics](runtime/agent-usage-statistics.md) — per-session token snapshots and aggregated usage accounting

### Providers, Registry & Model Gateway
- [Provider Configuration](runtime/provider-config.md) — provider profiles, credentials, validation, injection rules
- [Provider Projection](runtime/provider-projection.md) — runtime-home projection, canonical model ID translation, startup vs live config
- [ACP Agent Registry](runtime/acp-agent-registry.md) — managed adapter installation, version checks, compatibility descriptors
- [MCP & Skills](runtime/mcp-and-skills.md) — opt-in MCP server forwarding, Skills discovery and projection
- [Plugin System, Marketplace & Theme Hot-Reload](runtime/plugins.md) — proposal: unified `vibex-plugin.v1` package contract, hot-reloadable `ThemeCatalogSnapshot`, `nsh(js)` QuickJS sandbox & `@vibex/api` HostChannel, MCP tool bridging, zero-server `vibex-ai/vibex-plugins` static registry & GitHub OAuth Device Flow publishing, security advisory kill-switch, update permission diff & version pinning, AI-assisted authoring
- [Model Gateway](runtime/model-gateway.md) — local loopback wire conversion, route groups, cooldowns, request ledger
- [Utility / Helper AI](runtime/helper-ai.md) — one-shot helper calls through the Model Gateway or a saved Provider, settings, error codes

### Storage, Workspaces & Local Host Services
- [Database](runtime/database.md) — SQLite WAL, migrations, transactional boundaries, repositories
- [Worktree Coordinator](runtime/worktree-coordinator.md) — managed Git worktree lifecycle and destructive preflights
- [Local Workbench Services](runtime/local-workbench-services.md) — workspace files, Git, diagnostics, backup, local services
- [Forge & Repository Hub](runtime/forge.md) — proposal: `gh` CLI-first multi-forge backend, Repo Hub & Git Rail PR/CI surfaces, write ledger, Session/Bot/IM linkages
- [Native Content](runtime/native-content.md) — native PDF, supervised PDFium worker, and content surface lifecycle adapters
- [Office Document Engine & Built-In MCP](runtime/office.md) — `crates/office` over published `betteroffice-*` engines (`docx`/`xlsx`/`pptx`/templates/macro-sanitized read-only/`.emf`/`.wmf` SVG), externalized CJK font packs, supervised worker isolation, `OfficeBackend` Remote v2 seam, and 12-tool loopback `Office` MCP server for Project Agents and Bots
- [Universal File Workbench Runtime](runtime/universal-file-workbench.md) — phased full file-type support: multi-encoding text (`GB18030`/`Big5`/`Shift-JIS`/`EUC-KR`/`Windows-1252`), zero-C-link modern image decoding (`.avif`/`.heic`/`.heif`), Remote v2 paged PDF backend, universal tabular engine (CSV/SQLite/Parquet/XLS), Route B native media playback + HTTP `206 Range` streaming, bounded archive/font/hex inspection, and large-file streaming
- [Vibex Use](runtime/vibex-use.md) — phone virtual-screen control and cross-device action contracts
- [Embedded Browser](runtime/embedded-browser.md) — CDP browser tool panel, tabs, refs, screencast frames, policy
- [Computer Use](runtime/computer-use.md) — desktop automation engine, accessibility observations, approvals, emergency stop
- [Vibex Bot SayGo](runtime/bot-live-copilot.md) — proposal: vendor-agnostic full-duplex voice/vision Bot desktop collaboration (`LiveCortexBackend`: OpenAI-compatible Realtime/local Omni + Gemini/Qwen + Model Gateway composed pipeline), `cua-driver 0.79.x` persistent transport upgrade, deictic pointer grounding, polite yielding, dual-cortex Worker delegation
- [Vibex Bot Peer Link & Collaboration](runtime/bot-peer-collaboration.md) — Bot-to-Bot peer link and collaboration (`Bot 互联`) over LAN TLS / E2EE Relay, 4-tier plain-language presets (`Off` / `RelayOnly` / `ReviewBeforeSend` / `TrustedAuto`), `PeerBotOnly` bilateral zero-trust security, isolated `PeerConsult` threads, two-stage ask-owner, bounded multi-turn negotiation, zero-escalation task handoff, and host-anchored room shared checklists
- [Vibex Cloud Assistants](runtime/bot-cloud-assistants.md) — proposal (3-phase): third-party hosted Cloud Assistant Bot archetype (`BotBackingKind::CloudAssistant`), SQLite durable sync/echo/handoff ledgers, Phase 1 official Manus API v2 connector + `Needs you` human-only approval bubbling + local Bot handoffs with redaction & `InfoOnly` return provenance, Phase 2 `vibex-plugin.v1` `cloudAssistants` connector extension point & advisory kill-switch, Phase 3 `@mention`-only `BotRoom` participation & pre-authorized Routine delegation

### Remote, Relay & SSH Runtime
- [Remote Protocol](runtime/remote-protocol.md) — Remote v2 framing, capabilities, idempotency, resync semantics
- [Remote Pairing](runtime/remote-pairing.md) — QR/link offers, headless pairing codes, LAN zero-config discovery, trust store
- [Remote Relay](runtime/remote-relay.md) — zero-knowledge encrypted frame forwarding and envelope contracts
- [Remote Domain APIs](runtime/remote-domain-apis.md) — remote Agent, Git, File, Terminal, and management RPC surfaces
- [Remote Mobile Transport](runtime/remote-mobile-transport.md) — `AutoRemoteTransport`, route validation, reconnect/backoff
- [SSH Remote Runtime](runtime/ssh-remote-runtime.md) — SSH/WSL provisioning, trust chain, dev artifact override, cooperative `VIBEX_HOME` handover
- [Workspace Snapshot, Compute Worker & Project Port](runtime/workspace-snapshot-compute-port.md) — shared workspace snapshot format (Phase 1: `crates/workspace-snapshot`, multi-root `PathRewriteMap`), ephemeral compute workers (#45), and full project porting (#46)

### Platform, Packaging & Quality
- [App Update](runtime/app-update.md) — signed release manifests, channel identity, update verification
- [Managed Agent Updates](runtime/agent-update.md) — desktop-only managed Agent update checks, aggregated notifications, idle-safe auto-update policy
- [Error Handling](runtime/error-handling.md) — typed error taxonomy, wire codes, user-facing diagnostics
- [Logging](runtime/logging.md) — structured tracing, secret redaction, spill logs
- [Rust Dependencies](runtime/rust-dependencies.md) — dependency sources, license policy, workspace pinning
- [Packaging & PTY](runtime/packaging-and-pty.md) — Linux AppImage host graphics ABI, platform packaging, PTY contracts
- [Quality Gates](runtime/quality-gates.md) — backend verification commands, smoke tests, CI invariants

## Surface Specifications (`surfaces/`)

Client presentation, state reconciliation, and surface-specific contracts:

### Desktop Workbench (GPUI)
- [Desktop Components](surfaces/desktop-components.md) — component library rules, gpui-kit integration, reusable controls, GPUI entity re-entrancy & deferred window lifecycle
- [Desktop Composer & Sidebar](surfaces/desktop-composer-sidebar.md) — composer interactions, attachments, sidebar tree controls
- [Composer Drafts](surfaces/composer-drafts.md) — desktop saved prompt drafts, atomic swap, hover preview, scoped/all popover, managed image blobs, and 6-second undo
- [Desktop Styling & Themes](surfaces/desktop-styling-themes.md) — semantic token source, light/dark themes, density and spacing
- [Desktop Surfaces](surfaces/desktop-surfaces.md) — workspace panels, sheets, modals, overlays
- [Office Workbench Surface](surfaces/office.md) — `crates/vibex-office-ui` Native Shell (`nsh`) viewer, 2D virtualized XLSX `DataTable` & formula bar, coordinate-anchored inline CJK IME editing, `@file#anchor` selection-to-chat grounding, Agent/Bot Proposal review drawer (`Accept` / `Keep as tracked changes` / `Reject`), Project semantic Git diff, `Bot Live Stage` Office slot, and Mobile/TUI/IM parity
- [Universal File Workbench Surface](surfaces/universal-file-workbench.md) — shared `vibex-nsh-ui::workbench` concentric floating-island spatial shell (Wave 0) and cross-surface UI contracts for encoding switcher, standalone Mermaid/PlantUML diagrams, AVIF/HEIC images, Mobile paged PDF, universal DataTable (CSV/SQLite/Parquet), Route B media workbench, Notebook/EPUB reader, Archive/Font/Hex inspector, and `BotStageModality::Document`
- [Desktop Lifecycle](surfaces/desktop-lifecycle.md) — window boot, home-lock states, remote seat switching, shutdown
- [Desktop State](surfaces/desktop-state.md) — workbench state ownership, entity updates, persistence boundaries
- [Timeline State & Composer](surfaces/timeline-state-composer.md) — timeline reducers, optimistic sends, draft state
- [GPUI Workbench Projection](surfaces/gpui-workbench-projection.md) — projecting `desktop-model` and `vibex-ui` models into GPUI views
- [Sidebar & Navigation](surfaces/sidebar-and-navigation.md) — sidebar organization revisions, folders, pins, delegation tree
- [Workspace, Editor & Git](surfaces/workspace-editor-git.md) — file tree, code editor, diff views, Git review flows
- [Auth & Management State](surfaces/auth-and-management-state.md) — Config Center, Agent sign-in, masked credentials, device trust UI
- [Plugin System, Marketplace & Theme Surface](surfaces/plugins.md) — proposal: Config Center `Plugins` tab (`Discover` / `Installed` / `Published`), 5-tab Detail Workbench, permission-delta upgrade review, idle cleanup & turned-off folding, `nsh(js)` desktop UI slots, zero-restart theme try-on & hot reload, AI authoring & publish confirmation card
- [Terminal Observation](surfaces/terminal-observation.md) — terminal tabs, `TerminalTransport`, PTY resize and environment hygiene
- [Provider Workbench](surfaces/provider-workbench.md) — provider editor, model picker, route builder, gateway dashboard
- [Timeline Presentation](surfaces/timeline-presentation.md) — activity folding, `ActivitySummary`, reasoning display modes and windowing
- [Timeline Scrolling](surfaces/timeline-scrolling.md) — viewport anchoring, tail-follow, prepending older pages
- [GPUI Retention](surfaces/gpui-retention.md) — memory bounds, subscription cleanup, entity retention rules
- [Pixel Arena](surfaces/pixel-arena.md) — Pixel Arena surface state and rendering rules
- [Vibex Bot SayGo Surface](surfaces/bot-live-copilot.md) — proposal: Floating Bot Companion Pill (3D avatar gaze), Click-Through Overlay, Target-Anchored Confirm Pill, main Bot workbench & Mobile/TUI projections
- [Vibex Bot Live Stage Surface](surfaces/bot-live-stage.md) — proposal: Conversation-first unified right companion stage (`Bot Live Stage`) on Desktop (Embedded Browser, Computer Use, Phone Control, Agent Canvas) and Agent Canvas-only support on Mobile (no TUI stage)
- [Vibex Bot Peer Link & Collaboration Surface](surfaces/bot-peer-collaboration.md) — 1-step Bot Link pairing dialog (LAN one-click handshake + invite code), inline `@PeerBot` collapsible Collaboration Card, unified `Needs you` draft review / ask-owner / consensus / handoff claim cards, 4-chip preset control (`不互联` / `只传话` / `先审后发` / `信任互联`), isolated visit log, federated room checklist, and Desktop/Mobile/TUI/IM parity
- [Vibex Cloud Assistants Surface](surfaces/bot-cloud-assistants.md) — proposal (3-phase): Bot Space Cloud Assistants (`云端助手`) 1-step connect dialog, capability-gated direct mirror chat with external-app & proactive provenance badges, inline `@CloudAssistant` handoff consent & collapsible status cards, unified `Needs you` `must_ask` cloud approvals & external-app redirect cards, Phase 2 connector marketplace discovery & advisory recovery, Phase 3 `@mention`-only `BotRoom` membership & Routine delegation visibility across Desktop/Mobile/TUI/IM
- [Usage View](surfaces/usage-view.md) — live token snapshots and aggregated usage presentation

### Terminal & Mobile Clients
- [TUI Session State](surfaces/tui-session-state.md) — TUI draft/request/editor/transcript ownership, animation scheduling, overlays
- [Mobile Native](surfaces/mobile-native.md) — Native Shell (`nsh`) screens, host seams, theme generation, Android/iOS parity

### Cross-Surface Standards
- [Post-Update What's New Surface](surfaces/whats-new.md) — proposal (4-phase): bundled offline per-release highlight catalog in `crates/vibex-ui`, surface-filtered SemVer range state machine, monotonic client-local watermarks, Desktop GPUI Dialog / subtle sidebar card, Mobile `nsh` Bottom Sheet with host-version compatibility hint, and `scripts/release-notes.mjs` CI validation
- [Type Safety](surfaces/type-safety.md) — shared DTO usage, exhaustive matching, avoiding stringly-typed state
- [Quality Checklist](surfaces/quality-checklist.md) — pre-commit UI/surface checks and regression verification

---

## Cross-Layer Design Checklist

Most regressions happen at layer boundaries rather than inside a single module.
Verify these Vibex-specific boundary contracts whenever a change spans runtime,
transport, persistence, and UI:

1. **Backgrounded native app executors.** If an effect must complete after a
   native app backgrounds, confirm which executor remains runnable. Never assume
   a foreground UI dispatcher will drain queued work after a lifecycle callback
   fires.
2. **Backend mutual exclusion over UI guards.** Disabled buttons and pending UI
   flags are convenience only. Any action triggerable from UI, remote RPC,
   scheduler, retry, or command execution must be claimed atomically at the
   durable service/storage boundary (idempotency key, conditional update, or
   lease) before external side effects begin.
3. **Single owner for external identity translation.** Keep one canonical
   product ID (such as a Provider model ID) in durable state and one owner for
   external wire translation. Snapshot an exact bidirectional mapping with the
   projection that produced the external config, keep already-translated values
   idempotent, fail closed on collisions, and test the full
   `product → wire → product` round trip — never guess by stripping or adding
   delimiters/prefixes across layers.
4. **Native DNS-SD normalization and address-family validation.** Never treat
   Android/iOS DNS-SD output as byte-stable. Normalize TXT keys once at the Rust
   boundary, reject duplicate keys and unknown fields closed, select an address
   family the advertised listener actually binds (dual-stack listener required
   for IPv6), validate the resolved host before building an origin, keep
   candidate failures local to that candidate, and test platform-shaped fixtures
   end-to-end (`bridge → JSON → Rust parser`).
5. **Bounded serialized payloads on business RPCs.** Per-row limits do not bound
   a response containing many rows. Exercise the first business RPC after
   pairing with realistic record counts against transport frame limits (for
   example using `timelineLimit: 0` on session lists).
6. **Shared decoders, projections, and source cursors.** Consumers must import
   shared `crates/core` / `crates/desktop-model` / `crates/vibex-ui` decoders
   and projections rather than re-parsing fields locally. Derived state must
   anchor to the authority's event cursor (`seq`, `id`, `revision`) instead of
   inventing a parallel cursor.
7. **Conservative capability and version policies.** Never treat an identity or
   version match as proof of capability or readiness; preserve conservative
   capability state across status, fingerprints, controls, and evidence. Split
   external-version policy by behavior: exact artifact/digest for integrity,
   tested ranges for stable protocol semantics, and exact identity for wire
   quirks or event codecs.
8. **Nullable rollback state preservation.** When failure rollback restores a
   nullable persisted field, test both an established effective value and the
   first-initialization `NULL` case; query projections must retain durable
   intent and the original actionable error rather than reporting an unrelated
   uninitialized state.
