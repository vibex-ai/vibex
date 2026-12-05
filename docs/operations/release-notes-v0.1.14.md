# Vibex v0.1.14 Release Notes

## English

### 📌 Release Overview

**Vibex 0.1.14** introduces **Android Phone Control (Virtual Screen)**, allowing desktop Agents to observe and operate a paired Android phone inside an isolated virtual display with live preview, per-app access policies, biometric strong confirmation, lockscreen operation, cellular-only control without Wi-Fi, and seamless main-screen handoff; brings major **mobile client upgrades** including hold-to-talk voice input, multi-file system share intake, an Android global floating status capsule with screen capture & quick ask, and hardened lockscreen keepalive; delivers a **redesigned desktop experience** featuring a new first-launch onboarding wizard, an unboxed Settings shell, **36 paired light/dark themes** across 18 color families, a full sidebar **Archive Center**, and automatic Agent session title updates; and ships significant **Windows, Computer Control, Relay, Quota, and security** fixes.

---

### 🚀 What's new & fixed

- **Android Phone Control & Virtual Screen:** added the `vibex-phone` MCP toolset, Remote v2 reverse device RPC, `PhoneScreenFrame` live streaming, and an Android virtual-screen engine so desktop Agents can drive mobile apps in an isolated virtual display without interrupting the phone's main screen. Includes built-in Android Wireless Debugging self-pairing, Shizuku and local TCP ADB keepalive with Wi-Fi auto-recovery, screen-off virtual display wake (`PowerGroup`), floating live preview with sparse-screen OCR and timeline gesture markers, per-app access policies (`APP_READ_ONLY` / `APP_BLOCKED`) with biometric strong confirmation, bidirectional virtual/main-screen handoff (`phone_handoff`, `phone_take_user_app`, `phone_present_to_user`), a docked desktop phone control strip above the composer, active browser/computer/phone tool icons in the session sidebar, and a Relay server option to disable phone live preview alongside end-to-end flow control.
- **Mobile voice input, media sharing, floating capsule & keepalive:** added hold-to-talk voice input with swipe-up send/cancel gesture zones; upgraded Android and iOS system share intake to stage images, screenshots, and multi-file batches directly into composer drafts; introduced an Android global floating status capsule with edge docking, active session title display, fan action menu, **Ask this screen** / crop-and-annotate capture, floating quick ask, and a Quick Settings tile; hardened lockscreen keepalive with a standalone **App Keep-Alive** settings row, Android accessibility service crash recovery, collapsible privilege switching, improved QR pairing reliability, and token usage display disabled by default.
- **First-launch onboarding, redesigned Settings & Archive Center:** added a centered, four-step full-window first-launch onboarding wizard (language, theme & close behavior, Agent setup/proxy, and optional project import/mobile pairing) with automatic skip for existing installations; redesigned the Settings shell with a borderless tonal sidebar rail, `/` and `Cmd/Ctrl+F` search shortcuts, unboxed panels and About brand lockup, update toggles & contact links in About, and a task-focused **External Control** page; added folder and session-group archiving with a dedicated **Archive Center**; and added **automatic Agent session title updates** with a settings toggle.
- **36 paired light/dark themes:** expanded the built-in theme catalog from 20 to **36 palettes** (18 light + 18 dark) by completing Solarized Dark, GitHub Dark, One Dark, Tokyo Night Day, Nord Light, and Dracula Light, adding 5 new paired color families (**Flexoki**, **Monokai Pro**, **Night Owl**, **Oxocarbon**, and **Vesper**), collapsing the theme selector into a compact two-row grid, and migrating bordered buttons to borderless solid variants.
- **Windows, Computer Control & Quota fixes:** suppressed flashing CMD windows across desktop, runtime, and Agent subprocesses on Windows; materialized DeepSeek Harness runtime without Windows symlinks; offloaded blocking provider probes and simplified Windows verbatim paths; enriched Windows `list_apps` window metadata and multi-instance resolution, fixed the Windows computer-use helper watchdog, and resolved probe queue starvation, spurious cancellation pauses, and MCP port churn; and preferred the Vibex-managed Antigravity ACP server (including business OAuth tokens) over external `agy` CLI when fetching subscription quotas.
- **Relay, desktop stability & security:** kept heartbeating PC Relay rooms alive across overnight sessions by treating `room_ttl_ms` as an idle timeout, evicted stale/offline peers cleanly, and dispatched relay RPCs asynchronously; skipped mounting hidden workbench views under opaque full-screen covers, isolated pinned scrollbar overlay keys, kept stopped turns stopped across relaunch, cleared empty composer queue pauses and auto-continue flashes, completed phone/operator/IM translations; resolved open Dependabot (`minimatch`) and CodeQL alerts (including request body limits in `crates/operator`); and ensured `0755` permissions for Linux AppImage `AppRun`.

---

### ⬆️ Upgrading

**How to upgrade:** install **0.1.14** over the previous version. Desktop, Android, and iOS all upgrade in place while preserving your sessions, workspaces, Provider settings, Skills, remote hosts, and drafts.

**Notes for Linux, macOS & Android users:**

1. **Android Phone Control:** to let desktop Agents operate your phone inside a virtual display, update both Desktop and Android to **0.1.14** and enable Phone Control in mobile **Settings → Phone Control** (via Wireless Debugging self-pairing or Shizuku).
2. **AUR / Nix users:** update through your package manager as usual (`vibex-bin` on AUR or `github:vibex-ai/vibex` flake).
3. **First launch on macOS (unsigned build):** if macOS reports that Apple cannot check Vibex for malicious software, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once after moving `Vibex.app` to `/Applications` (or allow it in **System Settings → Privacy & Security → Open Anyway**).

---

## 中文

### 📌 版本速览

**Vibex 0.1.14** 全新 **Android 手机控制（虚拟屏）功能**，让桌面端 Agent 可以在隔离虚拟屏中观察并操作已配对的 Android 手机，支持实时画面预览、分应用访问策略、生物识别强确认、锁屏可操作、无WIFI仅流量也能控制、实现与主屏无缝接力；为 **移动端** 带来按住语音输入、系统多图/多文件分享、带截图标注与快速提问的 Android 全局悬浮状态胶囊以及更稳健的锁屏保活；全面升级 **桌面端体验**，新增首次启动四步引导、无框化设置中心、覆盖 18 组色系的 **36 套成对明暗主题**、侧边栏 **归档中心** 以及 Agent 会话标题自动更新；并包含大量 **Windows、电脑控制、Relay、配额与安全** 修复。

---

### 🚀 更新与修复

- **Android 手机控制与虚拟屏：** 新增 `vibex-phone` MCP 工具集、Remote v2 反向设备 RPC、`PhoneScreenFrame` 实时画面流与 Android 虚拟屏引擎，桌面端 Agent 可在独立虚拟屏中操作手机应用而不打断主屏使用。内置 Android 无线调试自配对、Shizuku 与本地 TCP ADB 保活及 Wi-Fi 自动恢复、息屏虚拟屏唤醒（`PowerGroup`）、实时悬浮预览窗与稀疏界面文字识别、桌面端时间线操作手势标注、分应用访问策略（只读/禁止）与生物识别强确认、虚拟屏与主屏双向任务接力（`phone_handoff` / `phone_take_user_app` / `phone_present_to_user`）、桌面端输入框上方贴合停靠的手机控制状态条、侧边栏会话工具活跃图标（浏览器/电脑/手机），以及 Relay 服务端禁用手机实时预览开关与端到端流控。
- **移动端语音输入、媒体分享、全局悬浮胶囊与保活：** 新增按住说话语音输入（支持上滑发送/取消手势区）；升级 Android 与 iOS 系统分享接收，可将图片、截图与多文件直接暂存到输入草稿；新增 Android 全局悬浮状态胶囊，支持边缘吸附、显示当前活跃会话标题、扇形快捷菜单、**问此屏幕 / 裁剪标注截图**、悬浮快速提问与系统快捷设置磁贴；强化锁屏后台保活并新增独立的 **应用保活** 设置入口，修复 Android 无障碍服务崩溃并支持自动恢复，新增就绪后的可折叠权限切换器、提升扫码配对稳定性，并将 Token 用量显示调整为默认关闭。
- **首次启动引导、设置界面重构与归档中心：** 为首次安装的桌面端新增居中四步全屏引导（语言、主题与关闭行为、Agent 安装与代理、可选项目导入与移动端配对），已有用户自动跳过并可从 **设置 → 通用** 随时重开；重构设置弹窗与外观页，采用无边框色阶侧边栏与 `/`、`Cmd/Ctrl+F` 搜索快捷键，去框化设置卡片与关于页品牌展示，将更新开关与联系入口移至关于页，并以“快速连接”为主线重做 **外部控制** 页面；新增侧边栏文件夹与会话组归档及完整 **归档中心**；新增 **Agent 会话标题自动更新** 及设置开关。
- **36 套成对明暗主题与视觉打磨：** 内置主题由 20 套扩充至 **36 套**（18 浅色 + 18 深色），补全 Solarized Dark、GitHub Dark、One Dark、Tokyo Night Day、Nord Light、Dracula Light 6 套缺口，并新增 **Flexoki**、**Monokai Pro**、**Night Owl**、**Oxocarbon**、**Vesper** 5 组热门成对色系；将主题色板收拢为紧凑两行布局，并将描边按钮统一迁移为无边框实心样式。
- **Windows 体验、电脑控制与订阅配额修复：** 消除 Windows 桌面端、运行时及 Agent 子进程启动时的 CMD 黑框闪烁；修复 DeepSeek Harness 运行时在 Windows 下无需符号链接即可物化；将阻塞式 Provider 探测移出主线程并简化 Windows 逐字路径处理；增强 Windows 电脑控制 `list_apps` 窗口信息与多实例应用识别，修复 Windows 辅助进程看门狗、探测队列饥饿、误触发取消暂停与 MCP 端口抖动；订阅配额查询优先使用 Vibex 托管的 Antigravity ACP 服务（支持企业 OAuth 凭证），仅在不可用时回退外部 `agy` CLI。
- **Relay、桌面端稳定性与安全修复：** 将 `room_ttl_ms` 调整为基于活跃心跳的空闲超时，彻底解决跨夜连接后 PC 房间被误清理的问题，清理过期/离线 Relay 节点并异步派发 Relay RPC；全屏遮罩激活时跳过挂载底层工作台、按滚动区域隔离固定滚动条键值、重启后保持已停止轮次状态、修复空队列暂停与立即发送时的自动继续条闪烁、补全手机/外部控制/IM 渠道多语言文案；修复 Dependabot（`minimatch`）与 CodeQL 安全告警（包含为 `crates/operator` 增加请求体大小上限）；并确保 Linux AppImage 中 `AppRun` 的 `0755` 可执行权限。

---

### ⬆️ 升级指南

**如何升级：** 直接使用 **0.1.14** 覆盖安装旧版本即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、Provider 配置、Skills、远程主机与草稿均完整保留。

**Linux、macOS 与 Android 用户注意事项：**

1. **Android 手机控制：** 如需让桌面端 Agent 通过虚拟屏操控手机，请将桌面端与 Android 客户端均升级至 **0.1.14**，并在移动端 **设置 → 手机控制** 中通过无线调试自配对或 Shizuku 启用。
2. **AUR / Nix 用户：** 继续通过系统包管理器更新即可（AUR `vibex-bin` 或 `github:vibex-ai/vibex` flake）。
3. **macOS 首次打开提示（未公证构建）：** 将 `Vibex.app` 拖入 `/Applications` 后，若系统提示“Apple 无法检查其是否包含恶意软件”，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中允许）即可正常打开。
