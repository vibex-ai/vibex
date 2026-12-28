# Vibex Bot Peer Link & Collaboration Surface Specification

- **Status**: Implemented Engineering Contract
- **Product Naming & Preset Vocabulary**:
  - Feature: **Bot Link** (`Bot 互联` / `Bot 互聯`)
  - Four presets: **Off** (`不互联` / `不互聯`), **Relay Only** (`只传话` / `只傳話`), **Review First** (`先审后发` / `先審後發`), **Trusted Link** (`信任互联` / `信任互聯`)
- **Primary Surface**: Desktop (`apps/desktop`, `crates/vibex-bot-ui`), with first-class compact parity on Native Mobile (`apps/mobile`, `crates/vibex-mobile-ui`) and TUI (`crates/vibex-tui`), plus optional notification/reply bridging via IM (`crates/im-channel`).
- **Related specs**:
  - [Vibex Bot Peer Link & Collaboration Runtime Specification](../runtime/bot-peer-collaboration.md)
  - [Architecture Baseline](../../architecture/baseline.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)
  - [Desktop Components](desktop-components.md)
  - [Desktop Composer & Sidebar](desktop-composer-sidebar.md)
  - [Desktop Styling & Themes](desktop-styling-themes.md)
  - [Desktop Surfaces](desktop-surfaces.md)
  - [Mobile Native](mobile-native.md)
  - [TUI Session State](tui-session-state.md)

---

## 1. Mental Model, Design Thesis & Copy Rules

Vibex Bot is designed to feel **simple, calm, and immediately usable** — never like an enterprise federation admin console. Every Bot Link collaboration workflow plugs directly into the existing 3-pane Bot workspace (`BotSidebarRoot` · `BotMainRoot` · `BotInspector` + `Needs you`) without introducing a new top-level navigation tab or multi-screen wizard.

### 1.1 Four User-Facing Concepts

Never surface internal transport or protocol names (`PeerInstance`, `RestrictedPeer`, `PeerBotOnly`, `PeerCollaborationEnvelope`, `bot_events.v1`) in routine UI copy. Expose only four human concepts:

1. **Linked Bots** (`Bot 互联` / `互联 Bot` / `Linked Bots`): external Vibex instances and their open Bots that you explicitly paired with.
2. **Link Permission** (`互联权限` / `Link permission`): one 4-option preset row (`不互联` / `只传话` / `先审后发` / `信任互联`) with one dynamic plain-language sentence explaining the active choice.
3. **Collaboration Card** (`协作卡片` / `Collaboration card`): an inline collapsible card inside your normal Bot chat showing live status, converged consensus, and next actions.
4. **Needs You Decisions** (`需要你` / `Needs you`): one unified card surface where the receiving owner reviews drafts, answers questions, approves consensus, or claims handed-off tasks.

### 1.2 Mandatory GPUI Kit & Vibex Surface Invariants

1. **Zero clutter before opt-in**: When a user has zero linked peer instances, the left sidebar MUST NOT render an empty "Linked Bots" section. Discovery remains quietly available via the sidebar `+` menu (`Bot 互联` / `Bot Link`) and Bot Settings.
2. **Tokens before literals**: Resolve all fills, borders, text hierarchy, radii, spacing, and semantic status colors from `cx.theme()` / `SpaceTheme` (`crates/vibex-ui/theme/tokens.json`). Never embed raw hex or RGB literals in UI components.
3. **State must never rely on color alone**: Every peer availability and collaboration phase pairs a restrained indicator dot with explicit localized text (`在线` / `Online`, `离线` / `Offline`, `等待对方回复` / `Waiting on Peer`, `已达成共识` / `Consensus ready`).
4. **Desktop before web convention**:
   - Use `Button` (`primary` for the single default decision commit, `outline`/`default` for ordinary actions, `ghost` for quiet chrome, `danger` only for destructive disconnect/revoke). Never use underlined Link styling for in-app commands.
   - Use the default arrow cursor on controls; reserve pointing-hand cursor strictly for external URLs (such as a linked PR URL).
   - Never hide essential actions behind hover-only toolbars; keep secondary actions in `DropdownMenu` or `ContextMenu` with full keyboard access.
5. **Vibex copy rules**:
   - Name the concrete verb and target object (`发给 <对方>` / `Send to <Peer>`, `仅告知我的 Bot` / `Keep for my Bot only`, `接下并交给我的 Bot` / `Claim & run with my Bot`, `断开互联` / `Disconnect`). Never use vague `确认` / `OK` / `Yes`.
   - **No trailing ellipses**: Never append `…` or `...` to buttons, menu items, or dropdown trigger labels (`Bot 互联`, `管理互联`, `打开详情` — not `Bot 互联…`).
   - Omit terminal periods from buttons, tabs, badges, headings, and short status phrases; keep full punctuation in explanatory descriptions and recovery messages.
6. **Exact localization table for the 4 presets**:

| Enum (`BotPeerLinkPreset`) | Simplified Chinese | Traditional Chinese | English | Dynamic Inline Explanation (zh-CN / EN) |
| --- | --- | --- | --- | --- |
| `Off` | `不互联` | `不互聯` | `Off` | 不参与 Bot 互联，只有我能用。 / Hidden from linked Bots; private to you. |
| `RelayOnly` | `只传话` | `只傳話` | `Relay Only` | 只替我收问题，必须由我本人回答。 / Forwards questions to you; never replies automatically. |
| `ReviewBeforeSend` | `先审后发` | `先審後發` | `Review First` | Bot 先查资料起草，我点确认后再发回。 / Drafts replies from work context and waits for your approval to send. |
| `TrustedAuto` | `信任互联` | `信任互聯` | `Trusted Link` | 能查到的工作信息直接回，拿不准再问我。 / Replies and negotiates within work scope; asks you when uncertain or before local edits. |

---

## 2. Flow 1: Adding a Bot Link (`Bot 互联` Dialog)

### 2.1 Entry Points
- **Sidebar `+` menu** (`crates/vibex-bot-ui/src/sidebar/menus.rs`): Add `Bot 互联` / `Bot Link` directly alongside `新建 Bot` / `New Bot` and `新建群聊` / `New group`.
- **Bot Settings → Links & Remote** (`crates/vibex-bot-ui/src/inspector/settings.rs`): Trailing `添加 Bot 互联` / `Add Bot Link` button in the Bot Link section header.

### 2.2 Compact 1-Step Dialog Layout
Sized for a focused decision (not a multi-step wizard), with an incoming LAN approval banner (when requests arrive), a two-tab switcher at the top, and one shared default-permission bar at the bottom:

1. **Incoming LAN Approval Banner** (shown automatically when a nearby peer initiates a one-click LAN Bot Link handshake against the open `PeerBotOnly` pairing window): displays requester display name, 6-digit verification code, and `同意互联` (`Approve link`) / `拒绝` (`Decline`) buttons.
2. **Tab A — `局域网发现 / 配对码` (`LAN & Pairing Code`)**:
   - **LAN Nearby section** (populated via DNS-SD/mDNS on `_vibex._tcp.local.`): list rows showing peer display name, transport badge (`局域网直连` / `LAN`), and trailing primary `发起互联` (`Link now`) button that starts a direct zero-config or HTTPS LAN handshake and displays the 6-digit verification code until approved.
   - **Pairing code input**: single-line input (`粘贴对方发来的 Bot 互联配对码或链接` / `Paste Bot Link pairing code or link`) + `连接` (`Connect`) button (automatically routes over LAN TLS, Tailnet, or E2EE Relay as advertised by the offer).
3. **Tab B — `生成互联邀请码` (`Create Invite`)**:
   - Displays a one-time short-lived pairing code (`10 min` TTL) and QR code with a `复制配对码` (`Copy code`) button and a single calm scope line: `仅授权受限 Bot 互联权限，不开放本地文件或会话读取权限。`
4. **Shared Bottom Strip — Default Bot Link Permission for This Peer**:
   - One row of 3 chips: `只传话` | `先审后发` *(pre-selected, marked recommended)* | `信任互联`, followed by its 1-line explanation.
   - Completing pairing saves the peer immediately with that default preset so collaboration works on the very first try.
5. **Disconnecting / Revoking**:
   - Accessible from the linked peer row's `ContextMenu` or Settings detail row via `断开互联` (`Disconnect`).
   - Uses a compact confirmation dialog naming the consequence (`正在进行的 Bot 互联协作将被取消，对方将无法再访问你的 Bot。`), actions `取消` (`Cancel`) + destructive `断开互联` (`Disconnect`).

---

## 3. Flow 2: Initiating Questions & Collaboration (Requester Side)

### 3.1 Primary Path: Inline `@PeerBot` in Your Own Bot Chat (`crates/vibex-bot-ui/src/chat.rs`)
- Extend the existing `@` mention popover in the Bot composer with a quiet second group below local Bots: **`互联 Bot` (`Linked Bots`)**, showing online/offline state and each linked peer's discoverable Bot(s) (e.g., `@PeerA · 后端助手`).
- Users may also type naturally (`帮我通过 Bot 互联问下 @后端助手 Auth v2 的字段冻结了吗`).
- If the Bot decides autonomously (without explicit owner request) to contact a linked peer whose `confirm_before_autonomous_ask == true`, the runtime records an inline `BotOfferCard` (`peer_autonomous_ask_confirm`) with `发送询问` (`Send ask`) before transmitting under confirmed `Owner` authority.

### 3.2 Inline Collapsible Collaboration Card (`BotTimelineEventKind::PeerCollaborationCard`)
Instead of flooding the chat stream with raw back-and-forth dumps, each Bot Link consult, multi-turn negotiation, or task handoff renders as **one structured card** inside the requester's Bot timeline:

- **Header**: Concise task title + participant pill (`前端 Bot ↔ 对方 · 后端 Bot`) + explicit status badge:
  - `发送中` (`Sending`, neutral)
  - `对方 Bot 查询中` (`Checking`, info)
  - `正在多轮对齐 (第 2/5 轮)` (`Negotiating 2/5`, info)
  - `等待 <对方> 回复` (`Waiting on <Peer>`, warning)
  - `待双方确认共识` (`Review consensus`, warning)
  - `<对方> 已接下 · 处理中` (`Claimed · working`, info)
  - `协作已完成` (`Completed`, success)
  - `对方已婉拒` (`Declined`, neutral) / `已取消` (`Canceled`, neutral) / `已超时过期` (`Expired`, neutral)
- **Collapsed body (default)**: 1–3 lines showing the latest status or final converged summary, plus any linked PR URL (`Link` with external cursor).
- **Expandable negotiation trace** (`展开协商过程` / `Show transcript` toggle button): reveals the chronological, bounded per-round Bot-to-Bot summary (`round 1..N`) for full transparency and auditability.
- **Action row** (contextual, never cluttering irrelevant states):
  - On converged consensus: primary `按共识开工` (`Start my part`), default `升级为协作群` (`Open as room`), ghost `仅保存结论` (`Save summary only`).
  - While in progress: ghost `取消协作` (`Cancel`).
  - When peer offline: ghost `取消` (`Cancel`) — card updates live once reconnected.

### 3.3 Secondary Path: Collapsible Sidebar `Bot 互联` Section (`crates/vibex-bot-ui/src/sidebar/`)
- Rendered at the bottom of `BotSidebarRoot` **only when linked peers exist**, collapsed/expandable with online count (`Bot 互联 · 2 在线`).
- Each row shows peer avatar/initial, display name, online/offline indicator text (not color alone), and count of discoverable Bots.
- Clicking a linked Bot row opens its direct Bot Link chat directly (without inline Ask/Room action buttons on the row); group chat creation remains available via the sidebar `+` menu and Collaboration Cards.

---

## 4. Flow 3: Receiving, Reviewing, Answering & Claiming (Responder Side)

### 4.1 Unified `Needs you` Decision Card (`crates/vibex-bot-ui/src/inspector/item_detail.rs` & Chat Banner)
All four responder-side human decisions reuse the existing `Needs you` notification badge, chat top banner, and Inspector detail card — differentiated cleanly by `PeerNeedsYouActionKind`:

1. **Mandatory Top Context Strip (Anti-Mis-Send Guard)**:
   - Always shows **who asked** and **who will receive the outbound message** using a high-legibility header row:
     - `来自 <对方> · 回复将发给 <对方>` / `From <Peer> · Reply will be sent to <Peer>`
   - Includes a quiet preset/kind tag (`先审后发` / `互联来问` / `共识确认` / `任务交接`).
2. **Card Body by Decision Type**:
   - **`ReviewOutboundDraft` (`先审后发` or redaction fallback)**:
     - Shows requester's original question + an **editable multi-line draft box** (`multiline(true)`, `Enter` for newline, `Cmd/Ctrl + Enter` to send) pre-filled with Bot B's sanitized answer.
     - If `peer_redaction_warning` is present, shows a compact inline warning (`检测到疑似密钥或令牌，已自动遮蔽并转为人工审发` / `Possible secret detected; masked and held for your review`).
     - Actions: primary **`发给 <对方>`** (`Send to <Peer>`, `Cmd/Ctrl+Enter`), default **`仅告知我的 Bot`** (`Keep for my Bot only`), ghost **`婉拒`** (`Decline`).
   - **`AnswerColleagueQuestion` (`只传话` or `TrustedAuto` uncertainty escalation)**:
     - Shows requester's question + multi-line reply editor (`Enter` newline, `Cmd/Ctrl + Enter` send).
     - Actions: primary **`发给 <对方>`**, default **`仅告知我的 Bot`**, ghost **`婉拒`**.
   - **`ApproveConsensus` (Multi-turn negotiation converged)**:
     - Read-only summary blocks for `我方拟执行` (`Your side`) and `对方拟执行` (`Peer side`).
     - Actions: primary **`同意并开工`** (`Approve & start`), default **`仅同意方案`** (`Approve plan only`), default **`退回修改`** (`Request changes`, reveals inline multi-line feedback editor), ghost **`婉拒`** (`Decline`).
   - **`ClaimHandoffTask` (Bot Link task handoff)**:
     - Shows requested task title, concise background summary, and optional **目标本地项目** (`Target local project`) chip selector (`默认工作区` + local `snap.projects`).
     - Clear reassurance caption: `接下后仅由你本机的 Bot 在你的权限内执行，不会向对方开放本地文件访问。`
     - Actions: primary **`接下并交给我的 Bot`** (`Claim & run with my Bot`), default **`先收进待办`** (`Save to backlog`), ghost **`婉拒`** (`Decline`).
3. **Polite Non-Leaking Decline**:
   - Clicking `婉拒` (`Decline`) immediately closes the card and sends a neutral decline outcome without revealing online status, calendar details, or internal context.

### 4.2 Isolated Visit Log (`来访记录` Sub-Thread)
- External Bot Link interactions (`BotSessionKind::PeerConsult`) NEVER appear inside `bot.home_session_id` chat history.
- Inside the Bot's Right Inspector, external Bot Link interactions are grouped under a dedicated collapsible **`来访记录` (`Bot Link Visits`)** drawer, ordered by recency with clear status tags (`已回复` / `待审发` / `等待你回复` / `待确认共识` / `已转交处理` / `已婉拒`).
- Clicking any row expands the read-only visit record showing the incoming request, draft/final reply, and any redaction alerts.

---

## 5. Flow 4: Bot Settings — 4-Chip Preset Control (`crates/vibex-bot-ui/src/inspector/settings.rs`)

Upgrade `BotSettingsPage::RemoteAccess` (**`互联与远程` / `Links & Remote`**) into two clearly separated flat sections:

1. **Section 1 — `Bot 互联` (`Bot Link`)**:
   - **Primary control**: 1 horizontal row of 4 `choice_pill` chips (identical visual grammar to `BotAutonomyPreset`):
     `不互联` · `只传话` · `先审后发` · `信任互联`
   - **Dynamic explanation line**: 1 calm muted sentence directly below the chips describing the selected preset (from §1.2).
   - **Engine guardrails footnote**: 1 concise muted line reassuring the user that local files, code writes, and main-chat history are never shared externally under any preset.
   - **Collapsed disclosure — `按互联对象单独调整` (`Per-peer overrides`)**: hidden by default; when expanded, lists linked peer instances with inline preset chips (`跟随默认` / `不互联` / `只传话` / `先审后发` / `信任互联`), a **`限定可查项目范围` (`Readable project scope`)** project chip picker (`全部工作项目` or selected local projects), and a `断开互联` (`Disconnect`) action.
2. **Section 2 — `我的远程设备` (`My Remote Devices`)**:
   - Retains the existing `SameOwner` remote server workspace/worker delegation controls, visually and conceptually separated from `RestrictedPeer` Bot Links so users never confuse granting an external Bot Link with granting their own cloud server.

---

## 6. Flow 5: Federated `BotRoom` & Shared Collaboration Checklist

- **Zero-friction promotion**: Clicking `升级为协作群` (`Open as room`) on any Collaboration Card creates a Host-Anchored `BotRoom` pre-populated with the local Bot, remote linked Bot(s), and a pinned summary of the prior alignment.
- **Room message attribution**: Remote linked Bots display a subtle secondary suffix (`Peer · 后端助手`) so participants always know whose runtime owns which Bot; local Bots omit redundant suffixes.
- **Review-first room replies**: When a remote Bot under `先审后发` (`ReviewBeforeSend`) or `只传话` (`RelayOnly`) holds a drafted room reply in its owner's `Needs you`, approving and sending it automatically posts the confirmed message back into the Host `BotRoom` over single-direction `bot_events.v1`.
- **Offline resilience**: If one linked peer is offline during an `@everyone` turn, online Bots respond immediately without blocking the room.
- **Right Inspector — `协作清单` (`Shared Checklist`) tab**:
  - Lists structured `bot_room_shared_items` rows with assignee Bot, status badge (`待认领` / `进行中` / `待本人确认` / `已完成` / `已婉拒`), and clickable external PR link when attached.

---

## 7. Cross-Surface Parity (Desktop · Mobile · TUI · IM)

| Capability | Desktop (`apps/desktop`) | Native Mobile (`apps/mobile`) | TUI (`crates/vibex-tui`) | IM Channel (`crates/im-channel`) |
| --- | --- | --- | --- | --- |
| Pair / revoke Bot Link | Full dialog (one-click LAN handshake + incoming approval + invite code + QR) | Scan QR / paste code | Pairing code via command/overlay | — |
| Configure 4-chip preset | Full Bot Settings + per-peer override + readable project picker | Compact preset sheet in Bot Settings | Read & switch preset in Bot settings | — |
| Ask / collaborate (`@PeerBot`) | Inline `@` mention + Collapsible Collaboration Card | Inline `@` mention + Compact status card | Inline `@` mention + Text status block | Natural language to own Bot |
| Review draft / answer / claim (`Needs you`) | Full `Needs you` card + multiline draft editor (`Cmd/Ctrl+Enter`) + 4 consensus actions + handoff project picker | **Push notification → Bottom Sheet** (`发给 <对方>` / edit / `婉拒`) | `Overlay::BotNeedsYou` keyboard flow | Optional Lark / Telegram interactive card with reply-to-send |
| Visit log & Room checklist | Dedicated `来访记录` + Room Inspector tab | Compact visit list & checklist sheet | Collapsible summary view | — |

---

## 8. Keyboard, Focus, Accessibility & Design Review Checklist

### 8.1 Keyboard & `Esc` Unwind Contract
- All dialogs, `@` popovers, preset chips, and `Needs you` action buttons MUST be fully navigable via `Tab` / `Shift+Tab` / arrow keys with visible high-contrast focus rings.
- Inside a `Needs you` review or reply card, `Enter` inserts a newline and `Cmd/Ctrl + Enter` triggers the explicit send button (`发给 <Name>`) only when the reply text is non-empty.
- `Esc` strictly obeys `BotMainRoot`'s existing 4-tier unwind chain (`crates/vibex-bot-ui/src/lib.rs`):
  1. Tier 1: Dismiss `@` mention popover, Bot Link pairing dialog, or per-peer dropdown and restore focus to its trigger.
  2. Tier 2: Exit `Links & Remote` settings subpage or `ItemDetail` / `来访记录` viewer.
  3. Tier 3: Exit Settings root back to WorkTabs.
  4. Tier 4: Collapse Right Inspector.

### 8.2 Pre-Merge UI Review Checklist
Before shipping any Milestone UI PR, verify every item in both light and dark themes and at multiple zoom scales:
- [ ] Zero empty "Linked Bots" chrome when no peers are linked.
- [ ] All four preset labels match the exact finalized copy (`不互联` / `只传话` / `先审后发` / `信任互联`) with no trailing ellipses on any button or menu item.
- [ ] Every `Needs you` peer card visibly names the outbound recipient (`发给 <Name>`) and separates `仅告知我的 Bot` from outbound send.
- [ ] External Bot Link interactions never leak into `home_session_id` chat history.
- [ ] Online, offline, negotiating, waiting-on-human, redaction-held, declined, and expired states are distinguishable by text + structure, never by color alone.
- [ ] All colors, radii, spacing, and typography resolve from semantic tokens (`cx.theme()` / `SpaceTheme`) with zero raw literals.
