# Vibex v0.2.0 Release Notes

## English

### 📌 Release Overview

**Vibex 0.2.0** is a milestone release across Desktop, Mobile, TUI, Headless Server, and Relay:

- **Vibex Bot graduates from beta**, introducing **Vibex Bot SayGo** (Vibex's SkyDive — talk to your Bot to control your computer), **built-in offline speech-to-text (STT)**, parallel direct topics, and cross-instance Bot federation;
- **Expands to 59 built-in ACP Agents**, with **zero-config startup scanning**, user-installed CLI preference with managed fallback, live background quota fetching, managed Agent auto-updates, and deep **Antigravity** and **Claude Code** integration (#120);
- **Launches Repo Hub with GitHub repository automation**, featuring AI deep and multi-model expert PR review — team up with Vibex Bot to put your repository on full AI autopilot;
- **Major Desktop workbench upgrade**: brand-new **Config Center** and **Usage Statistics**, upgraded editor workflows with **Git Diff / Blame / Stash / inline diff review annotations** and **rich Markdown** (LaTeX, Mermaid, PlantUML, GitHub Alerts), **cross-Worktree split panes** (#44), plus **AI translation** and **Side Chat**; smoother streaming message rendering, refined multi-instance workflows, and new page motion design;
- **Mobile & remote upgrades**: full Remote and Relay transport performance overhaul (#61), new Mobile **Config Center**, **Usage Statistics**, and **Repo Hub** entries, and a thoroughly refined Mobile Bot experience.

---

### 🚀 What's new & fixed

- **Vibex Bot SayGo, Live Stage & Offline Speech:** **Vibex Bot** graduates from developer beta into **Settings → Workspace** with reorderable **Projects / Bots** tabs. Start **SayGo** to detach a Bot into a frameless floating companion pill (edge-snap collapse, animated floating subtitles, live waveform, takeoff/return flight animation, physical-input confirm pause, click-through overlays, and optional suppression of auto-opened computer panels on real screens). The resizable **Bot Live Stage** docks Computer Use, Embedded Browser, Phone Virtual Screen, and interactive **Agent Canvas** HTML surfaces (Desktop & Mobile), paired with built-in local **Speech-to-Text** (`Settings → Speech`, `cpal` + `transcribe.cpp` + Silero VAD) for composer dictation and auto-downloaded SayGo voice models.
- **Bot Parallel Topics, Federation & Inspector (#79, #86, #91, #113, #114, #117, #118, #127, #128, #129):** run parallel direct topics with `/btw` context forks, `/reset` lazy context reset with Undo (#91), standby topic pre-warming (#117), real-time auto-titling (#118), archived topic deletion, and main-session MCP tools (`vibex_bot_topic_list|create|rename|archive`, #86). Orchestrate workers across paired instances and collaborate in federated multi-instance Bot Rooms. Rebuilt the Bot Inspector with split follow-up/watch cards, local-timezone snooze (#113), deep-linked Needs-You details & **Open PR** actions (#127), routine execution modes/topic bindings/CRUD tools (#114, #129), atomic `expectedStatus` CAS (#128), custom sidebar groups, pin stars, short tags, and zero-flicker chat streaming & avatars.
- **59 ACP Agents, Zero-Config & Deep Antigravity / Claude Code Integration (#112, #119, #120):** added 43 ACP agents (59 total) with zero-config Tier-0 scanning, user-CLI-first resolution (`PreferUser` / `PreferManaged` / `CustomCommand`), live quota telemetry, memory-pressure reaping, and managed Agent auto-updates. Upgraded to **ACP v1.26** and **Antigravity 1.5.32** unified CLI (YOLO mode, `usage --json`, local history import, `-xhigh` reasoning, terminal auth, #112); shipped deep **Claude Code** support (#121–#126, #132) with full-diff exact approvals, SDK retries/hooks/usage-limit resets, direct typed slash commands, collapsible subagent cards, live wait reasons, on-demand full tool payloads & streaming command output, safe Agent mode adoption, and Windows npm shim fix; and added mid-turn `delivery` modes (`steer`, `interrupt_and_send`) to `vibex_send_message` (#119).
- **Repo Hub & Autonomous Repo Steward (#99, #100, #101, #102):** Repo Hub graduates from beta with a responsive header (#99), decoupled searchable multi-workspace repository switcher (#100), a local-ready **Branches** commit graph with ref badges and branch create/rename/delete (#101), release draft modal, and workflow dispatch inputs. **Repo Steward** adds Bot forge tools, AI deep & multi-model expert PR review, GitHub Actions CI flake triage & stuck-run patrol, inbound webhooks, declarative `.vibex/steward.yml` policies, a live Steward console, and `Contributor` (`AuthoredByMe`) watch scope (#102).
- **Desktop Workbench, Editor/Git/Markdown & Cross-Worktree Splits (#44):** unified full-canvas NSH **Config Center** (Agents, Providers, MCP, Skills, Prompts, Gateway, Route Groups) and **Usage Statistics** on `gpui-fast 0.1.24` / `gpui-kit 1.1.0` / `nsh 0.11.0`, with spring hover highlights, segmented controls, and smooth streaming reveal. Upgraded editing with `gpui-component` **Git Diff** (inline conflict resolution, find/jump/hunk-apply, **inline diff review annotations** with Agent dispatch), **Git Stash**, **Blame**, diagnostics, remaining `tree-sitter` grammars, and rich **Markdown** (LaTeX, Mermaid, PlantUML, GitHub Alerts, frontmatter, task checkboxes, HTML images). Added persistent **Cross-Worktree Split Panes** with **Save as group** (#44 / #116), selection floating toolbar with Helper AI translation & **Side Chat**, docked Computer/Phone previews (`cua-driver 0.84.0`), and `PR_SET_PDEATHSIG` / Windows Job Object process cleanup.
- **Project Port & Compute Worker Jobs (#45, #46):** **Project Port Phase 2** (#46 / #80) transfers complete projects (files, Git branches/stashes/worktrees, and path-rewritten sessions) between paired machines over `project_port.v1` with manifest validation, secret/conflict previews, and resumable chunked downloads. **Compute Worker Phase 2** (#45 / #75, #97, #110) lets Agents run approved commands on paired Linux/macOS workers (`vibex_remote_exec` / `vibex_remote_job` / `vibex_remote_job_cancel`) with per-worker opt-in, approval cards, isolated single-root execution, verified wipe receipts (`receipts.jsonl`), and a live **Settings → Tools & Control → Compute workers** dashboard.
- **Remote/Relay Performance, Mobile Expansion & `vibex-ai.dev` Domain (#61, #72–#74, #96, #98, #103, #105):** full Remote v2 transport overhaul (`event_replay_v1`, `frame_deflate_v1`, `relay_binary_v1`, `event_batch_v1`, `chunked_response_v1`, `connection_auth_v1`, and Relay `flow_ack_v1` pacing with 5 priority lanes). Native Mobile adds **Full Bot Mode**, multi-Bot **Bot Rooms**, parallel direct topics (#105), native **Config Center**, **Usage Statistics**, 4-tab **Repo Hub**, disk-backed cold-start cache (#73), optimistic UI & smooth streaming, and settings/update access on connecting/switcher screens (#103). Desktop adds 30 Hz passthrough rendering & `splice_cached` speedups; synced bundled `models.dev` catalog (52 providers, 2,160 models); and migrated official website/docs and default Relay to `vibex-ai.dev` / `relay.vibex-ai.dev` with automatic legacy migration.

---

### ⬆️ Upgrading

**How to upgrade:** install **0.2.0** over the previous version. Desktop, Android, and iOS all upgrade in place while preserving your sessions, workspaces, Provider settings, Skills, remote hosts, and drafts.

**Notes for 0.2.0 features, Remote & Platform users:**

1. **Vibex Bot & Repo Hub are now in Workspace:** both features have graduated from **Settings → Developer** to **Settings → Workspace** (you can also reorder **Projects** and **Bots** sidebar tabs in Workbench settings).
2. **Offline Speech-to-Text & SayGo:** on first launch of **SayGo** or composer dictation, Vibex automatically downloads the recommended local speech model (managed in **Settings → Speech**) and waits until installation completes before recording.
3. **Compute Worker safety:** newly paired compute workers stay disabled for Agents until you enable **Allow agents to run jobs** in **Settings → Tools & Control → Compute workers**. Use a dedicated OS user account per worker.
4. **Upgrade Desktop, Server & Mobile together & domain migration:** `project_port.v1`, `compute_exec.jobs.v1`, and the Remote v2 transport optimizations negotiate automatically when both sides are on **0.2.0** (older peers fall back safely). Official website/docs and default Relay moved to `vibex-ai.dev` / `relay.vibex-ai.dev`, and existing `relay.peatboy.com` pairings migrate automatically in place.
5. **AUR / Nix users:** update through your package manager as usual (`vibex-bin` on AUR or `github:vibex-ai/vibex` flake).
6. **First launch on macOS (unsigned build):** if macOS reports that Apple cannot check Vibex for malicious software, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once after moving `Vibex.app` to `/Applications` (or allow it in **System Settings → Privacy & Security → Open Anyway**).

---

## 中文

### 📌 版本速览

**Vibex 0.2.0** 是覆盖桌面端、移动端、TUI、无头服务端与 Relay 的里程碑版本：

- **Vibex Bot 告别实验态**，重磅推出 **Vibex Bot SayGo**（Vibex 中的 SkyDive，与 Bot 对话来操控电脑），**内置离线语音转写（STT）**、Bot 并行私聊话题以及跨实例 Bot 联邦协作；
- **内置 ACP Agent 扩展至 59 款**，全面落地 **零配置 Agent 启动扫描**、优先复用本机 CLI 并支持托管回退、后台实时配额获取、托管 Agent 自动更新、以及深度 **Antigravity、Claude Code** 集成（#120）；
- **推出仓库中心，支持 Github 项目仓库自动化**，覆盖 AI 深度/多模型专家 PR 评审、你可以拉上 Vibex Bot 实现 AI 全自动化接管你的仓库；
- **桌面端工作台全面升级**：全新 **配置中心、用量中心**、全面增强编辑器体验 **Git Diff / Blame / Stash / 行内评审批注** 与 **富 Markdown**（LaTeX、Mermaid、PlantUML、GitHub Alerts）、**跨 Worktree 临时分屏**（#44）以及 **AI 翻译** 与 **侧聊会话**；优化了流式会话消息的渲染与多实例使用体验，增加了页面动效设计。
- 移动端优化：完成远程与 Relay 传输层全链路性能重构（#61），移动端新增配置中心、用量中心、仓库中心入口，全面优化 Bot 移动端使用体验。

---

### 🚀 更新与修复

- **Vibex Bot SayGo、实时舞台与离线语音：** **Vibex Bot** 正式告别实验态，迁入 **设置 → 工作区** 并支持自定义 **项目 / Bot** 标签顺序。启动 **SayGo** 即可将 Bot 化身为无边框悬浮伴随胶囊（贴边折叠、胶囊下方动画悬浮字幕、实时声波、起飞/归位飞行动画、物理输入确认暂停、点击穿透，以及真实屏幕 SayGo 时可选抑制自动弹出电脑面板）。可拖拽调整宽度的 **Bot Live Stage** 统一承载电脑操控、内嵌浏览器、手机虚拟屏与交互式 **Agent Canvas**（桌面/移动端同步支持）；同步内置纯本地 **离线语音转写（STT）**（**设置 → 语音**，`cpal` + `transcribe.cpp` + Silero VAD），支持输入框听写与 SayGo 首次启动自动下载推荐模型。
- **Bot 并行私聊、跨实例联邦与检查器重构（#79、#86、#91、#113、#114、#117、#118、#127、#128、#129）：** 支持并行私聊话题、`/btw` 上下文分叉、带发送前撤销的 `/reset` 懒重置（#91）、待命话题预热（#117）、实时自动命名（#118）、已归档话题删除与主会话话题 MCP 工具（`vibex_bot_topic_list|create|rename|archive`，#86）；新增跨实例 Worker 编排与联邦多 Bot 群聊室；重构右侧检查器（跟进/监听拆卡、本地时区稍后提醒 #113、Needs-You 详情与 **打开 PR** #127、例行任务模式/绑定/CRUD 工具 #114/#129、原子 `expectedStatus` CAS #128、自定义分组、星标置顶、短标签及零闪烁流式与头像渲染）。
- **59 款内置 ACP Agent、零配置与深度 Antigravity / Claude Code 集成（#112、#119、#120）：** 新增 43 款 ACP Agent（总计 59 款），落地首次启动零配置扫描、优先本机 CLI 并支持托管回退（`PreferUser` / `PreferManaged` / `CustomCommand`）、后台实时配额遥测、内存压力自适应回收与托管 Agent 自动更新。升级至 **ACP v1.26** 与 **Antigravity 1.5.32** 统一 CLI（YOLO 模式、`usage --json`、本地历史导入、`-xhigh` 思考档位与终端登录，#112）；深度集成 **Claude Code**（#121–#126、#132），带来完整 Diff 精准审批、SDK 重试/Hook/限额重置提示、斜杠命令直通执行、可折叠子 Agent 卡片、等待原因提示、按需完整工具载荷与实时命令输出、安全自主模式切换及 Windows npm 脚本修复；为 `vibex_send_message` 新增中途 steering 与原子中断重发模式（#119）。
- **仓库中心与自动化仓库大管家（#99、#100、#101、#102）：** 仓库中心正式转正，带来响应式顶栏（#99）、跨工作区可搜索仓库切换器（#100）、纯本地 Git 可用的 **Branches 分支图**（含引用徽章与分支管理，#101）、Release 草稿弹窗与 Workflow Dispatch 参数输入；**Repo Steward** 提供 Bot Forge 工具、AI 深度与多模型专家 PR 评审、GitHub Actions CI 抖动分诊与卡死巡检、入站 Webhook、`.vibex/steward.yml` 策略配置、实时控制台及 `Contributor`（`AuthoredByMe`）关注范围（#102）。
- **桌面工作台、编辑器/Git/Markdown 与跨 Worktree 分屏（#44）：** 基于 `gpui-fast 0.1.24` / `gpui-kit 1.1.0` / `nsh 0.11.0` 推出统一全画布 NSH **配置中心**（Agents、Providers、MCP、Skills、Prompts、Gateway、路由组）与 **用量中心**，加入弹簧悬停高亮、分段控件与丝滑流式渐显。升级 `gpui-component` **Git Diff**（行内冲突解决、查找/跳转/单块应用、可直派 Agent 的 **行内 Diff 评审批注**）、**Git Stash**、**Blame**、诊断、全部剩余 `tree-sitter` 语法高亮与 **富 Markdown**（LaTeX、Mermaid、PlantUML、GitHub Alerts、Frontmatter、任务清单与本地 HTML 图片）；新增持久化 **跨 Worktree 临时分屏** 与 **保存为分组**（#44 / #116）、选区悬浮工具栏（辅助 AI 翻译与独立 **Side Chat 侧聊**）、右侧停靠电脑/手机预览（`cua-driver 0.84.0`）以及 Linux `PR_SET_PDEATHSIG` / Windows Job Object 子进程防残留治理。
- **Project Port 与 Compute Worker 远程计算作业（#45、#46）：** **Project Port 第二阶段**（#46 / #80）基于 `project_port.v1` 支持跨机导入完整项目（文件、Git 分支/Stash/Worktree 与自动路径重写的会话），具备清单校验、冲突与敏感文件预览及断点续传分片下载；**Compute Worker 第二阶段**（#45 / #75、#97、#110）开放 `vibex_remote_exec` / `vibex_remote_job` / `vibex_remote_job_cancel`，支持按节点人工开启、强制审批卡片、单根目录隔离执行、经验证的擦除回执（`receipts.jsonl`）及 **设置 → 工具与控制 → 计算节点** 实时状态面板。
- **远程/Relay 性能重构、移动端全面升级与官方域名迁移（#61、#72–#74、#96、#98、#103、#105）：** 完成 Remote v2 传输层重构（`event_replay_v1` 游标回放、`frame_deflate_v1` 直连压缩、`relay_binary_v1` 原生二进制载荷、`event_batch_v1` 事件合批、`chunked_response_v1` 响应分片、`connection_auth_v1` 免重复鉴权，以及 Relay `flow_ack_v1` 流量窗口与 5 级优先级车道）。原生移动端新增 **Full Bot Mode**、多 Bot 群聊室、并行私聊话题（#105）、**配置中心**、**用量中心**、四标签页 **仓库中心**、本地磁盘缓存极速冷启动（#73）、乐观 UI 与流畅流式渐显，以及连接/切换页直达设置与更新入口（#103）。桌面端落地 30 Hz 透传渲染与 `splice_cached` 提速；同步内置 `models.dev` 模型目录（52 家供应商、2,160 个模型）；官方域名与默认中继迁移至 `vibex-ai.dev` / `relay.vibex-ai.dev` 并自动原地迁移旧配对。

---

### ⬆️ 升级指南

**如何升级：** 直接使用 **0.2.0** 覆盖安装旧版本即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、Provider 配置、Skills、远程主机与草稿均完整保留。

**0.2.0 新特性、远程同步与各平台注意事项：**

1. **Vibex Bot 与仓库中心已正式转正：** 两项功能已从 **设置 → 开发者** 迁移至 **设置 → 工作区** 独立管理（还可在工作台设置中调整侧边栏 **项目** 与 **Bot** 标签顺序）。
2. **离线语音转写与 SayGo：** 首次启动 **SayGo** 或使用输入框语音听写时，Vibex 会自动下载推荐的本地离线语音模型（可在 **设置 → 语音** 中管理），安装完成后自动开始录音。
3. **计算节点安全提示：** 新配对的 Compute Worker 默认禁止 Agent 提交作业，需在 **设置 → 工具与控制 → 计算节点** 中手动开启 **允许 Agent 运行作业**；建议为每个计算节点分配独立的系统用户账号。
4. **建议同步升级桌面端、Server 与移动端（含官方域名迁移）：** `project_port.v1`、`compute_exec.jobs.v1` 及远程传输优化会在两端均为 **0.2.0** 时自动协商启用（跨旧版本自动安全降级）。官网/文档与默认官方 Relay 已切换至 `vibex-ai.dev` 与 `relay.vibex-ai.dev`，原有 `relay.peatboy.com` 配对会自动原地迁移。
5. **AUR / Nix 用户：** 继续通过系统包管理器更新即可（AUR `vibex-bin` 或 `github:vibex-ai/vibex` flake）。
6. **macOS 首次打开提示（未公证构建）：** 将 `Vibex.app` 拖入 `/Applications` 后，若系统提示“Apple 无法检查其是否包含恶意软件”，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中允许）即可正常打开。
