# Vibex v0.1.15 Release Notes

## English

### 📌 Release Overview

**Vibex 0.1.15:**

- Launches **Intelligent UI** across Desktop, Mobile, and TUI, letting Agents render interactive cards, blocking confirmation forms, native charts, tables, MCP Apps, pinned views, and auto-sized sandboxed HTML canvases directly inside the conversation timeline;
- Introduces the experimental **Vibex Bot (beta)**, featuring procedural 3D avatars, persistent memory, multi-bot group rooms, scheduled routines, and Git worktree project-session custody;
- Brings **predicted next-input suggestions**, interactive colored reference tokens, and cross-session search with `@`-mention digests;
- Adds a **daily Nightly release channel** — early adopters can switch to the Nightly update channel in **Settings → About** to receive the latest builds every day;
- Delivers major improvements to the File Editor, Git conflict handling, Mobile queue editing and reconnect reliability, and remote instance workflows.

---

### 🚀 What's new & fixed

- **Intelligent UI (Declarative Cards, Native Charts, Sandboxed HTML & MCP Apps):** Agents can now emit rich interactive UI surfaces directly in the timeline via `vibex_render_ui`, `vibex_update_ui`, and `vibex_render_html` — including KPI summaries, expandable data tables, blocking confirmation/configuration forms, native charts, MCP Apps, pinned views, and card quoting. Desktop HTML canvases auto-size, allow direct wheel scrolling, stay warm across session switches, reclaim idle historical tabs, and render locally even on remote runtimes; Mobile renders inline cards and HTML canvases with adaptive layouts, semantic tones, popup viewing, and Android safe-area support.
- **Vibex Bot (Experimental Beta):** opt in via **Settings → Developer → Vibex Bot (beta)** to unlock the sidebar **Projects / Bots** switcher and dedicated Bot workspace across Desktop and Mobile. Includes persistent Bot memory & dream distillation, an IM-first Bot roster with multi-bot group rooms, reply modes & handoff chains, scheduled routines, proactive greetings & daily digests, per-Bot Agent/Provider/Model pickers, a procedural 3D volumetric avatar studio (15 animated presets, custom RGB & monochrome palettes, press-and-drag 3D rotation, idle choreography, and `vibex_bot_update_avatar`), **project session custody** with automatic Git worktree creation & a docked takeover strip above the composer, and a mobile horizontal animated Bot strip with Bot detail pages.
- **Predicted next-input, interactive inline tokens & session search:** added `vibex_predict_input` so Agents can propose concise Tab-acceptable next prompts across Desktop (with inline Tab icon and Backspace dismissal), TUI, and Mobile (expandable accept bar); upgraded inline mentions and tokens across Desktop, Mobile, and TUI with theme-derived colors, interactive icons, and avatar-matched `@bot` badges while keeping bare `@file` mentions safe; and added `vibex_search_session` plus automatic fenced digests of up to three `@`-mentioned conversations in prompts and edit-and-resend flows (#47, #52).
- **Desktop-to-Desktop Relay pairing & cooperative `VIBEX_HOME` handover:** Desktop can now pair with another Desktop by pasting `#/pair/` offer links (`vibex://open/<transport>#/pair/<offer>`) over Direct, Tailnet, or end-to-end encrypted Relay rooms (#49, #51); added cooperative `VIBEX_HOME` ownership handover/attachment and safe handling of locked remote homes during SSH upgrade, uninstall, and legacy attach; synced sidebar folders, project order, and composer queues across SSH/headless authority switches; hydrated host-local image attachments in remote timelines and inlined local images in remote queued/edited messages; and paced remote RPC concurrency cleanly.
- **Desktop File Editor, Git conflicts, sidebar & performance:** upgraded the File Panel and Editor workbench with multi-select, drag-and-drop, quick open, delete confirmation, directory reveal, direct file opening outside Git repos, and a fix for Markdown preview viewport collapse; added Git pull conflict prompts (rebase or merge) and continue/abort controls for active rebase & merge conflicts; added project inline double-click rename, automatic project logo matching, a **Today's sessions** filter on Desktop & Mobile, unread project message counts on the Projects tab, and grouped session extension toggles; and fixed desktop prepaint cache busting, idle CPU spin, and 3-second polling spikes alongside shared scroll-state deadlocks between activity details and terminal output (#39).
- **Mobile queue editing, faster reconnect & capsule polish:** added inline editing and scheduling for queued messages on Mobile with desktop draft sync, automatic queue flushing across desktop & headless hosts, and native steering preference for immediate send-now (#36); added root/folder/group filing on the new-session home, mid-text composer palette triggers with loading/retry states, and a dedicated locate-current-session button; sped up foreground reconnect probes with parallel Direct/Relay dialing and fixed stale drafts & dropped new sessions on background send (#37); updated mobile release-check & About URLs to `vibex-ai/vibex` (#38) with hardened APK validation; stabilized timeline pagination during text selection; and refined the Android floating capsule (auto-restore after fullscreen, long-press to open the active session, and scoped virtual-screen lifecycle).
- **Daily Nightly channel & platform/runtime fixes:** introduced the automated daily Nightly release pipeline (`vibex-ai/vibex-nightly`) with in-app **Stable / Nightly** channel switching and automatic pre-nightly SQLite backups (`<home>/backups/pre-nightly-*`); pinned the Claude ACP adapter to `0.117.0`, fixed custom ACP agent visibility, evicted-attachment cleanup, failed runtime-switch recovery, and unrequested config-mirror wedging (#40); preserved custom HTTP headers across MCP editor, market install, and native sync (#35) and unwrapped double-encoded JSON arguments in built-in MCP tools (#42); fixed shared Provider protocol sync overwrites & OpenCode reasoning variants projection (#41); distinguished Windows directory junctions from symlinks via reparse tags; and upgraded core UI foundations to `gpui-fast` 0.1.22, `gpui-kit` 0.13.0, and `nsh` 0.9.0.

---

### ⬆️ Upgrading

**How to upgrade:** install **0.1.15** over the previous version. Desktop, Android, and iOS all upgrade in place while preserving your sessions, workspaces, Provider settings, Skills, remote hosts, and drafts.

**Notes for Mobile, Linux, macOS & Beta users:**

1. **Mobile users upgrading from 0.1.14 (one-time manual install):** the 0.1.14 mobile build pointed its in-app update checker at a legacy repository URL and will not auto-detect 0.1.15. Download the **0.1.15** APK / IPA directly from GitHub Releases and install it over 0.1.14 once — all pairings, hosts, settings, and drafts are preserved in place, and in-app update checks will work again from 0.1.15 onward.
2. **Upgrade Desktop and Mobile together for Intelligent UI:** sessions containing new Intelligent UI cards (`vibex_render_ui` / `vibex_render_html`) require **0.1.15** on both Desktop and Mobile; older mobile builds cannot decode those timeline items.
3. **Vibex Bot (beta):** the Bot workspace is hidden by default while experimental. Enable it under **Settings → Developer → Vibex Bot (beta)** on Desktop to explore Bots, multi-bot rooms, and project session custody.
4. **Nightly channel opt-in:** you can switch between Stable and Nightly updates in **Settings → About**. Vibex automatically creates a SQLite backup under `<home>/backups/pre-nightly-*` before switching or applying a Nightly update.
5. **AUR / Nix users:** update through your package manager as usual (`vibex-bin` on AUR or `github:vibex-ai/vibex` flake).
6. **First launch on macOS (unsigned build):** if macOS reports that Apple cannot check Vibex for malicious software, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once after moving `Vibex.app` to `/Applications` (or allow it in **System Settings → Privacy & Security → Open Anyway**).

---

## 中文

### 📌 版本速览

**Vibex 0.1.15：**

- 在桌面端、移动端与 TUI 全面上线 **智能 UI（Intelligent UI）**，支持 Agent 在对话时间线中直接渲染交互卡片、阻塞确认表单、原生图表、表格、MCP Apps、置顶视图与自适应沙盒 HTML 画布；
- 推出实验性 **Vibex Bot（Beta）**，内置程序化 3D 头像、持久记忆、多 Bot 群聊房间、定时例程与 Git Worktree 项目会话托管；
- 带来 **会话下一步输入预测**、交互式彩色引用令牌以及跨会话检索与 `@` 引用摘要；
- 新增 **每日 Nightly 版本更新发布通道**，想要尝鲜的用户可以在 **设置 → 关于** 中切换到 Nightly 版本更新渠道，每天收到最新更新；
- 并大幅强化文件编辑器、Git 冲突处理、移动端队列编辑与重连、远程实例功能使用体验。

---

### 🚀 更新与修复

- **智能 UI（声明式卡片、原生图表、沙盒 HTML 与 MCP Apps）：** Agent 现可通过 `vibex_render_ui`、`vibex_update_ui` 与 `vibex_render_html` 在时间线中直接呈现 KPI 指标卡、可展开详情的数据表格、阻塞式配置/确认表单、原生图表、MCP Apps、置顶视图与卡片引用。桌面端 HTML 画布支持高度自适应、直接滚轮滚动、切换会话保持活跃、自动回收闲置历史标签页，并在连接远程运行时本地渲染；移动端全面适配智能 UI 卡片排版、语义色调、弹窗查看与 Android 全屏安全区。
- **Vibex Bot（实验性 Beta）：** 在 **设置 → 开发者 → Vibex Bot（Beta）** 中开启后，即可在桌面端与移动端解锁侧边栏 **项目 / Bots** 切换与专属 Bot 工作区。支持 Bot 持久记忆与梦境提炼、IM 优先的 Bot 列表与多 Bot 群聊房间（含多种回复模式与接力链）、定时例程、主动问候与今日摘要、按 Bot 独立配置 Agent/Provider/模型、程序化 3D 立体头像工坊（15 套动态预设、自定义 RGB 与随主题自适应黑白配色、按住拖拽 3D 视角旋转、待机动作编排及 `vibex_bot_update_avatar`）、带自动创建 Git Worktree 与输入框上方接管状态条的 **项目会话托管**，以及移动端顶部横向动态 Bot 栏与 Bot 详情页。
- **下一步输入预测、交互式内联令牌与会话检索：** 新增 `vibex_predict_input` 输入预测，Agent 可在回复后给出简洁的下一步提示词，桌面端支持内联 Tab 图标一键采纳与 Backspace 取消，TUI 与移动端（含长建议展开与勾选采纳按钮）同步支持；桌面端、移动端与 TUI 统一升级内联令牌渲染，支持主题自适应配色、交互图标与带头像颜色匹配的 `@bot` 徽章，同时避免普通 `@file` 引用被会话标题误劫持；新增 `vibex_search_session` 只读会话搜索工具，并在消息发送与编辑重发时自动附加最多 3 个 `@` 引用会话的隔离摘要（#47、#52）。
- **桌面端经由 Relay 跨设备配对与协作式 `VIBEX_HOME` 交接：** 桌面端现可在“使用配对链接连接”中直接粘贴 `#/pair/` 配对链接（`vibex://open/<transport>#/pair/<offer>`），支持直连、Tailnet 与端到端加密 Relay 跨桌面配对（#49、#51）；新增协作式 `VIBEX_HOME` 归属权交接与附着，完善 SSH 升级、卸载与旧目录附着时对已锁定远程目录的处理；跨 SSH / 无头运行时切换时同步侧边栏文件夹、项目顺序与发送队列；远程时间线与编辑/排队消息自动水合或内联本地图片附件，并平滑控制远程 RPC 并发。
- **桌面端文件编辑器、Git 冲突控制、侧边栏与性能优化：** 升级文件面板与编辑器工作台，支持多选、拖拽、快速打开、删除确认、在文件树中定位目录、直接打开非 Git 仓库文件并修复 Markdown 预览视口塌陷；新增分叉分支拉取时的 Rebase / Merge 选择提示以及冲突状态下的继续/中止控制；新增项目双击内联重命名、项目 Logo 自动匹配、桌面与移动端 **今日会话** 筛选、项目标签页未读消息计数与分组化的会话扩展开关；修复桌面端 prepaint 缓存失效、Bot NSH 空转、3 秒轮询毛刺以及活动详情与终端输出框共享滚动状态导致的联动卡死（#39）。
- **移动端队列编辑、前台秒连与悬浮胶囊打磨：** 移动端新增排队消息的内联编辑、定时发送与桌面草稿同步，确保排队消息在桌面端与无头主机上自动续发，并将立即发送优先路由至原生 Steering 且解除选中会话耦合（#36）；新建会话页新增根目录/文件夹/分组归档下拉框，支持正文中间触发补全浮层（含加载与重试状态），并将定位当前会话调整为独立图标按钮；优化切回前台探活超时与直连/中继并行建连，修复切后台发消息残留草稿与新建会话丢失（#37）；修正移动端更新检查与关于页仓库地址至 `vibex-ai/vibex`（#38）并加固 APK 校验；修复文本选中与翻页冲突，并完善 Android 悬浮胶囊（退出全屏自动恢复、长按直达目标会话与虚拟屏控制生命周期隔离）。
- **每日 Nightly 发布通道与跨平台运行时修复：** 新增自动化每日 Nightly 构建管线（`vibex-ai/vibex-nightly`），支持在 **设置 → 关于** 中切换 Stable / Nightly 更新通道，切换或升级前自动在 `<home>/backups/pre-nightly-*` 创建 SQLite 备份；固定 Claude ACP 适配器至 `0.117.0`，修复自定义 ACP Agent 可见性、会话丢失后的附着清理、切换失败后的重试恢复以及未请求配置镜像导致的卡死（#40）；完整保留 MCP 编辑器、市场安装与原生同步中的自定义 HTTP Headers（#35），兼容内置 MCP 解包双重编码的 JSON 字符串参数（#42）；修复共享 Provider 协议同步覆盖与 OpenCode 推理变体投影（#41）；在 Windows 下通过重解析标签准确区分目录联接（Junction）与符号链接；并将底层 UI 框架升级至 `gpui-fast` 0.1.22、`gpui-kit` 0.13.0 与 `nsh` 0.9.0。

---

### ⬆️ 升级指南

**如何升级：** 直接使用 **0.1.15** 覆盖安装旧版本即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、Provider 配置、Skills、远程主机与草稿均完整保留。

**移动端、Linux、macOS 与实验功能用户注意事项：**

1. **移动端从 0.1.14 升级（需手动覆盖安装一次）：** 0.1.14 移动端的应用内检查更新仍指向旧仓库地址，无法自动检测到 0.1.15。请前往 GitHub Releases 手动下载 **0.1.15** APK / IPA 直接覆盖安装一次即可——所有配对记录、主机配置、设置与草稿都会完整保留，升级至 0.1.15 后应用内检查更新即恢复正常。
2. **使用智能 UI 请将桌面端与移动端同步升级：** 包含智能 UI 卡片（`vibex_render_ui` / `vibex_render_html`）的会话需要桌面端与移动端均升级至 **0.1.15**，旧版本移动端无法解析新增的时间线卡片类型。
3. **Vibex Bot（Beta）：** 该功能处于实验阶段，默认隐藏入口；如需体验 Bot 工作区、多 Bot 房间与项目会话托管，请在桌面端 **设置 → 开发者 → Vibex Bot（Beta）** 中开启。
4. **Nightly 更新通道：** 可在 **设置 → 关于** 中按需切换至 Nightly 通道；切换或应用 Nightly 更新前，Vibex 会自动在 `<home>/backups/pre-nightly-*` 生成 SQLite 备份快照。
5. **AUR / Nix 用户：** 继续通过系统包管理器更新即可（AUR `vibex-bin` 或 `github:vibex-ai/vibex` flake）。
6. **macOS 首次打开提示（未公证构建）：** 将 `Vibex.app` 拖入 `/Applications` 后，若系统提示“Apple 无法检查其是否包含恶意软件”，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中允许）即可正常打开。
