# Vibex v0.1.16 Release Notes

## English

### 📌 Release Overview

**Vibex 0.1.16:**

- Introduces **Repo Hub (Beta)**, bringing Pull Requests, Issues, CI runs, Releases, GitHub Projects V2, stacked PRs, and scheduled pre-review triage into one unified workbench across Desktop, Mobile, Bot, IM channels, and Operator MCP (external control);
- Rebuilds Desktop **Settings**, **Usage Statistics**, **Repo Hub**, **Global Search**, and **Device Pairing**, alongside unified CJK Markdown bold and italic rendering fixes across Desktop, Mobile, and TUI;
- Upgrades the **multi-instance workbench** with a persistent connection pool, unified single/all/online sidebar views with drag reordering and scroll memory, target instance selection for new sessions, three-tier config scope, and cross-instance Global Search (`@host`);
- Launches **Helper AI (Settings → Helper AI)** with the composer **Prompt Rephraser** and **Git Commit Message Generator**, plus **ad-hoc split panes** on the Desktop session view.

---

### 🚀 What's new & fixed

- **Repo Hub across Desktop, Mobile, Bot, IM & Operator MCP:** manage GitHub (`gh`), GitLab (`glab`), Forgejo (`tea`), and Gitea (`tea`) repositories directly inside Vibex. Includes PR and Issue creation/editing, labels and assignees, search and quick filters, review timelines, right-hand inspectors, review thread replies and resolution, syntax-highlighted PR diff file trees, CI run filters and job breakdowns, Release notes and assets, GitHub Projects V2 boards and quick actions, stacked PRs, SWR caching with parallel loading, IM outbound approval cards, and scheduled pre-review triage.
- **Multi-Instance Sidebar, Connection Pool & Cross-Instance Search:** moved runtime switching into an animated sidebar header popover backed by `RuntimeConnectionPool` with per-runtime background mirrors, offline cache, auto-connect, and instant focal swaps. Added unified **Single / All / Online** multi-instance sidebar views (tabs and grouped modes) with drag reordering, per-instance scroll memory, OS-aware runtime icons, target instance selection in the new-session footer, cross-machine Waiting-for-you badges, three-tier config scope (Client-Local / Instance-Scoped / Cross-Instance), cross-instance Usage aggregation, and `@host` filtering with cross-instance jumps in **Global Search**.
- **Helper AI, Prompt Rephraser & Git Commit Message Generation (#56, #57, #60):** added **Settings → Helper AI** (opt-in, off by default) with a shared one-shot client supporting the local Model Gateway or direct Provider calls and a built-in Test action (#56); added the composer **Prompt Rephraser** (`RephraseComposerDraft`, default `Cmd/Ctrl+Shift+I`, also available in the home composer) with multiline custom instructions, optional `CLAUDE.md` / `AGENTS.md` context, token/attachment preservation, and one-click Undo (#57); and added AI **Git Commit Message Generation** beside the Git commit box using recent commit history and selected diffs within a bounded prompt budget (#60).
- **Ad-Hoc Split Panes on Desktop Session View (#55, #58):** open multiple sessions side by side without creating a persistent group — `Alt`-click a sidebar row, choose **Open in split** (**Split right** / **Split down**), or drag a session row onto the conversation view. Supports drag-and-drop pane rearrangement, merging back to single view, and closing focused panes via `CloseSessionPane` (`Ctrl+Alt+W` / `Cmd+Ctrl+W`) with automatic pane-limit and hidden-page guards.
- **Desktop NSH UI Overhaul, Workbench Polish & CJK Typography (#70):** rebuilt **Settings** (all 17 sections), **Usage Statistics** (adding custom date ranges and fixing Antigravity token accounting), **Repo Hub**, **Global Search** (arrow-key navigation, auto-scroll, and left/right scope switching), **Device Pairing**, and the **SSH Home Conflict** dialog on Native Shell (`nsh`) with borderless tonal surfaces, root-layer overlay portals, and unified smooth fade-slide open/close motion across dialogs. Styled the right editor and integrated panel as inset cards, redesigned the empty editor pane as a grouped quick launcher, added a compact dismissible Git repo card with a resizable commit box, added file-type icons for inline file links on Desktop & Mobile, added context menus to copy paths/URLs on inline Agent tokens and Markdown links, normalized bold/italic bare URLs in Markdown, improved Bot chat text selection copy (`Ctrl/Cmd+C`), per-scope Bot draft persistence, Windows `file:///C:/...` link opening, contrast, and slim-to-full composer switching (#70), fixed CJK emphasis and bold rendering across Desktop, TUI, and Mobile (plus Linux bold CJK font routing and Windows default system UI font resolution), and eliminated Linux popover compositor fade lag and exit afterimages.
- **Remote & Relay Performance Overhaul (#62, #63, #64, #67, #68):** bounded concurrent remote RPC slots with relay ban backoff (#62); coalesced mobile remote refreshes and narrowed event subscriptions (#63); eliminated desktop remote read amplification (#64); authenticated once per connection with aggregated read audits (#67); introduced versioned session catalogue delta sync (`ListSessionsSince`) with sidebar event payloads so quiet reconnects require a single delta RPC (#68); and returned turn RPCs once admitted to eliminate false timeout warnings on Mobile.
- **Workspace Snapshot, Compute Worker & Runtime/MCP/Security Fixes (#54, #59, #65, #66, #69):** added `vibex-workspace-snapshot` local snapshot packing/unpacking and multi-root `PathRewriteMap` rewriting across Vibex timelines and Claude/Codex importers (#54); introduced the isolated `ComputeWorker` device role, dedicated worker pairing flow (`pairing-code --compute-worker`, `worker pair|run|status|runtimes`), and `device.exec.status` (#59); added `vibex_archive_session` / `vibex_unarchive_session` for owned child sessions and optional `sessionRef` support in `vibex_set_session_title`, fixed Antigravity thinking-suffix model config matching, and unblocked recovery from `FailedUsingPrevious` on new delegations (#69); fixed Model Gateway Responses API streaming `output_item` lifecycle in translated mode for strict clients such as OpenCode (#66); cleaned up residual pre-allocated switches and surfaced fork failure reasons when cancelling queued dispatches (#65); fixed mobile pager dead-zone settling, deduplicated same-day Nightly releases, hardened SQLite transient error handling, and resolved 40 open CodeQL security alerts.

---

### ⬆️ Upgrading

**How to upgrade:** install **0.1.16** over the previous version. Desktop, Android, and iOS all upgrade in place while preserving your sessions, workspaces, Provider settings, Skills, remote hosts, and drafts.

**Notes for Repo Hub, Helper AI, Remote & Platform users:**

1. **Repo Hub CLI prerequisites:** Repo Hub uses your locally authenticated forge CLI (`gh` for GitHub, `glab` for GitLab, or `tea` for Forgejo/Gitea). For GitHub Projects V2 actions, ensure your `gh` token includes the `project` scope (Repo Hub displays a setup hint when missing).
2. **Helper AI opt-in:** Helper AI is disabled by default. Configure a Model Gateway route or saved Provider under **Settings → Helper AI** to enable the composer Prompt Rephraser and Git Commit Message Generator.
3. **Upgrade Desktop, Server & Mobile together for Remote Delta Sync:** `ListSessionsSince` catalogue delta sync activates automatically when both client and runtime are on **0.1.16**; mixed versions fall back safely to full listing.
4. **AUR / Nix users:** update through your package manager as usual (`vibex-bin` on AUR or `github:vibex-ai/vibex` flake).
5. **First launch on macOS (unsigned build):** if macOS reports that Apple cannot check Vibex for malicious software, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once after moving `Vibex.app` to `/Applications` (or allow it in **System Settings → Privacy & Security → Open Anyway**).

---

## 中文

### 📌 版本速览

**Vibex 0.1.16：**

- 推出 **仓库中心（Beta）**，将 Pull Requests、Issues、CI 运行、Releases、GitHub Projects V2、堆叠 PR 与定时预审分诊整合进统一工作台，支持桌面端、移动端、Bot、IM 渠道与 Operator MCP（外部控制）；
- 全面重构桌面端 **设置**、**用量统计**、**仓库中心**、**全局搜索**、**设备配对**，并统一修复桌面端、移动端与 TUI 的中文/CJK Markdown 粗体与斜体渲染；
- 全面升级 **多实例工作台**，带来持久连接池、支持拖拽排序与滚动记忆的统一单实例/全部/在线侧边栏视图、新建会话目标实例选择、三层配置作用域与跨实例全局搜索（`@host`）；
- 推出 **辅助 AI（Settings → 辅助 AI）**，落地输入框 **提示词润色（Prompt Rephraser）** 与 **Git 提交信息生成**，并在桌面端会话视图新增 **临时分屏（Ad-hoc Split Panes）**。

---

### 🚀 更新与修复

- **全端仓库中心（Repo Hub，覆盖桌面端、移动端、Bot、IM 与 Operator MCP）：** 直接在 Vibex 中管理 GitHub（`gh`）、GitLab（`glab`）、Forgejo（`tea`）与 Gitea（`tea`）仓库。支持 PR / Issue 创建与编辑、标签与指派管理、搜索与快捷筛选、评审时间线、右侧检查器、评审讨论串回复与解决、带语法高亮的 PR Diff 文件树、CI 运行筛选与 Job 拆解、Release 说明与附件查看、GitHub Projects V2 看板与快捷操作、堆叠 PR、SWR 缓存并行加载、IM 外发审批卡片以及定时预审分诊调度。
- **多实例侧边栏、连接池与跨实例搜索：** 将运行时切换移至带动画的侧边栏顶部浮层，由 `RuntimeConnectionPool` 提供按实例独立的后台镜像、离线缓存、自动重连与毫秒级焦点切换。新增统一的 **单实例 / 全部 / 在线** 多实例侧边栏视图（标签页与分组模式），支持拖拽排序、按实例记住滚动位置、按操作系统区分的实例图标、新建会话底部目标实例选择器、跨机器“等待处理”聚合提醒、三层配置作用域（本地客户端 / 单实例 / 跨实例）、跨实例用量汇总以及全局搜索中的 `@host` 实例过滤与跨实例直达跳转。
- **辅助 AI、提示词润色与 Git 提交信息生成（#56、#57、#60）：** 新增 **设置 → 辅助 AI** 配置页（默认关闭）与共享单次调用客户端，支持经由本地 Model Gateway 或直接调用已保存 Provider 并内置连通性测试（#56）；新增输入框 **提示词润色**（`RephraseComposerDraft`，默认快捷键 `Cmd/Ctrl+Shift+I`，同步支持首页新建会话输入框），支持多行自定义改写指令、可选附带 `CLAUDE.md` / `AGENTS.md` 项目上下文、严格保留内联令牌与附件占位符及一键撤销（#57）；在 Git 面板提交框旁新增 AI **提交信息生成**，结合近期提交记录与已选 Diff 在受控预算内生成提交说明（#60）。
- **桌面端会话视图临时分屏（#55、#58）：** 无需创建持久分组即可并排查看多个会话——按住 `Alt` 点击侧边栏会话、通过右键菜单选择 **在分屏中打开**（**向右分屏** / **向下分屏**），或直接将侧边栏会话拖入对话区即可开启临时分屏。支持分屏间拖拽重排、一键合并回单视图，以及通过 `CloseSessionPane`（`Ctrl+Alt+W` / `Cmd+Ctrl+W`）关闭当前分屏窗格，并完善窗格上限与非会话页保护。
- **桌面端 NSH 界面重构、工作台打磨与 CJK 排版修复（#70）：** 基于 Native Shell（`nsh`）全面重构 **设置**（全部 17 个分区）、**用量统计**（新增自定义日期区间并修复 Antigravity 用量与 Token 拆分统计）、**仓库中心**、**全局搜索**（方向键选中、自动滚动与左右键切换作用域）、**设备配对** 以及 **SSH 主目录冲突弹窗**，采用无边框色块层次、根层浮层 Portal 与全弹窗统一的平滑淡入滑动开关动效。将右侧编辑器与集成面板升级为无边框内嵌卡片，重构空白编辑器分组快捷启动卡片，新增可折叠 Git 仓库紧凑卡片与可调高度提交框，为桌面与移动端内联文件链接补充文件类型图标，为 Agent 内联令牌与普通 Markdown 链接新增右键复制路径/地址菜单并规范化加粗/斜体裸 URL 渲染，优化 Bot 气泡选区复制（`Ctrl/Cmd+C`）、按会话隔离的 Bot 草稿持久化、Windows `file:///C:/...` 链接打开、深色对比度与精简/完整输入框自动切换（#70），统一修复桌面端、TUI 与移动端的 CJK 粗体与斜体渲染（含 Linux 中文粗体路由与 Windows 默认系统 UI 字体解析），并消除 Linux 浮层合成淡出卡顿与退出残影。
- **远程与中继全链路性能优化（#62、#63、#64、#67、#68）：** 为远程 RPC 增加并发槽上限与中继限流退避（#62）；合并移动端远程刷新并收窄事件订阅范围（#63）；消除桌面端远程读请求放大（#64）；改为单连接一次鉴权并聚合只读审计记录（#67）；引入带版本号的会话目录增量同步（`ListSessionsSince`）与侧边栏事件载荷，使静默重连仅需一次增量 RPC（#68）；并将回合提交 RPC 改为受理后立即返回，消除移动端误报超时提示。
- **工作区快照、计算节点与运行时/MCP/安全修复（#54、#59、#65、#66、#69）：** 新增 `vibex-workspace-snapshot` 本地快照打包/解包引擎与多根目录 `PathRewriteMap` 路径重写（覆盖 Vibex 时间线与 Claude/Codex 导入器，#54）；引入角色隔离的 `ComputeWorker` 计算节点、专用配对流程（`pairing-code --compute-worker`、`worker pair|run|status|runtimes`）与 `device.exec.status`（#59）；在 Agent-delegation MCP 中开放针对 Owned 子会话的 `vibex_archive_session` / `vibex_unarchive_session` 并为 `vibex_set_session_title` 增加可选 `sessionRef`，修复 Antigravity 带思考后缀模型的配置匹配与 `FailedUsingPrevious` 委派恢复（#69）；修正 Model Gateway 翻译模式下 Responses API 流式编码的 `output_item` 生命周期以兼容 OpenCode 等严格客户端（#66）；取消待派发消息时自动清理残留预占切换并透出分叉失败原因（#65）；修复移动端翻页死区回弹、同日 Nightly 发布去重与 SQLite 瞬态错误容错，并修复 40 项公开 CodeQL 安全告警。

---

### ⬆️ 升级指南

**如何升级：** 直接使用 **0.1.16** 覆盖安装旧版本即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、Provider 配置、Skills、远程主机与草稿均完整保留。

**仓库中心、辅助 AI、远程同步与各平台注意事项：**

1. **仓库中心 CLI 前置要求：** 仓库中心复用本机已登录的命令行工具（GitHub 使用 `gh`，GitLab 使用 `glab`，Forgejo / Gitea 使用 `tea`）。如需在仓库中心操作 GitHub Projects V2，请确保 `gh` 令牌包含 `project` 权限（缺失时界面会自动提示配置指引）。
2. **辅助 AI 默认关闭：** 如需使用输入框提示词润色与 Git 提交信息生成，请在桌面端 **设置 → 辅助 AI** 中配置本地 Model Gateway 或已保存的 Provider。
3. **建议同步升级桌面端、Server 与移动端以启用增量同步：** `ListSessionsSince` 目录增量同步在客户端与运行时均为 **0.1.16** 时自动生效；跨版本连接会自动安全回退至全量列表同步。
4. **AUR / Nix 用户：** 继续通过系统包管理器更新即可（AUR `vibex-bin` 或 `github:vibex-ai/vibex` flake）。
5. **macOS 首次打开提示（未公证构建）：** 将 `Vibex.app` 拖入 `/Applications` 后，若系统提示“Apple 无法检查其是否包含恶意软件”，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中允许）即可正常打开。
