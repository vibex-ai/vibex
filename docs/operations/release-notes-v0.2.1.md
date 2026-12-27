# Vibex v0.2.1 Release Notes

## English

### 📌 Highlights

- **Plugin System & Marketplace**: Install native panels, themes, connectors, and Agent tools right from **Config Center → Plugins**, preview themes live without restarting, build plugins with **Create with AI**, and publish directly to GitHub.
- **Bot Link**: Connect Bots across different Vibex instances over LAN, Tailnet, or Relay for direct Q&A, draft review, task handoffs, and multi-Bot rooms — protected by 4 simple permission presets.
- **Full Remote Parity**: Remote instances now support the full workbench experience — including Embedded Browser, Phone Control, Computer Use, Bot Live Stage, Plugins, Helper AI, and Settings — with much smoother switching and terminal responsiveness.
- **Mobile Tablet Mode & Voice Input**: Full iPad and Android tablet / foldable adaptation with multi-pane layouts and keyboard shortcuts, plus native voice input on iOS and Android with Desktop STT fallback.
- **Agents, Visual Polish & Security**: Added native **Jcode** support (60 built-in Agents), refreshed 41 Agent versions, added **GitHub App** identity for Repo Steward, enabled **sidebar frosted glass** by default, hardened security across the workspace, and reduced desktop installer sizes.

---

### 🚀 What's New & Fixed

- **Plugins & Themes:**
  - Manage everything in **Config Center → Plugins** (`Discover`, `Installed`, `Published`), with favorites, update review, 30-day unused plugin cleanup, and automatic **Safe Mode** recovery if a plugin causes startup crashes.
  - **Live Theme Try-On:** try themes before installing with zero restart — supporting custom wallpapers, icons, and subtle decorations.
  - **Panels, Connectors & AI Creation:** extend the right rail, workbench tabs, Bot stage, or floating windows with custom panels; connect external services and custom Agent tools; scaffold new plugins via **Create with AI** and publish to GitHub in one step.
- **Bot Link (Cross-Instance Bot Collaboration):**
  - Pair Bots across machines via one-click LAN discovery, invite code, Tailnet, or Relay; chat directly with linked Bots, `@mention` them in threads, or collaborate in shared Bot Rooms.
  - Choose from 4 plain-language presets (**Off**, **Relay Only**, **Review First**, **Trusted Link**) — linked Bots can never read your machine freely or modify your code without your approval in `Needs you`.
- **Remote Experience:**
  - Remote hosts now match local capabilities across Embedded Browser, Phone Control, Computer Use, Bot Live Stage, Plugins, Helper AI, Git, IM channels, and Settings.
  - Faster instance switching with preserved tab/scroll state, snappier remote terminal typing and resizing, remote editor auto-refresh & formatting, and quicker reconnects after sleep or network changes.
- **Mobile (iOS & Android):**
  - **Tablets & Foldables:** responsive multi-pane layout with resizable splits and hardware keyboard shortcuts on iPad and Android tablets, while phones stay cleanly portrait-locked.
  - **Voice Input:** hold to dictate natively on iOS and Android, automatically falling back to your paired Desktop's speech-to-text when needed.
  - Faster startup and session switching, cleaner Markdown code blocks with copy, sidebar folder/group archiving, collapsible pre-send queue, Git pull/push prompts, and image thumbnails in tool cards (#142).
- **Desktop, Agents & Fixes:**
  - **Sidebar frosted glass** is now on by default (adjustable in **Settings → Appearance**); Agent UI cards support text selection and right-click copy; web links can open in either the embedded browser or your default browser.
  - Added native **Jcode** support (#138, 60 built-in Agents), updated 41 Agent versions, updated the Deepgram icon (#134), and synced the bundled model catalog (52 providers, 2,182 models).
  - **Repo Steward GitHub App:** run automated PR reviews and worker commits under a dedicated GitHub App identity while keeping manual actions on your personal account.
  - Fixed local OAuth logins expiring prematurely (#140), Codex cached token double-counting in Usage Statistics (#141), image loading lag (#139), cross-version backup restores, and Windows SayGo pill edge clipping.
  - Completed a workspace-wide security and stability hardening pass (#182–#332) and improved installer compression across Windows, macOS, and Linux.

---

### ⬆️ Upgrading

Install **0.2.1** directly over your existing version. Desktop, Android, and iOS upgrade in place and preserve all sessions, workspaces, settings, Bots, and paired hosts.

1. **Upgrade Desktop, Server, and Mobile together** so full remote parity, Bot Link, and mobile Desktop STT fallback work end to end (older peers still fall back safely).
2. **Bot Link is off by default:** Bots stay isolated until you explicitly pick a permission preset and pair a peer.
3. **Sidebar frosted glass:** enabled by default in 0.2.1; adjust opacity, wallpaper blur, or toggle it off anytime in **Settings → Appearance**.
4. **AUR / Nix users:** update via `vibex-bin` (AUR) or `github:vibex-ai/vibex` (Nix flake) as usual.
5. **macOS first launch (unsigned build):** if macOS blocks the first launch, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once or allow it in **System Settings → Privacy & Security → Open Anyway**.

---

## 中文

### 📌 核心亮点

- **插件系统与市场**：在 **配置中心 → 插件** 一站式浏览、安装和管理插件与主题，支持不重启试穿主题、**用 AI 创建插件**并一键发布到 GitHub。
- **Bot Link（Bot 互联）**：通过局域网、Tailnet 或 Relay 把不同设备/朋友的 Bot 连起来，支持直接对话、先审后发、任务交接与多 Bot 群聊协作，内置 4 档权限预设守住本机安全。
- **远程体验全面拉齐本地**：连接远程主机后也能直接使用内嵌浏览器、手机控制、电脑操控、Bot Live Stage、插件、辅助 AI 与全部设置，切实例、敲终端和看代码都更流畅。
- **移动端平板适配与语音输入**：完整支持 iPad 与安卓平板/折叠屏多栏布局和外接键盘快捷键；iOS 与 Android 均已支持语音输入，并可自动调用桌面端语音转写兜底。
- **Agent 更新、视觉打磨与安全加固**：新增原生 **Jcode** 支持（内置 Agent 达 60 款），批量更新 41 款 Agent，Repo Steward 支持独立 **GitHub App** 身份，默认开启**侧边栏磨砂玻璃**，并完成全链路安全加固与安装包瘦身。

---

### 🚀 主要更新与修复

- **插件与主题：**
  - **配置中心 → 插件** 统一承载 **发现市场**、**已安装** 与 **我的发布**，支持收藏筛选、升级权限确认、30 天未用插件清理；若插件导致启动异常，会自动进入 **安全模式** 方便一键排查恢复。
  - **主题零重启试穿：** 安装前即可实时预览效果，支持自定义壁纸、图标与界面装饰，满意再保留、不满意一键还原。
  - **扩展面板、连接器与 AI 创作：** 可在右侧边栏、工作台标签页、Bot 舞台或悬浮窗挂载自定义面板，接入外部服务与自定义 Agent 工具；支持 **用 AI 创建插件** 并一步授权发布到 GitHub。
- **Bot Link（跨实例 Bot 互联）：**
  - 支持局域网一键发现、邀请码、Tailnet 或 Relay 配对不同人的 Bot；可直接私聊对端 Bot、在会话中 `@` 协作，或拉进共享群聊室一起推进任务。
  - 提供 **不互联 / 只传话 / 先审后发 / 信任互联** 四档权限预设——对端 Bot 永远无法直接读取你的本机文件，所有代码改动都必须经你在 `Needs you` 中确认后由你自己的 Bot 执行。
- **远程实例体验：**
  - 远程主机现已全面支持内嵌浏览器、手机控制、电脑操控、Bot Live Stage、插件管理、辅助 AI（提交信息与改写）、Git、IM 通道与各项设置。
  - 切换本地/远程实例时保留标签页与滚动位置，远程终端输入与缩放更跟手，编辑器支持自动刷新与格式化，休眠唤醒或切网后重连更快。
- **移动端（iOS / Android）：**
  - **平板与折叠屏：** iPad 与安卓平板支持横竖屏自由切换、多栏停靠、拖拽调宽与外接键盘快捷键，手机端保持专注的竖屏体验。
  - **语音输入：** iOS 与 Android 均支持原生语音听写，识别不可用时可自动回退到已配对桌面端的语音转写服务。
  - 优化冷启动与切会话速度，统一 Markdown 代码块与复制体验，新增侧边栏文件夹/分组归档、可折叠预发送队列、Git 拉取/推送提示及查看图片缩略图（#142）。
- **桌面端、Agent 与问题修复：**
  - 默认开启**侧边栏磨砂玻璃**（可在 **设置 → 外观** 中调节透明度、壁纸模糊或关闭）；Agent 卡片支持划词复制与右键菜单；可选择网页链接在内嵌浏览器还是系统默认浏览器中打开。
  - 新增原生 **Jcode** 支持（#138，内置与收录 Agent 增至 60 款），更新 41 款 Agent 版本，更新 Deepgram 图标（#134），同步内置模型目录（52 家供应商、2,182 个模型）。
  - **Repo Steward GitHub App 身份：** 自动化 PR 评审与代码提交可使用独立的 GitHub App 机器人账号，手动操作仍保留个人账号。
  - 修复本地 OAuth 登录提前失效（#140）、Codex 用量统计重复计算缓存 Token（#141）、图片加载卡顿（#139）、跨版本备份恢复异常以及 Windows SayGo 悬浮胶囊边缘裁切问题。
  - 完成覆盖全项目的安全与稳定性加固（#182–#332），并进一步压缩 Windows、macOS 与 Linux 安装包体积。

---

### ⬆️ 升级指南

直接使用 **0.2.1** 覆盖安装即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、配置、Bot 与远程主机都会完整保留。

1. **建议同步升级桌面端、Server 与移动端：** 远程全功能对等、Bot Link 互联与移动端桌面语音回退在两端均为 0.2.1 时自动生效（兼容旧版本安全降级）。
2. **Bot Link 默认关闭：** 所有 Bot 默认处于「不互联」状态，仅在您手动开启权限预设并完成配对后才会启用跨实例协作。
3. **侧边栏磨砂玻璃：** 0.2.1 默认开启，可随时在 **设置 → 外观** 中调整透明度、壁纸模糊度或关闭。
4. **AUR / Nix 用户：** 照常通过 `vibex-bin`（AUR）或 `github:vibex-ai/vibex`（Nix flake）更新即可。
5. **macOS 首次打开提示（未公证构建）：** 如系统提示无法验证开发者，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中放行）即可。
