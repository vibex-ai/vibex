# Vibex v0.2.2 Release Notes

## English

### 📌 Highlights

- **Customizable Workspace Layouts & Floating Sheets**: Choose between the new **Floating Sheets** visual style (default, with a continuous frosted glass backdrop) and classic **Tiled** framing, switch left navigation between **Classic**, **Activity Rail**, and **Compact Dock**, use the rail-less **Unified Panel** right workbench, and tune everything in the new **Settings → Layout**.
- **Cloud Assistants in Bot Space**: Connect personal cloud assistants (such as **Muse**, **Manus**, and **Dots** via the `Bot Extensions` marketplace or custom plugin connectors) with custom 3D avatars and themed logos alongside Local Bots and Linked Bots for mirror chat, inline image attachments, **Cloud Handoff Cards**, and **Needs you** approvals across Desktop, Mobile, TUI, and IM channels — without ever sharing local files, code, or terminal access.
- **Multi-Agent Workflows (Beta) Across Desktop, Mobile & TUI**: Opt in under **Settings → Developer → Experimental features** to build and run parallel DAG multi-agent workflows with per-step Agent/Provider/Model/Permission selection, loopback retries, terminal/git/file verification nodes, scheduled triggers, inline approvals, and checkpoint retry — mirrored across Desktop (NSH flowchart canvas), Mobile (**Workflows** screen), and TUI (`Alt+W`).
- **Inline UI Reply Cards & Agent Canvas Studio**: Agents can now embed 16 native structured `vibex-card` blocks (comparison matrices, KPIs, charts, status checks, changesets, milestones, forms, and more) directly in Markdown replies across **Desktop**, **Mobile**, and **TUI**, paired with full **Agent Canvas** studio controls (`Preview` / `Comment` / `Edit`, spatial comment pins, version history, viewport presets, export, and quoting).
- **Android Live Updates, Fluid Cloud & Desktop Productivity**: Native **Android 16+ Live Updates** and **ColorOS 16 Fluid Cloud** capsules with volumetric **3D Bot avatars** and guided permission onboarding; **Composer Drafts** (`⇧⌘S` / `Shift+Super+S`), **live & per-turn token usage**, **inline-editable collapsed pastes**, a customizable **Bento system tray panel**, **post-update What's New**, a **5-step NSH onboarding flow**, `mimalloc` memory optimization, and multicall Linux/macOS binaries.

---

### 🚀 What's New & Fixed

- **Workspace Layouts & Desktop Workbench:**
  - **Floating Sheets & Unified Panel:** main conversations, splits, docked right panels, bottom terminal panels, and the right activity bar now render as height-aligned rounded floating sheets over a continuous frosted backdrop (or switch back to **Tiled** anytime). Enable **Unified Panel** for a rail-less right workbench with on-demand tabs, a vertical tool launcher aligned to your `Layout` order, and an optional pinned file-tree split.
  - **Navigation & Layout Settings:** choose **Classic**, **Activity Rail**, or **Compact Dock** on the left, switch multi-instance views between horizontal **Tabs** (default) and grouped trees, and configure sidebar hierarchy, mode order, global navigation order, right workbench controls, and reading width in **Settings → Layout**. Streamlined editor tab strip actions and refreshed Config Center and Usage Statistics icons across desktop and mobile.
  - **Composer Drafts:** park unfinished prompts locally via `⇧⌘S` (`Shift+Super+S`) or the Drafts trigger in both the New Session and active session composers, browse `Current` and `All` scopes with hover preview, and restore via atomic swap without losing inline tokens, attachments, or slash commands.
  - **Live & Per-Turn Token Usage:** watch live turn token counters update continuously above the composer while an Agent is running, and inspect per-turn token breakdowns from the completed turn metadata footer across local and remote backends.
  - **Collapsed Long Pasted Text:** long pastes collapse into compact placeholder blocks with hover previews and a virtualized inline-editable modal (`Cmd/Ctrl+S`, live line/character/byte stats, and read-only selection/copy for sent messages).
  - **Bento System Tray Control Panel:** replace the static tray menu with a customizable 4-column **Bento Tray Panel** featuring active sessions (with Agent logos and live 3D Bot avatars), pending approvals, independent local-midnight Today Usage charts, subscription quotas, **Bots Overview**, **Runtime Health**, **Repo & CI** monitor widgets, workflow status, and Repo Hub quick actions — with edit mode, `2x1`/`4x1`/`2x2`/`4x2` resizing, presets, and Linux pinning.
  - **Post-Update What's New & NSH Onboarding:** bundled offline **What's New** highlights launch cleanly after upgrades on Desktop (NSH modal with expandable rich media/lightbox and subtle sidebar card) and Mobile (native sheet and banner with host version hints), plus a new 5-step NSH desktop onboarding flow with theme-primary styling, live 30fps 3D Bot showcase, Step 2 live Workspace Layout morphing, 60+ Agent catalog, managed install progress, and inline Network Proxy setup (re-open anytime under **Settings → General → Setup guide**).
  - **Upgraded GPUI Foundation:** upgraded to `gpui-fast 0.1.25` and `gpui-kit 1.2.0` with editor/diff adaptations, `GlideFill` hover transitions, and flicker-free reactive modals and inputs.
- **Multi-Agent Workflows (Beta — Settings → Developer → Experimental features):**
  - Opt-in **Workflows (Beta)** toggle under **Settings → Developer → Experimental features** (disabled by default, mirrored cleanly across Desktop, Mobile, TUI, and Bento tray).
  - Full asynchronous workflow engine with parallel DAG wave execution, true cancellation, loopback retry edges, terminal/git/file verification nodes, upstream-to-downstream output handoff, partial checkpoint retry from failed steps, automatic resume on approval resolution across local and remote runtimes, and scheduled triggers.
  - Create workflows from blank, templates, or AI briefs; import/export JSON; configure per-step Agent, Provider, Model, Mode, Reasoning, and Permission posture (including user-controlled full-access / auto-approve); edit branching, loopbacks, workspace/worktree, and inline approval notes in the NSH flowchart canvas, with folded workflow session drawers in the desktop sidebar.
  - Native **Workflows** screen on Mobile (drawer entry, attention badge, live run inspection, inline approvals, checkpoint retry) and **Workflows** overlay (`Alt+W`) in TUI.
- **Cloud Assistants & Bot Space:**
  - Connect hosted cloud assistant accounts directly from the Bot sidebar `+` menu (**Connect Cloud Assistant**) or **Config Center → Plugins** (`Bot Extensions`), including **Muse**, **Manus**, and **Dots** marketplace connectors plus third-party plugin Cloud Assistant connectors with themed plugin logos, localized descriptions, and a live 3D Bot avatar picker (presets, custom accent color, and custom silhouette JSON).
  - Chat directly with streaming, materialized cloud image attachments (rendered inline in Markdown), and unified Bot Inspector controls; toggle delegation via themed 3D Bot avatar capsules; delegate non-coding work via collapsible **Cloud Handoff Cards** with BotRoom reply delivery and dedicated remote room conversations; approve actions in **Needs you** with BotRoom guardrails, routine quotas, and cross-surface parity on Mobile, TUI, and IM channels.
  - **Bot Sidebar & Needs You Improvements:** persistent default stable sorting for Bot lists and topics with dedicated **Sort list** / **Sort topics** popovers and drag-and-drop manual reordering across groups (#146); normalized Bot Home session titles across all surfaces; route `NeedsYou` questions back to the asking topic while isolating the work-item tray and skipping archived/deleted sessions (#147); suppress internal bot turns, `[[QUIET]]`, `vibex_bot_noop`, and delegated child workers from Desktop, Mobile, and TUI notifications.
- **Inline UI Reply Cards, Agent Canvas & Reading Experience:**
  - Native rendering for 16 fenced `vibex-card` reply card types (`matrix`, `kpi`, `chart`, `quota`, `status`, `summary`, `refs`, `changeset`, `milestones`, `snippet`, `checklist`, `compose`, `pick`, `survey`, `params`, `widget`, plus `table` fallback) across **Desktop** (Project & Bot sessions), **Mobile**, and **TUI** (with Unicode/ASCII fallback and `NO_COLOR` safety).
  - **Agent Canvas Studio:** switch between `Preview`, `Comment`, and `Edit` modes; drop Figma-style spatial comment pins with clustering, revision history switching, and batch review prompts; test responsive layouts with `Fill`, `Desktop (1280px)`, `Tablet (768px)`, and `Mobile (390px)` viewport presets; export or quote selections directly from redesigned timeline preview cards.
  - **Tinted Inline Code & File Hover Preview:** theme-adaptive tinted inline code pills (with a warm orange tint in Vibex Dark) and clickable workspace file chips (`file:line` and `file://` URIs) with cached, syntax-highlighted hover previews for files, line ranges, folders, and images (configurable in **Settings → Session**).
- **Mobile (iOS & Android):**
  - **Android 16+ Live Updates & ColorOS 16 Fluid Cloud:** real-time status-bar capsules (with guaranteed live chronometer or critical status chip), three-line expanded cards, lock-screen live timers with privacy redaction and adaptive contrast halos, per-session quick approvals and plan/tool summaries, and single-card foreground keepalive.
  - **Multi-Agent Logos & 3D Bot Avatars:** composite logos with ambient glow rings, plus volumetric **3D Bot avatars** rendered with state-driven poses on Live Updates and live 30fps on floating capsules.
  - **Rich Notifications & Permission Onboarding:** dual-priority notifications (`BigTextStyle`, Agent/Bot 3D badges, grouping, and completion deduplication), a post-pairing permission onboarding sheet with auto-updating checklist, contextual session banners, and a 10-second test preview with ROM keepalive tips.
- **Model Gateway, Repo Hub, Performance & Fixes:**
  - **Model Gateway User-Agent Pass-Through:** defaults to forwarding each Agent CLI's native `User-Agent` header upstream, with global configuration in **Settings → General (Network)** and **Config Center → Model Gateway → Settings** plus per-Provider overrides.
  - **Repo Hub & Repo Steward:** persist Repo Hub workspace, tab, filters, and selection state across restarts; deduplicate Repo Hub workspaces by project (#148); detect merged PRs in Repo Steward polling mode (#150); preserve Repo Steward execution identity across refreshes and clean up orphaned bindings.
  - **Lower Memory, Smoother UI & Faster SQLite:** adopted `mimalloc 3.7.3` (with `no_thp` on Linux/Android and bounded glibc arenas) in Desktop and Server; eliminated per-frame `BotSpaceSnapshot` deep clones and duplicate timeline walks; indexed session-tree and timeline-compaction queries with warm read-connection reuse; stored bundled fonts and assets as static slices to avoid rodata duplication.
  - **Smaller Installers:** merged the `vibex` CLI into the multicall `vibex-desktop` binary on Linux and macOS, and tuned the Cargo release profile (`opt-level = "s"` with `opt-level = 3` preserved for hot rendering, text-shaping, terminal, crypto, and SQLite crates).
  - **Plugins & Themes:** progressive live theme authoring in **Create with AI** (updates on every valid save and applies automatically on turn completion); loading states and double-submit guards across marketplace pages; switched marketplace feeds to GitHub Raw with atomic signed feed envelopes; preserved right-rail and status-badge mounts when panels collapse and kept secret/settings inputs stable while typing.
  - **Agents, Remote & Stability Fixes:**
    - Detect Antigravity ACP executor initialization failures and recover automatically with a single rebuild retry (#145), isolate unified Antigravity CLI `--gemini-dir` so Provider API-key launches never overwrite Google OAuth credentials, fix attachment lock re-entrancy on `usage_update`, and skip fallback local ACP standby pre-warming for Cloud Assistants.
    - Route both Relay and remote-client WebSockets through the configured network proxy with immediate backoff wakeup on retry, and speed up remote right-rail Git panel availability by seeding provisional branch/dirty state and streaming per-workspace probes without subprocess stalls.
    - Spawn workflow automation runs and flowchart mutations onto the runtime Tokio handle to prevent foreground-context panics or task cancellation.
    - Support reasoning text selection, Side Chat disclosures, and richer UI spec schemas (#144).
    - Supervise headless server peer links, announce peer display names, prefer direct LAN reciprocal Bot Links, and hide official relay origin URLs from invite dialogs.
    - Fixed eager `bool::then_some` arithmetic/indexing panic hazards (including active-turn context delta underflow after compaction), added unsaved guards and stable focus in MCP & Skills editors, fixed dialog `Enter` handling, resolved open CodeQL alerts, and synced the bundled model catalog (**52 providers, 2,195 models**).

---

### ⬆️ Upgrading

Install **0.2.2** directly over your existing version. Desktop, Android, and iOS upgrade in place and preserve all sessions, workspaces, settings, Bots, and paired hosts.

1. **Upgrade Desktop, Server, and Mobile together** so Cloud Assistants, Multi-Agent Workflows, inline UI reply cards, live/per-turn token usage, and remote proxy routing work end to end (older peers still fall back safely).
2. **Floating Sheets & Layout Settings:** Floating Sheets is enabled by default in 0.2.2; switch back to **Tiled**, pick **Activity Rail** or **Compact Dock**, or toggle **Unified Panel** anytime in **Settings → Layout**.
3. **Android Live Updates & Fluid Cloud:** on Android 16+ / ColorOS 16 devices, follow the guided notification onboarding sheet (or **Settings → Notifications**) to grant notification, Live Updates promotion, and background keepalive permissions.
4. **Model Gateway User-Agent:** 0.2.2 defaults to passing through each Agent CLI's native `User-Agent`; switch back to the Vibex gateway default globally or per Provider in **Settings → General (Network)** or **Config Center → Model Gateway → Settings**.
5. **AUR / Nix users:** update via `vibex-bin` (AUR) or `github:vibex-ai/vibex` (Nix flake) as usual.
6. **macOS first launch (unsigned build):** if macOS blocks the first launch, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once or allow it in **System Settings → Privacy & Security → Open Anyway**.

---

## 中文

### 📌 核心亮点

- **可定制工作区布局与悬浮纸片视图**：默认启用全新的 **悬浮纸片（Floating Sheets）** 视觉风格与连续磨砂背景（可随时切回 **平铺（Tiled）**），左侧导航支持 **经典 / 活动栏 / 紧凑停靠** 三种架构，右侧工作台新增无侧边栏的 **一体化面板（Unified Panel）**，全部统一收口至全新的 **设置 → 布局**。
- **Bot Space 接入云端助手（Cloud Assistants）**：在本地 Bot 与互联 Bot 之外，可直接接入个人云端助手账号（插件市场「Bot 扩展」提供 **Muse、Manus、Dots** 等扩展插件，也支持自定义连接器），支持自定义 3D 形象与插件 Logo、流式对话与图片附件直出、内嵌 **云端委派卡片** 及 `Needs you` 审批，覆盖桌面端、移动端、TUI 与 IM 通道——绝不向云端开放本地文件、代码或终端权限。
- **全端多 Agent 可视化工作流（Beta）**：在 **设置 → 开发者 → 实验性功能** 中按需开启后，可跨桌面端（NSH 流程图画布）、移动端（**工作流** 页面）与 TUI（`Alt+W`）使用并行 DAG 多 Agent 工作流，支持节点级 Agent / 供应商 / 模型 / 权限灵活配置、回环重试、终端/Git/文件校验节点、定时触发、行内审批与断点重试。
- **全端内嵌 UI 回复卡片与 Agent Canvas 工作室**：Agent 现可在 Markdown 回复中直接嵌入 16 类原生 `vibex-card` 结构化卡片（方案对比、指标、图表、状态、变更集、里程碑、表单等），同步覆盖 **桌面端、移动端与 TUI**；桌面端 **Agent Canvas** 新增 `预览 / 批注 / 编辑` 模式、Figma 风格空间批注钉、版本历史切换、多端视口预设、导出与引用。
- **安卓实况通知、流体云胶囊与桌面效率套件**：原生支持 **Android 16+ Live Updates** 与 **ColorOS 16 流体云** 胶囊、立体 **3D Bot 形象** 与首次权限引导；桌面端新增 **输入框草稿**（`⇧⌘S` / `Shift+Super+S`）、**会话实时与单轮 Token 用量**、**长粘贴折叠与内联编辑**、可定制 **Bento 系统托盘面板**、**更新亮点（What's New）**、**5 步 NSH 新手引导**，并引入 `mimalloc` 内存优化与 Linux/macOS 多合一二进制。

---

### 🚀 主要更新与修复

- **工作区布局与桌面工作台：**
  - **悬浮纸片与一体化右侧面板：** 主会话、分屏、右侧停靠面板、底部终端与右侧活动栏统一呈现为等高圆角悬浮纸片，搭配连续磨砂玻璃背景（也可一键切回经典平铺）。新增无活动栏的 **一体化面板（Unified Panel）**，按需打开标签页并按「布局」设置排序呈现纵向工具启动页，可选固定文件树分屏。
  - **导航架构与布局设置：** 左侧支持 **经典（默认）/ 活动栏 / 紧凑停靠**，多实例视图支持顶部横向 **标签页（默认）** 与分组树切换；所有布局框架、磨砂背景、侧边栏层级、模式顺序、全局导航排序、右侧工作台与阅读宽度集中至 **设置 → 布局**。精简编辑器标签栏操作，并同步焕新桌面端与移动端的配置中心和用量统计图标。
  - **输入框草稿（Composer Drafts）：** 按 `⇧⌘S`（`Shift+Super+S`）或点击新建会话/当前会话输入框的草稿按钮即可本地暂存未写完的提示词，支持 `当前 / 全部` 范围切换、悬停预览及原子交换恢复，完整保留内联引用芯片、附件与斜杠命令。
  - **实时与单轮 Token 用量：** 生成期间在输入框上方状态栏持续刷新当前轮次 Token 计数；轮次完成后可在底部元数据栏展开单轮 Token 明细，本地与远程后端均已支持。
  - **长粘贴折叠与内联编辑：** 粘贴大段文本自动折叠为紧凑占位芯片，支持悬停预览以及带虚拟滚动的弹窗内联编辑（支持 `Cmd/Ctrl+S`、实时行/字符/字节统计；已发消息以只读模式支持划词复制）。
  - **Bento 系统托盘控制面板：** 全新可定制 4 列 **Bento 托盘面板** 一眼查看活跃会话（带 Agent 品牌图标与动态 3D Bot 形象）、待处理审批、独立按本地零点切分的今日 Token 图表、订阅配额、**Bot 总览**、**运行健康**、**仓库与 CI 监控** 组件、工作流状态与 Repo Hub 快捷入口，支持编辑模式调大小（`2x1`/`4x1`/`2x2`/`4x2`）、预设切换与 Linux 托盘钉住。
  - **更新亮点与全新 NSH 引导：** 桌面端与移动端新增离线内置的 **What's New（更新亮点）**，升级后自动呈现版本精华（桌面端 NSH 弹窗支持展开图文与灯箱放大，移动端提供原生弹窗与宿主机版本提示，可在 **设置 → 关于** 随时回看）；桌面端新增 5 步 NSH 引导流程，采用主题主色统一视觉、集成 30fps 交互式 3D Bot 展台、第二步支持实时工作区布局变形预览、60+ Agent 目录、托管安装进度条与内嵌网络代理配置（可在 **设置 → 通用 → 引导设置** 随时重开）。
  - **底层 UI 引擎升级：** 升级至 `gpui-fast 0.1.25` 与 `gpui-kit 1.2.0`，适配编辑器与 Diff 视图，加入 `GlideFill` 悬停跟随动效，消除响应式状态更新导致的弹窗与输入框闪烁。
- **多 Agent 可视化工作流（Beta · 设置 → 开发者 → 实验性功能）：**
  - 默认收口于 **设置 → 开发者 → 实验性功能**（`工作流 (Beta)` 开关，关闭时自动隐藏入口并在桌面端、移动端、TUI 与 Bento 托盘保持同步）。
  - 完整落地异步后台多 Agent 工作流引擎：支持并行 DAG 分层执行、真取消、回环重试边、终端/Git/文件校验节点、上下游输出传递、失败节点断点重试、本地/远程审批通过后自动恢复以及定时任务触发。
  - 桌面端 NSH 流程图画布支持空白/模板/AI 简述创建、JSON 导入导出、工作区/Worktree/定时行内编辑、单节点级 Agent / 供应商 / 模型 / 模式 / 思考深度与权限策略配置（支持用户自主开启完全访问/自动审批）、分支与回环编排、带备注的行内审批以及侧边栏折叠式工作流会话抽屉。
  - 移动端新增原生 **工作流** 页面（侧边抽屉入口、提醒徽标、实时运行追踪、行内审批与断点重试），TUI 新增 **工作流** 浮层（`Alt+W`）。
- **云端助手与 Bot Space：**
  - 从 Bot 侧边栏 `+` 菜单（**接入云端助手**）或 **配置中心 → 插件**（`Bot 扩展`）下载 **Muse、Manus、Dots** 等云端助手扩展插件并一键接入 Vibex Bot，支持第三方插件连接器自带主题 Logo、多语言说明及实时 3D Bot 形象选择器（预设轮播、自定义主题色与轮廓 JSON 编辑）。
  - 支持流式对话、云端图片附件自动物化并在 Markdown 中内联渲染、统一检查器与主题适配的 3D Bot 委派胶囊；本地 Bot 可通过可折叠的 **云端委派卡片** 委派非编程任务，群聊委派自动隔离远端会话并将回复准确投递回原群聊；同步补齐 Bot 群聊护栏、例行任务配额及移动端、TUI 与 IM 通道的跨端协同。
  - **Bot 侧边栏、Needs You 与通知降噪：** Bot 列表与话题默认稳定排序并持久化，支持独立 **列表排序** / **话题排序** 与分组内/跨分组拖拽重排（#146）；全端统一规范 Bot 主会话标题（去除旧版「Home」后缀）；将 `NeedsYou` 提问精准路由回发起话题、隔离工作项托盘并跳过已归档/已删除会话（#147）；全端静默过滤内部 Bot 轮次、`[[QUIET]]`、`vibex_bot_noop` 与委派子任务通知。
- **内嵌 UI 回复卡片、Agent Canvas 与阅读体验：**
  - 全面支持 16 类内嵌 `vibex-card` 围栏卡片（`matrix`、`kpi`、`chart`、`quota`、`status`、`summary`、`refs`、`changeset`、`milestones`、`snippet`、`checklist`、`compose`、`pick`、`survey`、`params`、`widget`，以及通用 `table` 回退），原生适配 **桌面端（项目与 Bot 会话）、移动端及 TUI**（支持 Unicode/ASCII 回退与 `NO_COLOR` 安全模式）。
  - **Agent Canvas 工作室：** 支持 `预览 / 批注 / 编辑` 模式切换，新增 Figma 风格空间批注钉（自动聚合、历史版本切换与批量评审发送）、多端视口预设（`自适应` / `桌面 1280px` / `平板 768px` / `手机 390px`）、导出与内容引用，并重塑时间线中的画布预览卡片。
  - **主题自适应内联代码着色与文件悬停预览：** 行内代码以圆角微着色胶囊呈现（Vibex Dark 搭配暖橙着色），工作区文件引用（含 `file:line` 与 `file://`）自动升级为可点击芯片，悬停即可语法高亮预览文件、行段、目录与图片（可在 **设置 → 会话** 开关）。
- **移动端（iOS / Android）：**
  - **Android 16+ 实况通知与 ColorOS 16 流体云：** 原生接入实况状态栏胶囊（确保活跃胶囊稳定展示实时计时或关键状态芯片）、三行展开态卡片、锁屏实时计时、隐私脱敏与深浅色自适应描边光环，支持按会话展示审批快捷操作、计划进度与运行摘要，配合单卡片前台保活减少后台断联。
  - **多 Agent 组合图标与 3D Bot 形象：** 多会话自动展示组合 Logo 与环境光环；Bot 会话端到端接入立体 **3D Bot 形象**（实况通知采用状态驱动姿态，悬浮胶囊支持 30fps 动态渲染）。
  - **富通知与权限引导：** 全新双优先级通知控制器支持 `BigTextStyle` 摘要、Agent/Bot 3D 徽标、分组与完成态去重；配对后提供带实时预览与自动刷新清单的通知/流体云权限引导页、会话内提醒横幅，以及 10 秒本地测试胶囊与各厂商保活排查指南。
- **Model Gateway、Repo Hub、性能与问题修复：**
  - **Model Gateway 默认透传 Agent CLI User-Agent：** 网关默认将各 Agent CLI 原生 `User-Agent` 透传至上游，可在 **设置 → 通用（网络）** 与 **配置中心 → Model Gateway → 设置** 全局切换，并支持按供应商单独覆盖。
  - **Repo Hub 与 Repo Steward：** 重启后自动记住 Repo Hub 当前工作区、标签页、筛选条件与选中项；按项目去重 Repo Hub 工作区（#148）；Repo Steward 轮询模式支持识别已合并 PR（#150），并修复刷新后执行身份丢失与孤立绑定清理问题。
  - **更低内存占用与更顺滑的渲染/数据库体验：** 桌面端与 Server 启用 `mimalloc 3.7.3` 全局分配器（Linux/Android 禁用 THP 并限制 glibc arena 数量）；消除 Bot Space 逐帧快照深拷贝与重复时间线遍历；优化会话树轮询与时间线压缩 SQLite 索引查询并复用热读连接；内置字体与静态资源改用静态切片，消除 rodata 重复占用。
  - **安装包进一步瘦身：** Linux 与 macOS 将 `vibex` CLI 并入多合一 `vibex-desktop` 二进制，消除重复二进制拷贝；优化 Cargo Release 编译档位（整体 `opt-level = "s"`，渲染/排版/终端/加密/SQLite 热路径保持 `opt-level = 3`）。
  - **插件与主题体验：** **用 AI 创建插件** 制作主题时支持渐进式实时预览，每次合法保存即时生效、轮次完成自动应用；补全插件市场各页面加载态与防重复提交保护；市场源切换为 GitHub Raw 并支持单文件原子签名清单；折叠侧边栏时保持右侧挂载与状态徽标常驻，输入密钥与设置项不再失焦。
  - **Agent、远程连接与稳定性修复：**
    - 识别 Antigravity ACP executor 初始化失败并支持单次自动重建恢复（#145），隔离新版统一 Antigravity CLI 的 `--gemini-dir` 防止 Provider API Key 会话覆盖 Google OAuth 凭据，修复 `usage_update` 触发附件注册锁重入，并为云端助手跳过多余的本地 ACP 预热。
    - Relay 与远程客户端 WebSocket 均已支持走系统/应用网络代理，并在重试时立即唤醒退避定时器；加速远程工作区右侧 Git 面板就绪速度（支持预填充分支与变更状态并流式探测，消除子进程阻塞）。
    - 将工作流自动化执行与流程图变更统一调度到运行时 Tokio 句柄，避免在 UI 前景线程上下文中触发 Panic 或中途取消。
    - 支持思考过程划词选择、Side Chat 详情展开及更丰富的 UI 卡片 Schema（#144）。
    - 增强无头 Server 对端 Bot Link 守护与对端显示名称广播，Bot Link 优先走局域网直连并在邀请界面隐藏官方 Relay 源地址。
    - 排查并修复全工作区 `bool::then_some` 急求值导致的下溢与越界 Panic 隐患（含上下文压缩后活跃轮次 Token 差值下溢），为 MCP 与 Skills 编辑器补充未保存拦截与稳定焦点，修复弹窗 `Enter` 键误关闭与所有开放 CodeQL 告警，并同步内置模型目录（**52 家供应商、2,195 个模型**）。

---

### ⬆️ 升级指南

直接使用 **0.2.2** 覆盖安装即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、配置、Bot 与远程主机都会完整保留。

1. **建议同步升级桌面端、Server 与移动端：** 云端助手、多 Agent 工作流、内嵌 UI 回复卡片、实时与单轮 Token 统计及代理穿透在两端均为 0.2.2 时自动生效（旧版本仍可安全兼容降级）。
2. **悬浮纸片与布局定制：** 0.2.2 默认启用悬浮纸片风格，可随时在 **设置 → 布局** 中切回经典平铺、更换左侧活动栏/紧凑停靠，或启用一体化右侧工作台。
3. **Android 实况通知与流体云：** Android 16+ / ColorOS 16 设备可按升级后的通知权限引导（或前往 **设置 → 通知**）依次开启通知、实况提醒与后台保活权限，并可触发 10 秒测试胶囊验证效果。
4. **Model Gateway User-Agent 透传：** 0.2.2 默认透传各 Agent CLI 的原生 `User-Agent`，如需切回 Vibex 网关默认值，可在 **设置 → 通用（网络）** 或 **配置中心 → Model Gateway → 设置** 调整。
5. **AUR / Nix 用户：** 照常通过 `vibex-bin`（AUR）或 `github:vibex-ai/vibex`（Nix flake）更新即可。
6. **macOS 首次打开提示（未公证构建）：** 如系统提示无法验证开发者，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中放行）即可。
