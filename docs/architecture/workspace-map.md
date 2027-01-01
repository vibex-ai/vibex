# Workspace Map & Domain Reference

Vibex is a Rust-first workspace centered on a single authoritative
`DesktopRuntime`. Three native clients (desktop GPUI, mobile Native Shell, and
terminal `ratatui`) and two server/transport binaries (`vibex-server` and
`vibex-relay-server`) share typed domain contracts, projections, and semantic
tokens. There is no browser or DOM UI product.

## Applications (`apps/`)

| App | Stack | Role |
| --- | --- | --- |
| `apps/desktop` | Rust + GPUI | Full native desktop workbench, `DesktopRuntime` composition root, SSH/WSL provisioning, and remote client mode |
| `apps/mobile` | Rust on Native Shell (`nsh`), Android Gradle host (`android/`), iOS XcodeGen host (`ios/`) | Native iOS/Android remote client over `crates/vibex-mobile-ui` and host seams; owns no domain authority |
| `apps/tui` | Rust + `ratatui` / `crossterm` | Standalone terminal client (`vibex`, `vibex-tui` launcher); composition root for seat selection over `crates/vibex-tui` |
| `apps/server` | Rust + Axum | Headless `DesktopRuntime` daemon (`vibex-server`) for cloud, Docker, SSH, and WSL deployment; also exposes `vibex-server tui` |
| `apps/relay-server` | Rust + Axum | User-self-hosted zero-knowledge encrypted Relay service |

## Crates (`crates/`)

All 56 workspace crates grouped by architectural domain:

### Core, Model & Runtime
| Crate | Responsibility |
| --- | --- |
| `crates/core` | Domain IDs, DTOs, errors, capability enums, and Remote v2 wire contracts (`remote.rs`, `remote_v2.rs`); zero GPUI/DB/FS/provider dependencies |
| `crates/desktop-model` | Framework-neutral session/timeline/diff/preview projections, reducers, and UI state persistence models |
| `crates/desktop-runtime` | Authoritative `DesktopRuntime` composition root, home locking & cooperative handover (`home_owner.rs`), detached daemon sweeper, and service wiring |
| `crates/vibex-backend` | Provider-neutral backend capability traits (`AgentBackend`, `SidebarBackend`, `TerminalTransport`, etc.), `BackendFacade`, and `NativeBackend` |

### Agent & ACP
| Crate | Responsibility |
| --- | --- |
| `crates/agent` | Provider-neutral `AgentManager`, `ProviderEvent` (`adapter.rs`), automation, scheduler, and runtime selection coordinator |
| `crates/agent-acp` | Unified online ACP runtime, adapter bridge contract, event mapping, and wire-quirk compatibility (`protocol.rs`) |
| `crates/agent-claude` | Offline-only Claude transcript import and deterministic parity replay fixtures |
| `crates/agent-codex` | Offline-only Codex transcript import and deterministic parity replay fixtures |

### Providers & Model Gateway
| Crate | Responsibility |
| --- | --- |
| `crates/config-switch` | Provider profiles, ACP typed config presets, MCP/Skills/Prompts/Hooks projection and validation |
| `crates/model-catalog` | Maintained model metadata catalogue (advisory suggestions with explicit provenance, never silently overriding user declarations) |
| `crates/model-gateway` | Local loopback HTTP model gateway translating OpenAI Chat/Responses, Anthropic Messages, and Gemini `generateContent` with route groups, rules, and failover |

### Storage, Workbench & Delivery
| Crate | Responsibility |
| --- | --- |
| `crates/db` | SQLite persistence, WAL configuration, schema migrations, and durable repositories |
| `crates/fs` | Workspace filesystem service with path canonicalization, revision guards, and symlink safety |
| `crates/git` | Git status, staging, commit, diff, branch checkout, and managed worktree lifecycle |
| `crates/forge` | Forge/Repo Hub integration services (GitHub/GitLab/Gitea/Forgejo issues, PRs, reviews, and CI checks) |
| `crates/workspace-snapshot` | Workspace Snapshot packer/unpacker: git bundle via a private staging repo, byte-for-byte overlay, path safety, secret-scan hook, staged restore |
| `crates/terminal` | PTY ownership, `TerminalManager`, and bounded terminal session lifecycle |
| `crates/content` | Native PDF and terminal content rendering/inspection adapters and content surface lifecycle |
| `crates/office` | Native OOXML (`.docx`/`.xlsx`/`.pptx`, templates, macro-sanitized read-only), `.emf`/`.wmf` vector metafile, and `.ods` document engine (`vibex-office`), `vibex-office-worker` process isolation, proposals/semantic Git diff, and built-in 12-tool loopback `Office` MCP server |
| `crates/data-viewer` | Bounded structured data workbench engine (`CSV`, `TSV`, read-only `SQLite`, and Apache `Parquet`) with `<= 4,000` cells/RPC viewports, GB18030 round-trip save, and 5 s SQL timeout |
| `crates/archive-viewer` | Bounded archive inspector & safe workspace extractor (`.zip`, `.jar`, `.apk`, `.whl`, `.vbxpkg`, `.tar`, `.tar.gz`/`.tgz`, `.tar.bz2`, `.tar.zst`, `.gz`, `.bz2`, `.zst`) with Zip-bomb ratio (`<= 100:1`) and path-traversal guards |
| `crates/media-engine` | Pure-Rust media container/codec/waveform prober, bounded Remote v2 range reader (`<= 512 KiB` chunks), and authenticated loopback HTTP `206 Partial Content` `MediaStreamServer` |
| `crates/diagnostics` | Redacted diagnostic bundle export and support evidence collection |
| `crates/backup` | Database snapshot backup and restore utilities |
| `crates/app-update` | Signed release manifest verification, channel checks, and desktop self-update |
| `crates/installer-env` | Per-user `Path` editing helper for the Windows NSIS installer |

### Remote, Relay & Operator
| Crate | Responsibility |
| --- | --- |
| `crates/remote` | `RemoteGateway` HTTP/WebSocket v2 server, trust store, pairing offers/codes, LAN discovery listener, and device management |
| `crates/relay` | Encrypted Relay frame transport, crypto envelopes, and Relay client/server primitives |
| `crates/vibex-remote-client` | `WebRemoteBackend`, `AutoRemoteTransport` (Direct/Tailnet/Relay), reconnect/resync, and idempotency handling |
| `crates/vibex-mobile-pairing` | Platform-neutral mobile pairing core: entry classification, credential claims, schema, and on-device store |
| `crates/operator` | Headless Vibex Operator Access runtime: MCP, HTTP API, policy engine, rate limits, audit log, and webhooks |

### Browser, Computer, Phone & Speech
| Crate | Responsibility |
| --- | --- |
| `crates/browser` | Embedded browser tool panel service over system Chrome/Chromium/Edge via CDP (tabs, refs, screencast frames, policy, audit) |
| `crates/computer` | Desktop computer-use authority: helper process, accessibility observations, risk policy, approvals, and emergency stop |
| `crates/phone` | Android virtual-screen phone control domain, access policy, `PhoneDriver` trait, and MCP tool surface |
| `crates/speech` | Cross-platform 16 kHz microphone capture (`cpal`), curated GGUF ASR & Silero VAD catalog, process-isolated `--speech-worker` inference, and `SpeechService` dictation runtime |

### Bot, Realtime & IM Channels
| Crate | Responsibility |
| --- | --- |
| `crates/bot` | Vibex Bot domain services: templates, isolated home, Markdown memory, tidy-up journal, collaboration/rooms, and `.vibex-bot.tar.gz` bundles |
| `crates/realtime` | Vendor-agnostic Live Cortex runtime (`LiveCortexBackend`: multimodal Realtime WebSockets + Model Gateway composed pipeline), `EchoGate`, `FloorController`, `DeicticPointerTracker`, and `ConfirmGate` |
| `crates/im-channel` | IM chat channel host (Telegram transport, channel config, pairing, session bindings, approvals) over `ImAgentPort` |

### UI & Surfaces
| Crate | Responsibility |
| --- | --- |
| `crates/vibex-ui` | Shared semantic tokens (`theme/tokens.json` → `src/generated_tokens.rs`), portable component models, workflow controllers, and layout shell. `src/` contains flat single-file domain modules (`agent.rs`, `files.rs`, `git.rs`, `terminal.rs`, `management.rs`, `component_model.rs`, `controller.rs`, `shell.rs`, `timeline.rs`, `markdown.rs`, `workflow.rs`, etc., plus `bot_avatar/`), not domain subdirectories. Consumed with `default-features = false` by mobile and TUI. |
| `crates/vibex-terminal-ui` | Shared terminal emulator grid presentation and `child_environment` declarations |
| `crates/vibex-mobile-ui` | Native Shell (`nsh`) mobile screens, panels, compact composition, and `assets/icons/`; no GPUI, transport, or runtime dependencies |
| `crates/vibex-nsh-ui` | Shared Native Shell (`nsh`) design system: borderless tonal theme tokens, 10-language locale helper, generic `NshBridge<S, C>`, motion presets, formatters, Lucide/brand icons, and reusable controls; zero GPUI or desktop-only dependencies |
| `crates/vibex-office-ui` | Cross-platform Native Shell (`nsh`) Office workbench (`#![forbid(unsafe_code)]`), mode-free inline editor, Agent/Bot proposal review drawer, and semantic OOXML Git diff shared across `apps/desktop` (`nsh_platform_gpui::AppView`) and `apps/mobile` (`compact_mode: true`) via `OfficeBridge`; zero GPUI or runtime dependencies |
| `crates/vibex-data-ui` | Cross-platform Native Shell (`nsh`) structured data workbench (`#![forbid(unsafe_code)]`) for `CSV`/`TSV`/`SQLite`/`Parquet` sharing `vibex-nsh-ui::workbench` across Desktop and Mobile |
| `crates/vibex-archive-ui` | Cross-platform Native Shell (`nsh`) archive inspector & extractor workbench (`#![forbid(unsafe_code)]`) sharing `vibex-nsh-ui::workbench` across Desktop and Mobile |
| `crates/vibex-inspect-ui` | Cross-platform Native Shell (`nsh`) Hex Binary Inspector (`HexBinary`) and Large Log Stream (`> 8 MiB`) workbench (`#![forbid(unsafe_code)]`) sharing `vibex-nsh-ui::workbench` across Desktop and Mobile |
| `crates/vibex-media-ui` | Cross-platform Native Shell (`nsh`) Route B media workbench (`#![forbid(unsafe_code)]`) mounting Desktop `NativeComponent("vibex-media-video")` and Mobile native `video()`, 64-bar audio waveform scrubber, and right timestamp-annotation island |
| `crates/vibex-bot-ui` | Native Shell (`nsh`) Bot Space UI embedded inside `apps/desktop` via `nsh_platform_gpui::AppView` and `BotSpaceBridge` |
| `crates/vibex-forge-ui` | Native Shell (`nsh`) Repo Hub UI embedded inside `apps/desktop` via `nsh_platform_gpui::AppView` and `ForgeHubBridge` |
| `crates/vibex-usage-ui` | Native Shell (`nsh`) Usage Statistics dashboard & GPU canvas charts embedded inside `apps/desktop` via `nsh_platform_gpui::AppView` and `UsageBridge` |
| `crates/vibex-topbar-ui` | Native Shell (`nsh`) Desktop Topbar surfaces (Global Search / Command Palette, Remote Instances Manager, and Mobile Device Pairing) embedded inside `apps/desktop` via `nsh_platform_gpui::AppView` |
| `crates/vibex-settings-ui` | Native Shell (`nsh`) Desktop Settings workbench (17 sections, localized search, borderless tonal color-block controls, and inline modal overlays) embedded inside `apps/desktop` via `nsh_platform_gpui::AppView` and `SettingsBridge` |
| `crates/vibex-management-ui` | Native Shell (`nsh`) Config Center UI (3-pane responsive borderless shell, Agents, Providers & Route Groups, Model Gateway with GPU Route Stage Canvas, MCP / Skills / Prompts workbenches, Markets, Native Import, and Agent Enablement Matrix) embedded inside `apps/desktop` via `nsh_platform_gpui::AppView` and `ManagementBridge` |
| `crates/vibex-tui` | Character-grid (`ratatui`) client library over `vibex-backend` traits and `vibex-ui` (`default-features = false`); no GPUI, DB, or runtime dependencies |
| `crates/vibex-brands` | Shared Agent and model brand marks (with optional `raster` feature for terminal image protocols) |
| `crates/vibex-locale` | Shipped locales (`en`, `zh-CN`, `zh-TW`) and platform-neutral product copy tables |
| `crates/gpui-tokio` | Tokio runtime bridge for GPUI (vendored from Zed's `gpui_tokio`) |

## Ownership & Dependency Rules

```text
apps/desktop -> NativeBackend / WebRemoteBackend -> DesktopRuntime / RemoteGateway -> crates/core
apps/server  -> DesktopRuntime (headless)        -> RemoteGateway                  -> crates/core
apps/tui     -> NativeBackend / WebRemoteBackend -> DesktopRuntime / RemoteGateway -> crates/core
apps/mobile  -> WebRemoteBackend                 -> RemoteGateway -> DesktopRuntime
Relay        -> encrypted frames only
```

- `crates/core` owns shared wire/domain DTOs and errors only.
- `crates/desktop-runtime` is the sole authoritative state owner and composition root.
- `crates/vibex-ui` depends on shared projections and traits, never on sockets, SQLite, providers, or `DesktopRuntime`.
- `crates/vibex-remote-client` owns transport, reconnect, and synchronization; views never parse wire envelopes.
- `apps/mobile` and `crates/vibex-mobile-ui` own platform bootstrap, host seams, and compact presentation — never a second protocol or local authority.
- `crates/vibex-tui` owns terminal presentation and pure intent reduction — never runtime startup or seat selection.
- `apps/relay-server` forwards encrypted payloads and contains no business authorization or state.
- Local UI state is restricted to layout, focus, draft, selection, drawer/sheet state, and bounded presentation buffers.
- Name components by domain semantics (`PermissionRequestCard`, `AgentComposer`); never fork `Mobile*` / `Desktop*` copies of the same domain component, and never introduce browser/DOM UI stacks.

## Domain Reference Map

Everything listed below is in-repo and backed by code, tests, or recorded contracts. When a layer spec and an architecture document disagree, the architecture document wins on boundaries and the layer spec wins on signatures and error matrices.

| Domain | Authoritative Docs & Source |
| --- | --- |
| Product & UI boundaries | [Architecture Baseline](baseline.md), [UI Boundary](ui-boundary.md), [Specs Index](../specs/README.md) |
| ACP transport & adapters | [ACP Runtime Architecture](acp-runtime.md), `crates/agent-acp/src`, `crates/agent/src` |
| Agent sessions, permissions & runtime switch | [Agent Session Protocol](../specs/runtime/agent-session-protocol.md), [Runtime Switch](../specs/runtime/runtime-switch.md) |
| Offline Claude/Codex import & parity | [Agent Replay Parity](../parity/agent-replay.md), [Code Workbench Parity](../parity/code-workbench.md), `crates/agent-claude`, `crates/agent-codex` |
| Providers, MCP, Skills & Model Gateway | [Model Routing](model-routing.md), [Provider Config](../specs/runtime/provider-config.md), [Model Gateway](../specs/runtime/model-gateway.md), `crates/config-switch/src`, `crates/model-gateway/src` |
| Remote Protocol v2 & Pairing | [Remote Protocol v2](../remote/protocol-v2.md), [Remote Protocol Spec](../specs/runtime/remote-protocol.md), [Remote Pairing](../specs/runtime/remote-pairing.md), `crates/core/src/remote_v2.rs`, `crates/remote/src` |
| SSH & WSL Remote Runtime | [SSH Remote Runtime](../remote/ssh-runtime.md), [SSH Remote Runtime Spec](../specs/runtime/ssh-remote-runtime.md), `apps/desktop/src/ssh_connection` |
| Relay transport & NAT smoke | [Remote Relay](../specs/runtime/remote-relay.md), [Relay NAT Smoke](../smoke/relay-nat.md), [Remote LAN Smoke](../smoke/remote-lan.md), `crates/relay/src`, `apps/relay-server`, `deploy/relay` |
| Terminal client (TUI) | [TUI User Guide](../tui/README.md), [TUI Architecture](../tui/architecture.md), [TUI Session State](../specs/surfaces/tui-session-state.md), `crates/vibex-tui/src`, `apps/tui/src` |
| Desktop GPUI workbench | [Desktop Components](../specs/surfaces/desktop-components.md), [Desktop State](../specs/surfaces/desktop-state.md), `apps/desktop/src`, `crates/vibex-ui/src` |
| Native mobile client (`nsh`) | [Mobile Native Spec](../specs/surfaces/mobile-native.md), [iOS Unsigned Install](../operations/ios-unsigned-install.md), `apps/mobile`, `crates/vibex-mobile-ui` |
| Office documents, proposals & built-in Office MCP | [Office Runtime Spec](../specs/runtime/office.md), [Office Workbench Surface](../specs/surfaces/office.md), `crates/office/src`, `crates/vibex-office-ui/src` |
| Embedded browser, computer use & Vibex Use | [Embedded Browser](../specs/runtime/embedded-browser.md), [Computer Use](../specs/runtime/computer-use.md), [Vibex Use](../specs/runtime/vibex-use.md), `crates/browser/src`, `crates/computer/src`, `crates/phone/src` |
| Operator Access & IM Channels | [Operator Access](../operator.md), [IM Channels](../im-channels.md), `crates/operator/src`, `crates/im-channel/src` |
| Persistence, backup & recovery | [Database Spec](../specs/runtime/database.md), [Recovery Matrix](../operations/recovery-matrix.md), `crates/db/src`, `crates/backup/src`, `crates/diagnostics/src` |
| Release, packaging & platform support | [Release Runbook](../operations/release.md), [Packaging Matrix](../operations/release-packaging-matrix.md), [Platform Support Matrix](../platform/support-matrix.md), [Packaging & PTY Spec](../specs/runtime/packaging-and-pty.md) |
| Third-party licenses & Rust dependencies | [Licenses README](../licenses/README.md), [Rust Toolchain](../development/rust-toolchain.md), [Rust Dependencies Spec](../specs/runtime/rust-dependencies.md) |
| Performance & quality gates | `docs/performance/release-gates.json`, [Runtime Quality Gates](../specs/runtime/quality-gates.md), [Surface Quality Checklist](../specs/surfaces/quality-checklist.md) |

## Maintenance Rules

- Prefer the shared Rust contract in `crates/core` over any per-surface shape.
- Prefer executable checks (`pnpm check:*`, `smoke:*`, `cargo test`) and checked-in contracts over unverified prose.
- Never cite local absolute paths, developer home directories, or external third-party checkouts in tracked documentation.
- Default to session-scoped runtime injection; modifying a user's global Agent configuration requires explicit consent plus diff, backup, atomic write, and rollback.
