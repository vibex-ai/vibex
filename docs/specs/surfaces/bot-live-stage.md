# Vibex Bot Live Stage & Multi-Device Control Surface Specification

- **Status**: Proposal / Engineering Contract (ready for phased implementation)
- **Supported Surfaces**:
  - **Desktop (`apps/desktop`, GPUI + `crates/vibex-bot-ui`)**: Full `Bot Live Stage` supporting all four modalities (**Embedded Browser**, **Computer Use**, **Phone Control**, and **Agent Canvas**).
  - **Mobile (`apps/mobile`, `crates/vibex-mobile-ui`)**: **Agent Canvas only** (`UiSurfaceMode::Html` / `UiSurfaceMode::McpApp`). Mobile does **not** render Browser, Computer, or Phone live-control stages, bars, or preview sheets in Bot sessions.
  - **TUI (`apps/tui`)**: Out of scope (no `Bot Live Stage` or device-control stage UI; stays protocol-compatible only).
- **Related specs**:
  - [Architecture Baseline](../../architecture/baseline.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)
  - [Embedded Browser](../runtime/embedded-browser.md)
  - [Computer Use](../runtime/computer-use.md)
  - [Vibex Bot SayGo Surface](bot-live-copilot.md)
  - [Desktop Surfaces](desktop-surfaces.md)
  - [Desktop Components](desktop-components.md)
  - [Desktop Styling & Themes](desktop-styling-themes.md)
  - [Mobile Native](mobile-native.md)

---

## 1. Problem Statement & Design Thesis

Project sessions expose Embedded Browser, Computer Use, and Phone Control through IDE-oriented chrome: the persistent `RightRailActivity` icon strip and multi-tab `CodeWorkbench` editor (`apps/desktop/src/app/timeline_model.rs`, `apps/desktop/src/code_workbench.rs`).

Vibex Bot sessions intentionally omit the IDE right rail, file tree, Git panel, Terminal strip, and `CodeWorkbench` so Bot Space remains a calm, human-first conversational workspace. However, Bots can invoke the same Browser (`browser_*`), Computer (`computer_*`), and Phone (`phone_*`) MCP tools as Project agents. Without a Bot-native visual host:

- **Embedded Browser** has no host surface in Bot mode (`CodeWorkbench` is not rendered, and `BrowserServiceEvent` tab/dialog/file-chooser/download events are only routed to `CodeWorkbench`).
- **Computer Use** and **Phone Control** cannot dock inside Bot mode (their `DockRequested(true)` events target the Project right rail) and lack an in-chat status bar, handoff/approval shortcut, or portrait-adapted stage.
- Opening an interactive preview from a Bot must **never** drop the user into Project `CodeWorkbench` (the same isolation invariant already enforced for Bot Agent Canvas in `apps/desktop/src/bot_canvas.rs`).

### 1.1 Design Thesis: Conversation-First, On-Demand Live Stage

1. **Zero IDE chrome in Bot Space**: Never reintroduce `RightRailActivity`, `CodeWorkbench`, code tabs, or empty toolbars into Bot sessions. When a Bot is simply chatting or running background coding Workers, Bot Space stays completely uncluttered.
2. **One unified right companion stage (`Bot Live Stage`)**: Generalize the existing pure side-panel host (`BotCanvasManager` in `apps/desktop/src/bot_canvas.rs`, rendered beside `bot-nsh-main` in `apps/desktop/src/bot_nsh_host.rs`) into a single `BotStageManager` that hosts all four live visual modalities on demand:
   - **Embedded Browser** (`BrowserSurface`)
   - **Computer Use** (`ComputerSurface`)
   - **Phone Control** (`PhoneSurface`)
   - **Agent Canvas** (`UiSurfaceMode::Html` / `UiSurfaceMode::McpApp`)
3. **Full functional parity without visual bloat**: Reuse the existing GPUI surfaces (`BrowserSurface`, `ComputerSurface`, `PhoneSurface`) and their runtime transports directly so every capability — live screencast, direct input takeover, `browser_request_help`, JS dialogs, file choosers, download prompts, Computer risk approvals, Emergency Stop, PiP/Window pop-out, `phone_handoff`, and `phone_present_to_user` — works identically to Project sessions.
4. **Clear separation from Vibex Bot SayGo**:
   - **Tool-driven device control (`browser_*`, `computer_*`, `phone_*`)** → hosted in **Bot Live Stage** (or popped out into a floating PiP / interactive window).
   - **Full-duplex voice/vision desktop collaboration (Vibex Bot SayGo)** → hosted in the screen-top **Floating Bot Companion Pill** + click-through annotation overlay ([bot-live-copilot.md](bot-live-copilot.md)).

---

## 2. Architectural Invariants & Ownership

1. **Runtime remains sole authority**: `BrowserService`, `ComputerRuntime`, `PhoneRuntime`, and `DesktopRuntime` own all sessions, policies, approvals, action ledgers, and emergency stops. `BotStageManager` is strictly a client view/subscription coordinator.
2. **Strict decoupling from `CodeWorkbench`**: No Bot command, link, or surface event may open or activate `CodeWorkbench` while `self.bot_shell.bot_mode == true`. In particular, `BrowserSurfaceEvent::SourceLocated` (Alt+click jump to editor source) MUST be suppressed or ignored in Bot mode.
3. **Per-Bot stage isolation**: Active stage slots, open/collapsed state, selected modality, and width preference are scoped cleanly so switching from Bot A to Bot B never leaks Bot A's browser tabs or phone preview into Bot B's view, while preserving running backend tasks.
4. **Hidden equals zero capture/encode cost**:
   - Collapsing `Bot Live Stage` or switching away from a Bot **never cancels** the Bot's running device control session, **but MUST immediately pause/stop live frame streaming**:
     - `BrowserSurface`: pauses screencast ack credit so Chrome's encoder idles at zero cost (`docs/specs/runtime/embedded-browser.md` §Invariants 2–3).
     - `PhoneSurface`: drops the embedded live stream immediately (matching `drop_embedded_phone_panel` in `apps/desktop/src/app/workbench_init.rs` — never encode phone video when nobody is watching).
     - `ComputerSurface`: detaches live frame rendering when hidden while preserving session state and emergency-stop reachability.
   - Every removed/replaced `BrowserSurface`, `ComputerSurface`, or `PhoneSurface` texture MUST drop cleanly via `Window::drop_image` / shared `OrphanTextures` (`apps/desktop/src/browser_surface.rs`).
5. **GPUI Kit & Vibex surface discipline**:
   - Semantic theme tokens only (`cx.theme()` / `SpaceTheme`); zero raw hex literals.
   - Use `Button` for every in-app command; reserve `primary` for the single primary commit in a decision region and `danger` for Emergency Stop / destructive stops.
   - **No trailing ellipses (`…` / `...`)** on buttons, menu items, or triggers (`打开浏览器`, `查看画面`, `弹出浮窗`, `紧急停止`).
   - Respect `reduced_motion` across stage open/collapse transitions and status dots.
   - Escape dismisses the topmost dismissible overlay (e.g., Bot Inspector drawer or modal dialog) without accidentally killing an active device control session.

---

## 3. Three-Layer Interaction Model

### 3.1 Layer 1: In-Chat Live Control Bar & Inline Device Cards (`crates/vibex-bot-ui`)

Always anchored inside the user's conversational focal zone so the user has continuous visibility and emergency control even when the right stage is collapsed.

#### A. Live Control Bar (Docked Directly Above the Composer)

Rendered inside `render_direct_chat_stage` (`crates/vibex-bot-ui/src/chat.rs`), visually aligned with the existing Activity Pill and Needs-You Tray directly above the composer. Visible **only** when the active Bot has at least one active device control session:

| Modality | Compact Bar Summary | Primary Action | Secondary / Safety Action |
| --- | --- | --- | --- |
| **Browser** | `● 浏览器 · <host/title>` (`Browser · <host/title>`) | `查看画面` / `Live view` (or `收起画面` / `Hide view`) | `关闭标签` / `Close tab` (when user-owned or idle) |
| **Computer** | `● 电脑控制中 · <app or virtual desktop>` (`Computer · <app>`) | `实时画面` / `Live view` | `暂停` / `Pause` + **`紧急停止`** / **`Emergency stop`** (`danger`) |
| **Phone** | `● 手机 · <device name>` (`Phone · <device>`) | `实时画面` / `Live view` | `释放手机` / `Release phone` |

- **Multiple concurrent devices**: When the same Bot holds two or more active device controls simultaneously (e.g., Browser + Phone), render compact clickable status chips in one single-row strip; clicking a chip focuses that modality in the right stage.
- **Urgent visual escalation**: When any active modality requires human intervention (`browser_request_help`, pending JS dialog / file chooser / blocked download, `phone_handoff(to_user)`, or pending Computer approval), the bar highlights with `warning` semantic tint and swaps the primary button to the concrete intervention verb (`接管浏览器` / `Take over browser`, `处理手机` / `Handle on phone`, `查看审批` / `Review approval`).

#### B. Inline Device Cards in the Direct Timeline

- **Quiet activity card**: Compact card in the Bot stream showing modality icon, target label, status badge, and step summary; clicking opens/focuses that modality inside `Bot Live Stage`.
- **Human-in-the-loop (HITL) cards**:
  - **Browser Help / Dialog / Download**: Clearly names the reason from `browser_request_help` / `BrowserDialogRequest` / `BrowserDownloadState::Blocked` with primary CTA `打开浏览器处理` (`Open browser`) and (when paused for user) `我已处理完，交还 Bot` (`Hand back to Bot`).
  - **Computer Risk Approval**: Reuses Bot Space's existing `Needs-You` security approval card (`BotNeedsYouEntry`), adding a quiet secondary action `查看桌面` (`View desktop`) so the user can inspect the live desktop frame before clicking Allow Once / Deny.
  - **Phone Handoff (`phone_handoff` / `phone_present_to_user`)**: Displays the exact handoff `reason` (e.g., SMS code, password, payment) with primary CTA `打开手机画面` (`Open phone view`) and `处理完成，交还 Bot` (`Return to Bot`).

### 3.2 Layer 2: Unified Right Companion Stage (`Bot Live Stage`, `apps/desktop`)

Hosted directly inside `render_bot_nsh_main` (`apps/desktop/src/bot_nsh_host.rs`) as a resizable right split pane beside `bot-nsh-main`, completely independent of `CodeWorkbench`.

#### A. Unified Single-Row Stage Header (`36–40 px`)

- **Leading**:
  - When **1 active/open slot** exists: modality icon + concise title (page title / app / phone name / canvas title) + live semantic status dot.
  - When **2+ active/open slots** exist in this Bot session: compact segmented switcher (`浏览器` | `电脑` | `手机` | `画布`) showing only modalities currently present in this session (never empty placeholder tabs).
- **Trailing (consistent across all modalities)**:
  1. **Pop-out (`弹出浮窗` / `Pop out`)**:
     - Computer / Phone: detaches into `ComputerPanelMode::Floating` (frameless rounded PiP) or `Window` via existing `ComputerSurfaceEvent::DockRequested(false)` / `PhoneSurfaceEvent::DockRequested(false)`.
     - Browser: opens in a clean standalone floating browser preview window (no IDE chrome) when requested (Phase 2/3).
     - Agent Canvas: keeps existing external open / export PNG / quote actions in its secondary bar.
  2. **Fullscreen (`全屏` / `Fullscreen`)**: Expands the active stage slot across the full Bot main stage (same behavior as `BotCanvasManager::side_panel_is_fullscreen()`).
  3. **Collapse (`收起` / `Hide`)**: Collapses the right stage pane without terminating the underlying device session.

#### B. Responsive Layout, Width Presets & Inspector Coexistence

| Active Slot | Min Width | Default Width | Max Share | Rationale |
| --- | --- | --- | --- | --- |
| **Browser / Computer / Agent Canvas** | `360 px` | `520–560 px` | `62%` | Landscape aspect ratio; preserves comfortable chat reading width (`>= 420 px`). |
| **Phone** | `320 px` | `380 px` | `46%` | Portrait `9:19.5` aspect ratio; avoids wasting horizontal canvas or cramping chat. |

- **Drag resize handle**: 1 px hairline divider with 6 px invisible hit target between `bot-nsh-main` and `Bot Live Stage`; remembers last user-dragged width per orientation bucket (landscape vs portrait), clamped to keep `bot-nsh-main >= 420 px`.
- **Narrow desktop windows (`< 1040 px`)**: Opening `Bot Live Stage` recommends or falls back cleanly to **Fullscreen** (Browser/Canvas) or **Floating PiP** (Computer/Phone) rather than squashing the chat stream below `380 px`.
- **Coexistence with Bot Inspector Drawer**: Opening the Bot Inspector keeps its existing right-edge overlay drawer semantics (`crates/vibex-bot-ui/src/lib.rs`) temporarily layered over the right edge without destroying or stopping `Bot Live Stage`; pressing `Esc` or closing Inspector immediately reveals the live stage intact.

#### C. Auto-Open Restraint Policy

- **Default quiet mode**: Background or routine `browser_*`, `computer_*`, or `phone_*` tool execution surfaces the **Layer 1 Live Control Bar** immediately, **without** forcibly opening the right split pane and shifting the user's reading position.
- **Automatic open (or prominent focus)**: Triggered only when:
  1. Human intervention is explicitly required (`browser_request_help`, blocking JS dialog, file chooser, blocked download, `phone_handoff(to_user)`, or Computer risk approval when user clicks `查看桌面`);
  2. The user explicitly clicks `查看画面` / `实时画面` / inline device card / `+` menu launch;
  3. The user enables an optional preference `"Auto-open Live Stage when Bot controls devices"` (off by default for quietness; Computer `AgentSessionStarted` in Bot mode respects this preference instead of always popping an external window).

### 3.3 Layer 3: Proactive Launch & Settings Consolidation

1. **Composer `+` Menu — "Open device stage" (`打开设备舞台`)**:
   - Allows the user to prepare state before asking the Bot to act (e.g., log into a site in the embedded browser, inspect virtual desktop, or verify a paired phone).
   - Menu items (shown only when the underlying capability is available/paired):
     - `打开浏览器` (`Open browser`) — creates/focuses a user-owned Bot browser tab inside `Bot Live Stage` (supports login state import).
     - `打开电脑画面` (`Open computer view`) — opens `ComputerSurface` docked in `Bot Live Stage`.
     - `预览已连接手机` (`Preview connected phone`) — opens `PhoneSurface` for the active/selected paired phone.
2. **Bot Inspector → `This computer` (`本机电脑`) Tab**:
   - Consolidates Bot-scoped device permissions and host status alongside the existing Bot SayGo and Host Readiness cards: Browser login-state/download policy shortcut, Computer control scope (host vs isolated virtual desktop), and connected Phone devices.

---

## 4. Modality-Specific Contracts

### 4.1 Embedded Browser (`BrowserSurface`)

- **Event routing in Bot mode**: `BotStageManager` subscribes to `BrowserServiceEvent` (in addition to `UiBridgeMessage` already handled by `BotCanvasManager`):
  - `AgentControlChanged { agent_session_id, active }` → maps `agent_session_id` via `bot_shell.session_to_bot` to update the Bot's Live Control Bar state.
  - `TabOpened { session_id, tab_id }`, `TabChanged(tab_id)`, `TabClosed(tab_id)`, `SessionChanged(session_id)` → maintains the Bot session's browser tab list inside the Browser stage slot (filtering out internal `UiSurface` HTML canvas tabs, which stay under the Agent Canvas slot!).
  - `DialogOpened(request)` / `DialogClosed(tab_id)` → forwards directly to `BrowserSurface::show_dialog` and escalates the Live Control Bar / inline card to urgent.
  - `FileChooserOpened(tab_id)` + `BrowserSurfaceEvent::FileChooserPickRequested` → opens the native OS file picker owned by `VibexWorkbench` and submits the chosen path back through `BrowserTransport` (exact parity with `CodeWorkbench`).
  - `Download(download)` → renders download progress / blocked-download allow prompt directly inside `BrowserSurface`.
- **Human Takeover & Handback (`browser_request_help`)**:
  - When `BrowserExecutionSource::User` is set because the Agent called `browser_request_help` (or the user manually paused/took over), `Bot Live Stage` renders a prominent top handoff strip directly below the stage header showing the help reason and a primary green CTA **`我已处理完，交还 Bot`** (`Hand back to Bot`) calling `resume_agent_operations(&session_id)`.
- **Diagnostics & Ledger**: Console, Network, and Action Ledger drawers stay collapsed by default behind compact footer toggles so non-technical Bot users see a clean browser viewport first.
- **No Project Editor Leak**: `BrowserSurfaceEvent::SourceLocated` is ignored in Bot mode.

### 4.2 Computer Use (`ComputerSurface`)

- **Event routing in Bot mode**:
  - `ComputerServiceEvent::AgentSessionStarted { session_id, agent_session_id }`: When `agent_session_id` belongs to a Bot (`bot_shell.session_to_bot`), update Bot live control state instead of unconditionally spawning a Project-mode window; open docked in `Bot Live Stage` if auto-open is enabled, or surface the Layer 1 Live Control Bar immediately.
  - `AgentControlChanged`, `Paused`, `Resumed`, `Stopped`, `ApprovalsInvalidated`, `LoopWarning`: Project directly into the Bot's Live Control Bar and inline timeline notice.
- **Dock ↔ PiP Seamless Switching**:
  - `ComputerSurfaceEvent::DockRequested(true)` while `bot_shell.bot_mode == true` docks `ComputerSurface` into `BotStageManager` (NOT the hidden Project right rail).
  - `ComputerSurfaceEvent::DockRequested(false)` or `ModeRequested(ComputerPanelMode::Floating | Window)` detaches cleanly into the existing frameless PiP or full interactive window while keeping the Live Control Bar synced.
- **Emergency Stop**: Always 1 click away on both the Live Control Bar and the `ComputerSurface` toolbar, plus global `Esc × 2` parity.

### 4.3 Phone Control (`PhoneSurface`)

- **Event routing in Bot mode**:
  - Subscribes to `PhoneRuntime::subscribe_leases()` to project active device lease, `device_id`, device display name, control state, and `phone_handoff` status into `BotSpaceSnapshot` for the owning Bot session.
- **Dock ↔ PiP Seamless Switching**:
  - `PhoneSurfaceEvent::DockRequested(true)` in `bot_mode` docks `PhoneSurface` into `BotStageManager` using the portrait width preset (`380 px` default).
  - `PhoneSurfaceEvent::DockRequested(false)` / `ModeRequested(...)` detaches into the existing portrait floating PiP window.
- **Handoff & Present-to-User**:
  - When `phone_handoff(direction: "to_user", reason)` is active, surface an urgent banner in both the chat card and the top of the Phone stage with direct tap/scroll/type forwarding plus **`处理完成，交还 Bot`** (`Return to Bot`, invoking `PhoneRuntime::handoff_device(..., FromUser)`).
  - Keep **`释放手机`** (`Release phone`, invoking `release_device`) directly reachable from both the Live Control Bar and stage header.
- **Strict Stream Hygiene**: Closing/collapsing the Phone stage slot, switching to another stage tab (e.g., Browser), or switching to another Bot MUST immediately stop the phone video stream (equivalent to `drop_embedded_phone_panel(true)`).

### 4.4 Agent Canvas (`UiSurfaceMode::Html` / `UiSurfaceMode::McpApp`)

- Existing inline live canvas embedding (`BOT_HTML_CANVAS_COMPONENT`) and side-panel promotion in `apps/desktop/src/bot_canvas.rs` remain 100% intact and become the `BotStageSlot::Canvas` variant inside `BotStageManager`.
- Zero double-mounting invariant (`side_panel_surface_id` suppresses inline mount while promoted to side stage) is preserved unchanged.

---

## 5. Shared Data Contracts (`crates/vibex-bot-ui` ↔ `apps/desktop`)

### 5.1 Snapshot Projection (`crates/vibex-bot-ui/src/bridge.rs`)

Add compact, framework-neutral projections onto `BotSpaceSnapshot` for Desktop Bot Space (`crates/vibex-bot-ui`):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotStageModality {
    Canvas,
    Browser,
    Computer,
    Phone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotDeviceAttentionState {
    /// Bot is running normally in the background.
    Active,
    /// Paused by user or awaiting manual resume.
    Paused,
    /// Requires immediate human intervention (help request, dialog, handoff, or approval).
    NeedsHuman,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotLiveDeviceControl {
    pub modality: BotStageModality,
    /// Stable target key (`tab_id`, `computer_session_id`, `device_id`, or `surface_id`).
    pub target_id: String,
    /// Concise user-facing title (e.g., `"github.com"`, `"Figma"`, `"Pixel 8 Pro"`).
    pub title: String,
    /// Optional concise reason when `attention == NeedsHuman`.
    pub attention_reason: Option<String>,
    pub attention: BotDeviceAttentionState,
    /// True when the user can hand control back to the Bot directly.
    pub can_hand_back: bool,
    /// True when this modality is currently displayed in `Bot Live Stage`.
    pub stage_open: bool,
}
```

On `BotSpaceSnapshot`:
- `pub active_device_controls: Vec<BotLiveDeviceControl>` — active controls for the currently viewed Bot session (empty when none).
- `pub active_stage_modality: Option<BotStageModality>` — modality currently open in `Bot Live Stage` (replaces/extends `active_canvas_surface_id`).

### 5.2 Commands (`BotSpaceCommand` in `crates/vibex-bot-ui/src/bridge.rs`)

```rust
OpenBotStage {
    bot_id: BotId,
    modality: BotStageModality,
    target_id: Option<String>,
},
CloseBotStage {
    bot_id: BotId,
},
HandBackBotDeviceControl {
    bot_id: BotId,
    modality: BotStageModality,
    target_id: String,
},
EmergencyStopBotComputer {
    bot_id: BotId,
},
ReleaseBotPhone {
    bot_id: BotId,
    device_id: String,
},
```

### 5.3 Host State (`apps/desktop/src/bot_stage.rs`, evolving `bot_canvas.rs`)

`BotStageManager` (owned by `BotShellState`) coordinates:
- `canvas: BotCanvasManager` (existing inline HTML canvas slots + side-panel canvas meta)
- `browser: Option<BotBrowserStageState>` (active Bot `BrowserSessionId`, tab list excluding HTML canvas tabs, `Entity<BrowserSurface>`, active `BrowserTabId`, help/handoff prompt state)
- `computer: Option<Entity<ComputerSurface>>` (docked Computer surface when docked into Bot Live Stage)
- `phone: Option<(String, Entity<PhoneSurface>)>` (docked Phone surface + `device_id`, dropped immediately on hide/tab-switch to stop video encoding)
- `active_slot_by_bot: HashMap<BotId, BotStageSlot>` + `open: bool` + `fullscreen: bool` + `landscape_width_px: f32` + `portrait_width_px: f32`

---

## 6. Cross-Surface Scope (Desktop, Mobile Native & TUI)

Per [UI Architecture Boundary](../../architecture/ui-boundary.md), platform support is intentionally scoped to avoid bloated cross-device control UI on smaller/text clients:

| Surface | Embedded Browser | Computer Use | Phone Control | Agent Canvas (`Html` / `McpApp`) |
| --- | --- | --- | --- | --- |
| **Desktop (`apps/desktop`)** | Full (`Bot Live Stage` + Live Control Bar + HITL) | Full (`Bot Live Stage` ↔ PiP + Emergency Stop) | Full (`Bot Live Stage` portrait ↔ PiP + Handoff) | Full (inline + `Bot Live Stage`) |
| **Mobile (`apps/mobile`)** | Not supported | Not supported | Not supported | **Supported** (inline card + native full-height Canvas Sheet) |
| **TUI (`apps/tui`)** | Not supported | Not supported | Not supported | Not supported |

- **Mobile (`apps/mobile`, `crates/vibex-mobile-ui`)**:
  - Supports **Agent Canvas only** in Bot sessions (inline card + native bottom/full-height Sheet view for HTML / MCP App surfaces, reusing semantic tokens from `crates/vibex-ui/theme/tokens.json`).
  - Does **not** project or render the Live Control Bar, Browser stage, Computer preview, or Phone control stage.
- **TUI (`apps/tui`)**:
  - Explicitly out of scope for `Bot Live Stage`; no TUI stage, device bar, or canvas UI is added.
- **Remote Desktop Authorities (`apps/desktop` driving a remote `DesktopRuntime`)**:
  - `Bot Live Stage` achieves full local-to-remote parity for Embedded Browser, Computer Use, Phone Control, and Agent Canvas by consuming `BrowserBackend`, `ComputerBackend`, and `PhoneBackend` over Remote v2 (`BrowserRpc`/`ComputerRpc`/`PhoneRpc` + `BrowserFrame`/`ComputerFrame`/`PhoneScreenFrame` binary streams) gated by `BackendCapabilitySnapshot` (`browser_frames`, `computer_frames`, `phone_frames`).
  - While local authorities retain zero-latency in-process broadcast event bridges, remote authorities drive `BotStageManager` through a lightweight 3-second polling bridge keyed to `authority_generation` and stop streaming immediately on stage collapse, modality switch, or disconnect.

---

## 7. Phased Implementation Plan & Acceptance Gates

### Phase 1: `BotStageManager` Foundation + Full Embedded Browser Parity in Bot Mode
- **Scope**:
  1. Introduce `BotStageModality`, `BotDeviceAttentionState`, `BotLiveDeviceControl`, and `BotSpaceCommand` variants in `crates/vibex-bot-ui/src/bridge.rs`.
  2. Refactor/wrap `apps/desktop/src/bot_canvas.rs` into a unified `BotStageManager` (`apps/desktop/src/bot_stage.rs` + `bot_canvas.rs`), preserving 100% of existing Agent Canvas inline + side-panel behavior while adding the unified stage header (conditional modality switcher, fullscreen, collapse, drag resize).
  3. Wire `BrowserServiceEvent` (`TabOpened`, `TabChanged`, `TabClosed`, `DialogOpened`, `DialogClosed`, `FileChooserOpened`, `Download`, `SessionChanged`, `AgentControlChanged`) for Bot sessions directly into `BotStageManager` (strictly filtering out Agent Canvas HTML tabs and suppressing `SourceLocated`).
  4. Render the Layer 1 **Live Control Bar** above the composer in `crates/vibex-bot-ui/src/chat.rs` for Browser control + urgent `browser_request_help` / dialog / download banner + `我已处理完，交还 Bot` handback (`resume_agent_operations`).
  5. Wire `BrowserSurfaceEvent::FileChooserPickRequested` in Bot mode to the desktop file picker.
- **Acceptance & Verification**:
  - Starting a Bot browser task never opens `CodeWorkbench`.
  - Clicking `查看画面` opens `BrowserSurface` in `Bot Live Stage` with working address bar, tabs, direct input, JS dialog, file chooser, and download prompt.
  - Triggering `browser_request_help` highlights the Live Control Bar and renders the handback bar; clicking `我已处理完，交还 Bot` resumes `BrowserExecutionSource::Agent`.
  - Collapsing the stage stops screencast frame acks without closing the tab; switching Bots isolates stage visibility and reclaims GPU textures via `OrphanTextures`.
  - Unit tests in `vibex-bot-ui` (Live Control Bar states) + `cargo clippy -p vibex-bot-ui -p vibex-desktop --all-targets -- -D warnings`.

### Phase 2: Computer Use & Phone Control Integration (Stage Dock ↔ Floating PiP)
- **Scope**:
  1. Route `ComputerServiceEvent` (`AgentSessionStarted`, `AgentControlChanged`, `Paused`, `Resumed`, `Stopped`, `ApprovalsInvalidated`, `LoopWarning`) for Bot sessions into `BotShellState` → `active_device_controls` instead of forcing Project-mode panels.
  2. Route `ComputerSurfaceEvent::DockRequested(bool)` and `PhoneSurfaceEvent::DockRequested(bool)` cleanly to `BotStageManager` whenever `bot_shell.bot_mode == true`, supporting seamless bidirectional **Stage Dock ↔ Floating PiP / Full Window** switching.
  3. Add portrait-adapted stage width (`380 px` default, `320 px` min) for `PhoneSurface` and enforce strict stop-stream-on-hide whenever the Phone slot is collapsed, switched away from, or the user leaves the Bot.
  4. Wire `EmergencyStopBotComputer` (Live Control Bar + stage header), `ReleaseBotPhone`, `phone_handoff(to_user)` urgent banner + `HandBackBotDeviceControl`, and `查看桌面` shortcut on Bot Computer security approval cards.
- **Acceptance & Verification**:
  - Bot invoking `computer_*` or `phone_*` surfaces the Live Control Bar immediately; clicking `实时画面` opens the live surface docked in `Bot Live Stage`, and clicking `弹出浮窗` pops it out to PiP and back without breaking the session.
  - Hiding the Phone stage or switching to another stage tab stops phone frame encoding immediately.
  - Emergency Stop halts `ComputerRuntime` within 1 click from either the Live Control Bar or stage header.
  - `cargo clippy --all-targets -- -D warnings` + targeted `vibex-bot-ui` & desktop unit tests.

### Phase 3: Proactive Launch (`+` Menu), Inspector Consolidation & Polish
- **Scope**:
  1. Add the conditional `"Open device stage"` (`打开设备舞台`) section to the Bot composer `+` menu (`打开浏览器` / `打开电脑画面` / `预览已连接手机`) so users can pre-authenticate or inspect devices before prompting the Bot.
  2. Add optional `"Auto-open Live Stage on device control"` toggle and consolidate Browser / Computer / Phone readiness & device summaries inside Bot Inspector → `This computer` (`本机电脑`) tab (`crates/vibex-bot-ui/src/inspector.rs`).
  3. Add narrow-window responsive fallback (`< 1040 px` → fullscreen or PiP guidance) and verify Bot Inspector overlay coexistence (`Esc` closes Inspector without tearing down Live Stage).
- **Acceptance & Verification**:
  - User can manually open Browser from `+` menu, log in to a site, and ask the Bot to continue on that logged-in tab.
  - Narrow-window & Inspector-overlay GPUI layout verification; `reduced_motion` verified.

### Phase 4: Mobile Native Agent Canvas Support
- **Scope**:
  1. Ensure Bot sessions in `crates/vibex-mobile-ui` render **Agent Canvas only** (`UiSurfaceMode::Html` / `UiSurfaceMode::McpApp`): compact inline summary/preview card in the Bot chat stream + native full-height Canvas Sheet when opened, styled with shared tokens from `crates/vibex-ui/theme/tokens.json`.
  2. Explicitly keep Browser, Computer, and Phone live-control bars, stages, and preview sheets absent on Mobile and TUI.
- **Acceptance & Verification**:
  - `pnpm check:mobile-native`, `cargo test -p vibex-ui --locked`, `cargo test -p vibex-mobile --locked`.
