# Vibex Cloud Assistants Product & Surface Specification

- **Status**: Proposal / Engineering Contract (3-Phase Roadmap)
- **Product Naming**:
  - Feature: **Cloud Assistants** (`云端助手` / `雲端助手`)
  - Bot Space three-archetype mental model: **Local Bots** (`本地 Bot`) · **Linked Bots** (`互联 Bot`) · **Cloud Assistants** (`云端助手`)
- **Primary Surface**: Desktop (`apps/desktop`, `crates/vibex-bot-ui`), with compact parity on Native Mobile (`apps/mobile`, `crates/vibex-mobile-ui`) and Terminal (`apps/tui`, `crates/vibex-tui`), plus notification and approval bridging via IM channels (`crates/im-channel`).
- **Related specs**:
  - [Vibex Cloud Assistants Runtime & Engineering Specification](../runtime/bot-cloud-assistants.md)
  - [Vibex Bot Peer Link & Collaboration Surface Specification](bot-peer-collaboration.md)
  - [Plugin System, Marketplace & Theme Surface](plugins.md)
  - [Architecture Baseline](../../architecture/baseline.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)
  - [Desktop Components](desktop-components.md)
  - [Desktop Composer & Sidebar](desktop-composer-sidebar.md)
  - [Desktop Styling & Themes](desktop-styling-themes.md)
  - [Mobile Native](mobile-native.md)
  - [TUI Session State](tui-session-state.md)

---

## 1. Mental Model, Design Thesis & Copy Rules

Cloud Assistants fit naturally into the existing 3-pane Bot Space (`BotSidebarRoot` · `BotMainRoot` · `BotInspector` + `Needs you`) without introducing a new top-level navigation tab, a separate inbox, or coding-workspace clutter.

### 1.1 Four User-Facing Concepts

Never expose internal runtime terminology (`CloudAssistantSyncEngine`, `BotBackingKind`, `PendingEcho`, `CloudMirror`, `InfoOnly`, `PluginCloudAssistantBridge`) in user-facing copy. Expose only four human concepts:

1. **Cloud Assistant (`云端助手`)**: A personal assistant account you already use on a hosted cloud service, connected into Bot Space as a Bot you can message, approve, and delegate non-coding work to.
2. **Cloud Handoff Card (`云端委派卡片`)**: An inline collapsible card inside a local Bot's chat showing what non-coding task was handed off to a Cloud Assistant, its live status, and the returned summary.
3. **Needs You Decisions (`需要你`)**: The single unified decision surface where you confirm outbound handoffs, approve remote cloud actions, or jump to the service's own app when complex input is required.
4. **Assistant Connectors (`助手连接器`, Phase 2+)**: Built-in or Marketplace plugins that teach Vibex how to connect to additional cloud services safely.

### 1.2 Mandatory GPUI Kit & Vibex Surface Invariants

1. **Zero clutter before opt-in**:
   - When a user has connected zero Cloud Assistants, `BotSidebarRoot` MUST NOT render an empty "Cloud Assistants" section.
   - Entry stays quietly inside the sidebar `+` menu (`接入云端助手` / `Connect Cloud Assistant`) alongside `新建 Bot`, `新建群聊`, and `Bot 互联`.
   - Cloud Assistants NEVER appear in Config Center → Agents or in Project new-session Agent pickers.
2. **Tokens before literals**:
   - Resolve all fills, borders, radii, spacing, and semantic status tints strictly from `cx.theme()` / `SpaceTheme` (`crates/vibex-ui/theme/tokens.json`). Never embed raw hex/RGB literals in UI components.
3. **State must never rely on color alone**:
   - Every connection state and handoff phase pairs a subtle indicator dot with explicit localized text (`已连接` / `Connected`, `需重新登录` / `Sign in again`, `暂时无法连接` / `Unavailable`, `已暂停同步` / `Paused`, `已停用` / `Disabled`).
4. **Desktop-first control discipline**:
   - Use `Button` (`primary` for the single default commit, `outline`/`default` for ordinary actions, `ghost` for quiet chrome, `danger` only for destructive disconnect/remove). Reserve underlined link styling and pointing-hand cursor strictly for external `https://` URLs (such as `去 Manus 处理`).
   - Never hide primary actions (reconnect, retry, open remote conversations, disconnect) behind hover-only controls; place secondary actions in `ContextMenu` / `DropdownMenu` with full keyboard access.
5. **Vibex copy rules**:
   - Use concrete verb + target object (`连接 Manus` / `Connect Manus`, `发给 Manus` / `Send to Manus`, `允许本次` / `Allow once`, `去 Manus 处理` / `Open in Manus`, `断开账号` / `Disconnect`). Never use vague `确认` / `OK` / `Yes`.
   - **No trailing ellipses (`…` / `...`)** on buttons, menus, or triggers.
   - Omit terminal periods on headings, badges, tabs, buttons, and short status phrases; keep full punctuation in explanatory descriptions and recovery banners.

---

## 2. Phase 1 Flows: Connect, Direct Mirror Chat, Handoff & `Needs you`

### 2.1 Flow 1 — Connecting a Cloud Assistant (`接入云端助手` 1-Step Dialog)

#### Entry Points
- **Bot Sidebar `+` Menu** (`crates/vibex-bot-ui/src/sidebar/menus.rs`): `接入云端助手` (`Connect Cloud Assistant`) listed directly beneath `Bot 互联`.
- **Bot Settings / Config Center → Plugins (Phase 2+)**: Clicking `连接账号` (`Connect account`) on an installed Cloud Assistant connector plugin opens this same dialog pre-selected to that connector.

#### Dialog Layout (Compact Single Dialog, Not a Multi-Page Wizard)

1. **Connector Picker Strip**:
   - Shows available built-in connectors (Phase 1: **Manus**) and installed plugin connectors (Phase 2+), plus a quiet trailing button `在插件市场发现更多` (`Browse connectors`) in Phase 2+.
   - Selecting a connector updates the compact form body immediately in place.
2. **Auth Form Body (Driven by `CloudAssistantAuthKind`)**:
   - **`ApiKey`** (Phase 1 Manus):
     - Password-masked input (`粘贴 API Key` / `Paste API key`) + external link `前往获取 API Key` (`Get API key`, pointing-hand cursor).
     - Optional custom display name & accent color swatch (defaults to vendor name, numbered automatically for multi-account such as `Manus 2`).
   - **`OAuthPkce` / `OAuthDevice` / `PluginGuided`** (Phase 2+):
     - Single primary button `在浏览器中登录` (`Sign in in browser`) showing live progress (`准备中` -> `等待登录` -> `验证账号中`) and a `取消` (`Cancel`) button.
3. **Calm Scope Reassurance Line (Fixed Footer Above Action Row)**:
   - `仅同步对话与审批，绝不会向该云端服务开放你的本地文件、代码或终端权限。`
   - (`Syncs conversations and approvals only. Never shares your local files, code, or terminal with this cloud service.`)
4. **Action Row**: `取消` (`Cancel`, ghost) + primary `连接 <服务名>` (`Connect <Service>`).
5. **Duplicate & Reconnect Handling**:
   - If the verified `remote_account_id` already exists in Vibex, do not create a duplicate Bot; display a concise notice (`该账号已连接，已刷新登录状态`) and jump directly to that existing Bot.

---

### 2.2 Flow 2 — Sidebar Presence & Direct Mirror Chat (`crates/vibex-bot-ui`)

#### Sidebar Placement (`BotSidebarRoot`)
- Rendered in a collapsible **`云端助手` (`Cloud Assistants`)** group directly below local Bots (and above or beside `Bot 互联` when peers exist) **only when at least one Cloud Assistant is connected**.
- Each row shows:
  - Vendor/connector mark (tinted with accent color when multiple accounts of the same service exist)
  - Bot display name + concise status subtitle only when non-ready (`需重新登录`, `暂时无法连接`, `已暂停同步`)
  - Standard unread dot & `Needs you` count pill matching local Bots
- Row `ContextMenu`: `切换云端会话` (when `capabilities.list_conversations == true`), `立即同步`, `暂停接收主动消息` / `恢复接收主动消息`, `重新登录` (when `SignedOut`), `断开账号` (`danger`).

#### Direct Chat Surface (`BotMainRoot`)
- **Capability-Driven Clean Chrome (Strict Subtraction)**:
  - **Omit**: Workspace/Project selector, ACP Agent/Model/Reasoning picker, MCP/Skills bar, Autonomy/Permission mode selector, Worktree bar, and Coding Live Stage controls.
  - **Include**:
    - Header bar showing Cloud Assistant name, connection badge (`已连接` / `暂时无法连接` / `需重新登录`), optional **Conversation Switcher** dropdown (only when `list_conversations == true`, plus `新建云端对话` only when `create_conversation == true`), and a quiet `在原应用打开` (`Open in <Service>`) external link.
    - Non-ready state banner directly below header when `SignedOut` (`重新登录`), `Unreachable` (`重试连接`), or `DisabledByAdvisory` (`查看插件安全提示`).
- **Message Presentation & Provenance**:
  - **User messages sent from the vendor's own web/mobile app** (`CloudAssistantMessageOrigin::ExternalApp`): rendered as user bubbles with a restrained muted badge `来自 <服务名>` (`Via <Service>`).
  - **Unsolicited proactive messages** (`CloudProactive`): rendered with a subtle top label `主动消息` (`Proactive update`) and trigger unread/notification rules unless `receive_proactive` is off.
  - **Subtasks** (`capabilities.subtasks == true`, e.g., Manus subtasks): rendered as clean collapsible activity cards showing subtask title, live status badge (`进行中` / `已完成` / `失败`), and expandable step timeline.
  - **Ambiguous Send Notice (`cloud_assistant_unknown_outcome`)**: displays an inline warning banner above the composer (`消息发送结果未确认，正在从云端同步核对；确认未送达前请勿重复发送`) with `立即刷新` (`Refresh now`).
  - **Composer**:
    - Shows image attachment button **only** when `capabilities.image_input == true`; hides file/code-ref `@file` and `$skill` pickers.
    - Shows `停止` (`Stop`) button during active turns **only** when `capabilities.cancel_turn == true`.
- **Local-Only Clear / Disconnect Confirmation**:
  - Deleting a mirrored conversation states explicitly: `仅清除 Vibex 本地记录，不会删除你在 <服务名> 中的原对话。`
  - Disconnecting an account states: `将移除本地凭据并停止同步；你在 <服务名> 账号中的所有历史记录不受影响。`

---

### 2.3 Flow 3 — Local Bot `@CloudAssistant` Handoff

#### Initiation (Inside Any Local Bot Chat)
- Extend the Bot composer `@` mention popover with a quiet group **`云端助手` (`Cloud Assistants`)** below Local Bots and Linked Bots (rendered only when connected Cloud Assistants exist), displaying each assistant's name, connector label, and availability text (`可用` / `需重新登录`).
- Users can either mention `@Manus` explicitly or write naturally so the local Bot proposes a handoff via `vibex_bot_handoff_cloud_assistant`.

#### Outbound Consent & Redaction Review Card (`ApproveHandoffSend`)
- Triggered whenever a local Bot initiates an autonomous handoff without a grant, OR whenever `redaction.rs` detects a potential secret (even with an existing grant):
  - **Anti-Mis-Send Header**: `将发给 <云端助手名>（外部云端服务）` / `Will send to <Cloud Assistant> (external cloud service)`
  - **Redaction Warning Banner** (when `redaction_warning == true`): `检测到疑似密钥或令牌，已自动遮蔽，请检查后再决定是否发送。`
  - **Editable Multi-Line Preview**: shows the exact plain text (and thumbnail list of any attached images) that will leave the machine (`Enter` newline, `Cmd/Ctrl + Enter` sends). Explicitly reassures: `不包含本地代码文件或项目目录。`
  - **Actions**:
    - Primary: **`发给 <云端助手名>`** (`Send to <Cloud Assistant>`)
    - Default (omitted when `redaction_warning == true`): **`发送并记住此授权`** (`Send & always allow for this Bot`)
    - Ghost: **`取消委派`** (`Decline`)

#### Inline Collapsible Handoff Card (`BotTimelineEventKind::CloudAssistantHandoffCard`)
Matches the visual grammar of `PeerCollaborationCard` inside the local Bot's timeline:
- **Header**: Concise task title + participant pill (`<本地 Bot> → <云端助手>`) + explicit status badge:
  - `等待确认发送` (`Review before sending`, warning)
  - `发送中` (`Sending`, neutral)
  - `<云端助手> 处理中` (`Working in cloud`, info)
  - `等待你在云端审批` (`Approval needed`, warning)
  - `已完成` (`Completed`, success)
  - `已取消` / `已婉拒` / `已超时` / `失败` (neutral / danger)
- **Collapsed Body (default)**: 1–3 lines showing current phase or final returned summary.
- **Expanded Detail (`展开委派详情` / `Show details`)**: Shows the exact sent prompt, returned summary, and a `查看原对话` (`Open cloud chat`) button jumping straight to the Cloud Assistant's mirrored thread.
- **Contextual Actions**:
  - While `Running` / `AwaitingApproval`: `查看原对话`, and `取消委派` (when `cancel_turn == true` or local cancel).
  - While `AwaitingApproval`: primary shortcut `处理审批` (`Review approval`) focusing the linked `Needs you` card.

---

### 2.4 Flow 4 — Unified `Needs you` Cloud Approval Cards

All remote cloud approvals surface inside Vibex's existing `Needs you` top banner, notification badge, and Inspector detail card:

1. **Mandatory Top Context Strip**:
   - `来自 <云端助手名> · 将在你的外部账号中执行` / `From <Cloud Assistant> · Acts on your external account`
   - When triggered during a local Bot handoff, appends a quiet provenance pill: `由 <本地 Bot> 委派触发 · 仅限本次生效` (`Delegated by <Local Bot> · Single-use only`).
2. **Actionable Cloud Approval (`ApproveCloudAction`)**:
   - Displays remote action title and Markdown detail (e.g., email target, calendar update, domain egress request).
   - Actions map strictly to the narrowed options: primary **`允许本次`** (`Allow once`), optional default **`始终允许`** (`Always allow`, stripped whenever `once_only == true`), ghost **`拒绝`** (`Deny`).
   - Clicking an option disables buttons immediately (backed by atomic runtime claim), sends `resolve_approval`, and settles the card. If the user already answered the prompt in the vendor's native app, the next sync transitions the card calmly to `已在原应用处理` (`Handled in external app`).
3. **External-App-Only Confirmation (`ExternalAppRequired`)**:
   - Displays why the vendor requires native UI (e.g., connecting a browser or entering external credentials).
   - Actions: external link button **`去 <服务名> 处理`** (`Open in <Service>`, pointing-hand cursor) + ghost **`知道了`** (`Dismiss`).

---

### 2.5 Flow 5 — Cloud Assistant Inspector & Settings (`crates/vibex-bot-ui/src/inspector/`)

Opening the right Inspector on a Cloud Assistant Bot shows three focused sections (omitting `SOUL.md`, local `MEMORY.md`, Workspace bindings, and `Bot 互联` presets):

1. **Account & Sync (`账号与同步`)**:
   - Connected service name, account identity (`display_name` / `email`), live connection state + last synced timestamp (`最后同步：2 分钟前`), `立即同步` (`Sync now`), and `重新登录` (`Reconnect`).
   - Toggle: **`接收主动消息与后台提醒`** (`Receive proactive messages`, default ON) with 1-line explanation (`开启后，云端任务完成或主动汇报时将通知你；关闭后仅在打开对话时同步。`).
2. **Local Bot Delegation Grants (`本地 Bot 委派授权`)**:
   - Lists local Bots authorized to hand off to this Cloud Assistant, with per-Bot toggles:
     - `免确认发送委派` (`Skip handoff confirmation` — never bypasses secret redaction)
     - *(Phase 3)* `允许定时任务委派` (`Allow in scheduled routines`) + daily cap (`每日上限：5 次`)
   - Action: `撤销授权` (`Revoke`).
3. **Danger Zone**:
   - `断开账号` (`Disconnect`, `danger`) with explicit local-only preservation copy.

---

## 3. Phase 2 Surface: Plugin Connector Discovery & Advisory Recovery

1. **Config Center → `Plugins` (`crates/vibex-management-ui`)**:
   - Filterable tag/badge `云端助手连接器` (`Cloud Assistant Connector`) on plugins declaring `contributes.cloudAssistants`.
   - Permission summary explicitly highlights allowed outbound hosts (`允许访问的域名`) and confirms `无本地工作区访问权限` (`No local workspace access`).
   - Installed connector detail view provides a direct `连接账号` (`Connect account`) CTA and lists how many Cloud Assistant Bots currently use that connector.
2. **Advisory Kill-Switch Banner**:
   - When a connector plugin enters `DisabledByAdvisory`, every Cloud Assistant Bot backed by it shows a calm warning banner:
     - `该连接器因安全或协议变更已临时停用，同步已自动暂停；你的云端数据不受影响。`
     - Actions: primary `检查插件更新` (`Check plugin update`) + ghost `断开账号` (`Disconnect`).

---

## 4. Phase 3 Surface: `BotRoom` Membership & Routine Delegation

1. **Adding a Cloud Assistant to a `BotRoom`**:
   - In the `新建群聊` / `群成员管理` member picker, Cloud Assistants appear in their own labeled group (`云端助手 · 仅 @ 提及时响应`).
   - Selecting a Cloud Assistant displays a 1-line boundary reminder: `仅在你明确 @ 提及它时才会发送该条消息，不会把群里其他聊天同步给云端。`
   - Cloud Assistants are never selectable as `群主 Bot` (`Lead Bot`).
2. **Room Timeline Behavior**:
   - Addressing `@Manus` inside a room renders the same compact collapsible status pill (`Manus 正在处理`), streams/posts the reply attributed to that Cloud Assistant, and routes any cloud approval to the owner's `Needs you` tray.
3. **Scheduled Routine Delegation Visibility**:
   - Inside a Local Bot's Routine run history, delegated cloud steps render as nested read-only `CloudAssistantHandoffCard` summaries showing daily quota consumption (`今日云端委派：2 / 5`) and any redaction-block diagnostics.

---

## 5. Cross-Surface Parity Matrix (Desktop · Mobile · TUI · IM)

| Capability | Desktop (`vibex-bot-ui`) | Mobile (`vibex-mobile-ui`, `nsh`) | TUI (`vibex-tui`) | IM Channels (`im-channel`: Lark / Telegram) |
| --- | --- | --- | --- | --- |
| Connect / Disconnect Cloud Account | Full 1-step dialog (API key + OAuth) | API key connect & disconnect; OAuth opens system browser | Disconnect / retry / toggle sync (initial OAuth recommended on Desktop/Mobile) | N/A |
| Direct Mirror Chat & Proactive Unread | Full timeline, conversation switcher, subtasks | Compact native chat, conversation sheet, push/unread badge | Full character-grid thread, unread marker | Outbound proactive delivery & direct reply when Bot bound to channel |
| Local Bot `@CloudAssistant` Handoff Card | Inline collapsible card + editable consent card | Compact collapsible card + bottom-sheet consent card | Compact inline status block + modal consent prompt | Status summary + interactive consent card |
| `Needs you` Cloud Approvals (`must_ask`) | Top banner + Inspector card (`Allow once` / `Deny` / `Open in <Service>`) | Prominent decision sheet with tap targets (no hover) | Keyboard shortcut approve/deny modal (`a` / `d`) | Interactive approval card with `Allow once` / `Deny` callbacks |
| `BotRoom` `@CloudAssistant` (Phase 3) | Full room mention & member picker | Full room mention & reply view | Full room mention & reply view | Supported for rooms bridged to IM |

---

## 6. Canonical Localization Copy Table

| Key / Concept | Simplified Chinese (`zh-CN`) | Traditional Chinese (`zh-TW`) | English (`en`) |
| --- | --- | --- | --- |
| Feature & Sidebar Group | `云端助手` | `雲端助手` | `Cloud Assistants` |
| Add Menu Action | `接入云端助手` | `接入雲端助手` | `Connect Cloud Assistant` |
| State · Ready | `已连接` | `已連線` | `Connected` |
| State · SignedOut | `需重新登录` | `需重新登入` | `Sign in again` |
| State · Unreachable | `暂时无法连接` | `暫時無法連線` | `Unavailable` |
| State · Paused | `已暂停同步` | `已暫停同步` | `Sync paused` |
| State · DisabledByAdvisory | `连接器已停用` | `連接器已停用` | `Connector disabled` |
| Origin Badge · External App | `来自 <服务名>` | `來自 <服務名>` | `Via <Service>` |
| Origin Badge · Proactive | `主动消息` | `主動訊息` | `Proactive update` |
| Handoff Header | `将发给 <云端助手>` | `將傳送給 <雲端助手>` | `Will send to <Cloud Assistant>` |
| Handoff Primary CTA | `发给 <云端助手>` | `傳送給 <雲端助手>` | `Send to <Cloud Assistant>` |
| Approval Primary CTA | `允许本次` | `允許本次` | `Allow once` |
| Approval External CTA | `去 <服务名> 处理` | `前往 <服務名> 處理` | `Open in <Service>` |
| Disconnect CTA | `断开账号` | `斷開帳號` | `Disconnect` |
