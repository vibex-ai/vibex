# Vibex Bot SayGo Surface & Interaction Specification

- **Status**: Proposal / Engineering Contract (ready for phased implementation)
- **Product Naming**: Unified across all locales as **Vibex Bot SayGo** (full brand name), **Bot SayGo** (titles, cards, dialogs, summaries, shortcut group), and **SayGo** (compact buttons, status pills, narrow badges). Internal Rust types, RPCs, and persisted config keys retain `BotLiveCoPilot*` for backward compatibility.
- **Primary Surface**: Desktop (`apps/desktop`, GPUI + `crates/vibex-bot-ui`). Mobile (`apps/mobile`) and TUI (`apps/tui`) stay protocol-compatible only (no dedicated Bot SayGo UI surfaces).
- **Related specs**:
  - [Vibex Bot SayGo Runtime Specification](../runtime/bot-live-copilot.md)
  - [Architecture Baseline](../../architecture/baseline.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)
  - [Desktop Components](desktop-components.md)
  - [Desktop Styling & Themes](desktop-styling-themes.md)
  - [Desktop Surfaces](desktop-surfaces.md)
  - [Mobile Native](mobile-native.md)
  - [TUI Session State](tui-session-state.md)

---

## 1. Mental Model & Design Thesis

During a Bot SayGo session, the user's primary focus is on the target desktop application (browser, editor, terminal, mail, spreadsheet), **not** on Vibex's main window. The interface must stay native, quiet, restrained, and immediately intelligible without learning internal runtime abstractions.

### 1.1 Four User-Facing Concepts

Never expose internal crate or transport concepts (`RealtimeWire`, `DeicticPointerTracker`, `CuaDriverCli`) in UI copy. Expose only four user-level concepts:

1. **SayGo Mode** (`只指不点` / `Guide`, `协同操作` / `Co-op`, `看我示范` / `Show me`): how much control the Bot has.
2. **What I am pointing at**: passive mouse pointing, `Alt/Option` circle-to-show, or text selection — acknowledged immediately by the Bot avatar's gaze.
3. **What the Bot is doing**: one compact 6-state Floating Bot Companion plus restrained on-screen target previews.
4. **What needs my decision**: a Target-Anchored Confirm Pill right beside the target control, dismissible or resolvable by click, keyboard, or owner voice.

### 1.2 Mandatory GPUI Kit & Vibex Surface Invariants

1. **Tokens before literals**: All surface fills, text colors, hairlines, radii, and semantic status indicators MUST resolve from `cx.theme()` / `SpaceTheme` (`crates/vibex-ui/theme/tokens.json`), plus the Bot's existing `tile_color` identity token. Never hard-code raw hex/RGB values in feature components.
2. **State must never rely on color alone**: Every Bot SayGo phase combines three cues: status indicator dot, concise localized status text, and Bot avatar expression (`BotExpressionState`).
3. **Desktop before web convention**:
   - Every essential action is reachable by keyboard shortcut and visible control; critical actions (Mute, Pause/Resume, Stop, Expand) MUST NEVER be hidden behind hover.
   - Use the default arrow cursor on controls; use crosshair only while the `Alt/Option` laser-circle modifier is actively held.
   - `Button` for every in-app command (`primary` reserved for the single default commit in a decision region; `danger` for destructive commitments; `ghost`/`outline` for quiet chrome). Never style an in-app action as an underlined link.
4. **Vibex copy rules**:
   - Name the concrete verb and object (`允许点击「发送」` / `Allow clicking "Send"`, `结束 SayGo` / `End SayGo`, `切换控制权` / `Switch control`) instead of vague `确定` / `OK` / `Yes`.
   - **No trailing ellipses**: Never append `…` or `...` to buttons, menu items, or dropdown triggers, even when opening a sheet, dialog, or OS Settings (`打开系统设置` / `Open System Settings`, `查看账本` / `View ledger`).
   - Omit terminal periods from buttons, headings, tabs, and short status labels; keep full punctuation in explanatory sentences and error recovery lines.
5. **Focus & overlay hygiene**:
   - Opening the Floating Bot Companion or Click-Through Overlay MUST NOT steal keyboard focus (`focus: false`) from the user's active desktop window.
   - Single `Esc` dismisses the topmost dismissible overlay (Confirm Pill, expanded drawer, or Guide ink) and restores focus to its trigger or the target application.
   - `Esc × 2` within 1 s triggers global hard stop (`HardStopped`).
6. **Reduced motion**: Honor system reduced-motion preferences — disable pulsing audio rings, bounce/hop motion, and glide animations while keeping every phase and target clearly legible via static indicators and crisp text.

---

## 2. Surface 1: Main Workbench Integration (`crates/vibex-bot-ui` & `apps/desktop`)

Bot SayGo integrates into the existing Bot workspace without adding a separate sidebar section or modal onboarding wizard.

### 2.1 Direct Bot Chat Header Entry (`crates/vibex-bot-ui/src/chat.rs`)

- **Placement**: Trailing action cluster of `render_direct_chat_stage` header, beside the existing Inspector toggle.
- **States**:
  - *Idle (no Bot holding desktop lease)*: quiet default/outline button `开启 SayGo` / `Start SayGo` (with microphone icon; tooltip shows global shortcut `Ctrl+Shift+Space` / `⌘⇧Space`).
  - *Active on this Bot*: compact status button with subtle semantic dot `SayGo 中` / `SayGo Live` and trailing `结束` / `End` action (or opens/focuses the Floating Companion if minimized).
  - *Active on another Bot (`Bot A`)*: clicking `切换 SayGo` / `Switch SayGo` on `Bot B` opens a compact confirmation `AlertDialog`:
    - Title: `切换 Bot SayGo 给「Bot B」？` / `Switch Bot SayGo to "Bot B"?`
    - Body: `「Bot A」当前的 Bot SayGo 会话将结束，并把摘要保存到其主对话。` / `The active Bot SayGo session for "Bot A" will end and save a summary to its home chat.`
    - Actions: `取消` (`Cancel`) + primary `切换控制权` (`Switch control`).
  - *Unavailable (missing realtime provider or permissions)*: button remains clickable (never silently dead) and opens the Inspector `本机电脑` (`This computer`) tab scrolled directly to the inline prerequisite checklist.

### 2.2 Inspector → `This computer` (`本机电脑`) Tab (`crates/vibex-bot-ui/src/inspector.rs`)

Extend `render_bot_computer_tab` with two clean, flat sections (no nested cards inside cards):

1. **Bot SayGo Configuration**:
   - `驱动方式` / `Backend mode`: two-segment choice so users are never locked into a single vendor:
     - `原生全双工` / `Native full-duplex` — lowest latency (`300–600 ms`); selects any configured OpenAI-Compatible Realtime endpoint (cloud or local `vLLM-Omni` / `SGLang-Omni` such as `MiniCPM-o 4.5`), Gemini Live, or Qwen-Omni-Realtime, with an optional custom WebSocket URL field for self-hosted/local Omni servers.
     - `通用模型组合` / `Composed (any vision model)` — reuses any vision-capable model already configured in Vibex `Model Gateway` or Provider Profiles (Claude, GPT, DeepSeek, OpenRouter, Ollama) paired with a selectable `语音识别` (`STT`, cloud or local loopback Whisper/ONNX) and optional `语音播报` (`TTS`, Off / System voice / Local / Cloud).
   - Both options show one calm inline line naming data destination and expected responsiveness (e.g., `仅本机环回地址 · 音频不出本机` when using local Omni or local loopback STT + Ollama).
   - `SayGo 模式` / `SayGo mode`: segmented control (`只指不点` / `协同操作` / `看我示范`), seeded from `BotAutonomyPreset`.
   - `默认共享画面` / `Default screen scope`: `Select` (`当前窗口` default / `整个屏幕` / `隔离虚拟桌面`).
   - `鼠标指向与圈选` / `Pointer guidance (point & circle)`: `Switch` (enables cursor/trail compositing + AX hit-test + polite yielding).
   - `语音播报回复` / `Speak replies`: `Switch` (default on; disabling keeps silent text captions + overlay).
   - `空闲自动断开` / `Idle timeout`: bounded selector (`1 min` / `3 min` / `5 min` / `15 min`).
   - `快捷键` / `Shortcuts`: read-only monospace summary (`⌃⇧Space` toggle, `⌃⇧M` mute, `Alt` circle, `Esc×2` stop) with remap trigger.
2. **Host Readiness & Permissions (Inline, Read-Only Probe)**:
   - Displays exact probed rows from `BotLivePlatformCapabilities`:
     - `桌面驱动` / `Desktop driver` (`cua-driver 0.79.x` status + `升级` / `Install` button when below floor);
     - `屏幕录制` / `Screen Recording`, `辅助功能` / `Accessibility`, `麦克风` / `Microphone`, and (on macOS when required) `输入监听` / `Input Monitoring` — each showing `已授权` / `需要授权` / `需重启应用` plus a direct `打开系统设置` button;
     - On Linux Wayland, explicitly names the active compositor and honest overlay/yield capability (e.g., `GNOME Wayland 无全局悬浮标注层；切换「隔离虚拟桌面」可使用完整协同体验`).
   - Trailing `重新检测` / `Check again` button refreshes probes without starting a session.

### 2.3 Bot Home Timeline Summary Card (`BotTimelineEventKind::LiveCoPilotSummary`)

When a Bot SayGo session ends, append **one** compact, collapsible card to `bot.home_session_id` (matching the existing Worker delivery card grammar with a 2 px Bot identity accent bar):
- **Header**: `Bot SayGo 摘要` / `Bot SayGo summary` · duration (`4m 18s`) · neutral count badge (`6 次操作` / `6 actions`) · backend label (`原生全双工` or `通用模型组合`).
- **Body**: 2–5 concise bullet points summarizing completed actions, created `BotItem`s, delegated Workers, and saved memory entries.
- **Footer actions** (all `ghost` / `outline` Buttons, no ellipses):
  - `查看操作账本` / `View ledger` (opens redacted `ComputerAuditRepository` drawer);
  - `打开 Worker #<n>` / `Open worker #<n>` (jumps straight to delegated Worktree Workbench if any);
  - `撤销记忆` / `Undo memory` (only shown when memory entries were written during the session);
  - `继续 SayGo` / `Resume SayGo` (starts a new Bot SayGo session with the summary as brief context).

---

## 3. Surface 2: Floating Bot Companion Pill (`apps/desktop`, GPUI `WindowKind::Floating`)

Implemented as a dedicated frameless, transparent, always-on-top GPUI floating window (`WindowKind::Floating`, `WindowDecorations::Client`, `titlebar: None`, `focus: false`), automatically excluded from screen capture (`ScreenCaptureKit` / `WDA_EXCLUDEFROMCAPTURE` / X11 filter).

### 3.1 Collapsed Pill (Default State)

Target geometry: compact horizontal capsule (`~15.5 rem × 2.875 rem`, scaling cleanly with `rem` zoom), draggable from any non-button area with smooth edge snapping to monitor work-area insets (`NSScreen.visibleFrame` / Win32 work area):

| Slot | Content | Behavior |
| --- | --- | --- |
| **Leading** | **3D Volumetric Bot Avatar** (`32 px` logical, reusing `crates/vibex-bot-ui/src/avatar.rs`) | Surface eyes continuously track the user's physical cursor via `GazeTarget`, giving instant peripheral confirmation that the Bot sees where the user is pointing. Subtle ring matches current phase. |
| **Center** | 2-line compact stack: Bot name + phase dot on line 1; single truncated status phrase on line 2 (`倾听中`, `已礼让 · 看你操作`, `正在操作 Mail`, `等待确认`, `已暂停`) | Never wraps or resizes the pill width jitterily; reflects real runtime `BotLiveCoPilotPhase`. |
| **Trailing** | 3 always-visible icon Buttons (with accessible names & shortcut tooltips): **Mic toggle**, **Pause / Resume**, **Expand drawer (`▾`/`▸`)** | Never hidden on hover. Mic shows distinct muted icon + muted styling when off. |

### 3.2 Expanded Companion Drawer

Toggling `▾` (or clicking the pill body) expands a clean anchored panel (`~19.75 rem` wide, expanding downward or upward automatically to stay inside the monitor work area):

1. **3-Mode Segmented Control**: `只指不点` (`Guide`) | `协同操作` (`Co-op`) | `看我示范` (`Show me`). End segments match container inner radius (`inner ≈ outer - gap`); active state uses surface fill + stronger foreground (never a leading vertical bar).
2. **Live Transcript Strip**: Bounded scrollable view (`max_h` ~7 rem) displaying the latest 2–3 spoken/typed exchanges with clear `你` / `Bot` labels (no raw tool JSON).
3. **Hybrid Text Composer**: Single-line input (`不便说话时可在此输入指令`) + compact `发送` (`Send`) button so users can inject precise strings or communicate silently without ending the Live session.
4. **Linked Background Worker Strip** *(conditional — shown only when active Workers were spawned or updated during this session)*: one row displaying Worker branch/status + `查看工作区` (`Open workspace`) button.
5. **Footer Band**: Compact capture-scope selector (`当前窗口` / `整个屏幕` / `隔离虚拟桌面`), concise shortcut hint (`Alt 圈选 · Esc×2 急停`), and a quiet destructive `结束 SayGo` (`End SayGo`) button.

### 3.3 Six-State Visual & Behavioral Mapping

| Runtime Phase | Status Dot | Avatar Expression & Gaze | Companion Status Copy | On-Screen Overlay |
| --- | --- | --- | --- | --- |
| `Listening` | `success` | Calm, eyes follow human cursor (`GazeTarget`) | `倾听中` / `Listening` | Subtle dwell ring only when user hovers >= 350 ms |
| `Watching` | `warning` | Attentive gaze locked on human cursor | `已礼让 · 看你操作` / `Yielded · watching` | Tracks human clicks/circles; shows step count in `Demonstrate` mode |
| `Acting` | `primary` | `Working` expression | `正在操作 <App>` / `Acting in <App>` | 200 ms pre-action target preview / Bot virtual cursor + 2 px shared-window rim |
| `Guide` | `info` | Calm, eyes look toward annotated target | `只指不点` / `Guide only` | Click-through highlight box, arrow & numbered step badge in Bot `tile_color` |
| `AwaitingConfirm` | `danger` | `NeedsYou` expression | `等待确认` / `Waiting for confirmation` | Target-Anchored Confirm Pill beside target element |
| `Paused` / `Stopped` | `muted` | `Paused` expression (desaturated) | `已暂停` / `Paused` | Cleared immediately; explicit `恢复` (`Resume`) control shown |

---

## 4. Surface 3: Click-Through SayGo Overlay

A native per-monitor transparent, click-through, focus-free layer (`AppKit NSWindow` with `ignoresMouseEvents = true` on macOS; `WS_EX_LAYERED | WS_EX_TRANSPARENT` on Windows; X SHAPE 1.1 on X11; `zwlr_layer_shell_v1` on supported Wayland compositors), rendered in pure Rust (`tiny-skia` + `cosmic-text`) and excluded from screen capture.

### 4.1 Four Restrained Visual Primitives

1. **Human Laser-Circle Cue (`Alt/Option` drag)**:
   - While the circle modifier key is held, the overlay briefly captures pointer drag so underlying apps are **never accidentally clicked**; releasing the modifier immediately restores 100% click-through.
   - Draws a clean dashed rounded highlight around the user's region plus a brief `已发给 Bot` / `Sent to Bot` tag that fades out cleanly after `1.5 s`.
2. **Bot Guide Annotations (`live_draw`)**:
   - Crisp `2 px` rounded outline around target bounds + optional smooth directional arrow + compact step pill (`① 点击导出`) styled in the Bot's `tile_color` with contrast-verified foreground text.
   - 100% click-through so the user can click straight through the highlight onto the real app button; auto-clears once the target state changes or after `Esc`.
3. **Pre-Action Ghost Cursor & Target Preview (`200 ms` lead)**:
   - Before executing a foreground or background click, previews the Bot's target box and virtual cursor (leveraging `cua-driver 0.79.x` synthetic agent cursor where enabled) for `200 ms` so actions never feel jarring or unpredictable.
4. **Shared Boundary Rim (`2 px`)**:
   - While actively streaming or acting, draws an ultra-subtle `2 px` perimeter hairline around the shared window or monitor so privacy boundaries stay continuously visible.

### 4.2 Graceful Degradation

- When the host compositor does not expose `zwlr_layer_shell_v1` (e.g., stock GNOME Wayland), the Overlay layer stays cleanly disabled without error spam: Guide instructions render inside the Companion drawer, and the `本机电脑` tab explicitly notes that switching capture scope to **`隔离虚拟桌面` (`VirtualDesktop`)** enables full pointer/circle/annotation Bot SayGo directly inside the Vibex GPUI viewport (`apps/desktop/src/computer_surface.rs`).

---

## 5. Surface 4: Target-Anchored Confirm Pill

Replaces disruptive main-window popups for risk-gated desktop actions during Bot SayGo.

### 5.1 Placement & Geometry

- Anchored immediately below the target control's bounding rectangle (`8 px` offset); flips above if insufficient bottom clearance, and clamps strictly within the target display's visible work area.
- When an action has no spatial target (e.g., launching an app or clipboard read), anchors near the upper-center of the active window (never covering the cursor).
- Excluded from screen capture; width bounded (`~17.5–20 rem`), rounded surface matching GPUI popover tokens + top elevation shadow.

### 5.2 Structure, Copy & Controls

- **Header**: Miniature Bot avatar (`22 px`) + bold object-verb title (`点击「发送」按钮` / `Click "Send"`), muted subtitle naming canonical app + risk reason (`Mail · 将对外发出邮件` / `Mail · Sends an external message`).
- **Countdown Bar**: Calm `3 px` hairline progress bar reflecting `COMPUTER_APPROVAL_TTL_MS`. Hovering the Confirm Pill pauses the countdown immediately; timeout resolves safely to `Deny`.
- **Footer**:
  - Leading compact hint: `Enter 或说“允许”` / `Enter or say "Approve"`.
  - Trailing buttons: `取消` (`Cancel`, default/outline) + **`允许点击`** (`Allow click`, `primary` for standard confirms; `danger` for irreversible/destructive classes such as `允许删除` / `Allow delete`).
- **Focus & Return**: Confirming or canceling closes the pill immediately and restores OS window focus to the target application before resuming execution.

---

## 6. Keyboard, Focus, Accessibility & Copy Contract

| Command | macOS Default | Windows / Linux Default | Focus & Behavior Invariant |
| --- | --- | --- | --- |
| Start / Stop Bot SayGo | `⌘⇧Space` | `Ctrl+Shift+Space` | Global shortcut; never steals focus from active app |
| Toggle Microphone | `⌘⇧M` | `Ctrl+Shift+M` | Cuts mic immediately; keeps vision & hybrid text composer alive |
| Laser-Circle Region to Bot | Hold `Option` + Drag | Hold `Alt` + Drag | Captures drag only while held; zero accidental clicks on underlying app |
| Approve Active Confirm Pill | `Enter` | `Enter` | Only when Confirm Pill holds focus or explicit confirm shortcut enabled |
| Dismiss Topmost Surface | `Esc` | `Esc` | Closes Confirm Pill → Guide ink → expanded drawer in strict top-down order; restores focus |
| Global Hard Stop | `Esc × 2` (`<= 1 s`) | `Esc × 2` (`<= 1 s`) | Immediately drops action queue, releases held keys/buttons, flushes TTS, enters `HardStopped` |

- **Accessibility**:
  - Every icon-only control (Mic, Pause, Expand) carries an explicit English A11y label and localized tooltip with its shortcut.
  - All controls use `rem`-based scale helpers (`gpui-kit` sizing) so zooming base font size preserves pill geometry, wrapping, truncation, and focus-ring clearance without clipping.
  - Contrast ratios on Confirm Pill, Guide step badges, and status text meet AA minimum in both Light and Dark themes across all Bot `tile_color` palettes (using `contrast_fg`).

---

## 7. Mobile (`nsh`) & TUI Scope Boundary (Non-Goal / Protocol-Compatible Only)

Following [Architecture Baseline](../../architecture/baseline.md) and [UI Architecture Boundary](../../architecture/ui-boundary.md):

- **Desktop (`apps/desktop`) is the sole Bot SayGo interaction surface.** Full-duplex voice, pointer grounding, click-through overlays, and `Demonstrate` recording are designed for an owner actively working at a desktop screen.
- **Native Mobile (`apps/mobile`, `crates/vibex-mobile-ui`) & TUI (`apps/tui`, `crates/vibex-tui`)**:
  - Dedicated Bot SayGo UI controls (floating voice overlays, remote pointer-tap preview sheets, TUI status bars, and approval hotkeys) are explicitly **out of scope**.
  - Remote v2 (`RemoteBotAction::LiveCoPilot*` and `BotEvent::LiveCoPilotEvent`) remains backward-compatible and clean so paired clients never fail decoding and can passively display archived session summaries in the Bot chat stream if opened later.

---

## 8. Surface Verification & Design Review Gates

Before marking any Bot SayGo surface milestone complete, automated tests and manual verification MUST confirm:

1. **GPUI / NSH automated tests**:
   - Direct Bot chat header renders `开启 SayGo` / `SayGo 中` states and single-Bot handover confirmation dialog without trailing ellipses (`…`) on any button or menu item.
   - Inspector `本机电脑` tab renders all capability/permission rows cleanly across `Light` and `Dark` themes, CJK + English locales, and narrow minimum pane widths without horizontal overflow.
   - Floating Bot Companion Pill maintains exact alignment spines and remains non-focus-stealing (`focus: false`) across collapsed and expanded states and all 6 `BotLiveCoPilotPhase` values.
   - Confirm Pill clamps inside monitor bounds (including multi-monitor negative offsets and Retina/HiDPI scaling), pauses countdown on hover, and denies safely on timeout or `Esc`.
2. **GPUI Kit Design Review Checklist**:
   - Primary task clear without guessing? Verified (one-click start, 3 modes, gaze-confirmed pointing).
   - Every control keeps its promise (object + verb + visible state)? Verified.
   - Hierarchy restrained (no competing badges, no shadows on flat inspector rows, single `primary` per decision)? Verified.
   - Keyboard-only & Reduced Motion parity verified in a real desktop window? Required before shipping M1 and M2.
