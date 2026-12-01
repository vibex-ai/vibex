# Vibex v0.1.12 Release Notes

## English

### 📌 Release Overview

**Vibex 0.1.12** is a focused stability and macOS experience release. It fixes the QuartzCore crash when resizing the desktop window on macOS 14+ by upgrading to GPUI Kit `0.12.0` / `gpui-fast 0.1.20`; resolves the compounding causes behind macOS Agent native credential scanning failures and `acp_request_timeout` errors (Rosetta 2 architecture detection, macOS `.app` GUI `PATH` resolution, cancellation-safe ACP probe cleanup, and cold-start probe timeout headroom); guards Linux retained prepaint invalidation; and adds configurable monthly traffic reset days to `vibex-relay-server`.

---

### 🚀 What's new & fixed

- **macOS 14+ window resize crash fixed:** upgraded GPUI Kit to `0.12.0` and `gpui-fast` to `0.1.20` (with Rust `1.100.0`), replacing `CAMetalDisplayLink` with `CADisplayLink` on macOS 14+ to eliminate `EXC_BAD_ACCESS` crashes in `CA::Display::DisplayLink::align_phase_locked()` when resizing the desktop window.
- **Apple Silicon Rosetta 2 host-architecture detection:** both in-app auto-update (`vibex-app-update`) and managed Agent / Node.js / `uv` / Kiro installers now detect `sysctl.proc_translated` when running an `x86_64` macOS build under Rosetta 2, offering native `arm64` updates and downloading `darwin-aarch64` binaries instead of `x86_64` packages.
- **macOS GUI `PATH` & bare command resolution for ACP Agents:** launching ACP Agents from the macOS `.app` bundle now resolves bare commands (such as `npx`) through the same discovery path used by Config Center, adds `~/.bun/bin` to discovery, and augments the child process `PATH` with the resolved binary's directory and standard macOS tool paths (`/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`, `~/.bun/bin`) so `#!/usr/bin/env node` and CLI adapters start reliably.
- **Cancellation-safe ACP probe cleanup & cold-start headroom:** short-lived auth and runtime capability probes are now protected by `AcpProcessShutdownGuard` so switching Agents or cancelling a scan immediately terminates and reaps the child process group instead of leaking orphaned background processes, and the production ACP probe timeout is raised from 20 s to 45 s for cold-start adapters.
- **Linux desktop & UI polish:** guarded Linux `gpui-fast` retained prepaint invalidation on AT-SPI deactivation and font additions, and hid the session-group title bar heading when navigating to non-session pages.
- **Relay Server monthly quota reset day:** `vibex-relay-server` now supports configuring the day of month on which monthly traffic quotas reset.

---

### ⬆️ Upgrading

**How to upgrade:** install **0.1.12** over the previous version. Desktop, Android, and iOS all upgrade in place while preserving your sessions, workspaces, Provider settings, Skills, remote hosts, and drafts.

**Notes for macOS users:**

1. **Apple Silicon (`arm64`) migration:** if you previously installed the Intel (`x86_64`) package on an Apple Silicon Mac, updating to **0.1.12** now targets `macos-arm64` automatically. After upgrading, reinstall any previously managed `claude` or `antigravity` ACP adapter from Config Center if it was downloaded under Rosetta 2.
2. **First launch on macOS (unsigned build):** if macOS reports that Apple cannot check Vibex for malicious software, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once after moving `Vibex.app` to `/Applications` (or allow it in **System Settings → Privacy & Security → Open Anyway**).

---

## 中文

### 📌 版本速览

**Vibex 0.1.12** 是一个聚焦稳定性与 macOS 桌面端体验的修复版本：升级 GPUI Kit `0.12.0` 与 `gpui-fast 0.1.20` 彻底修复 macOS 14+ 调整窗口大小时触发 QuartzCore 闪退的问题；根治 macOS 配置中心扫描 Agent 原生凭证失败与 `acp_request_timeout` 超时的多项叠加原因（Rosetta 2 宿主机架构识别、`.app` 图形启动极简 `PATH` 解析、探测任务取消时的子进程组回收及冷启动超时余量）；补齐 Linux 端 GPUI 保留预绘保护；并为 `vibex-relay-server` 新增可配置的月度流量重置日。

---

### 🚀 更新与修复

- **修复 macOS 14+ 调整窗口大小闪退：** 将 GPUI Kit 升级至 `0.12.0`、`gpui-fast` 升级至 `0.1.20`（同步升级 Rust 工具链至 `1.100.0`），在 macOS 14+ 上由 `CADisplayLink` 替代 `CAMetalDisplayLink`，消除拖拽缩放桌面窗口时在 `CA::Display::DisplayLink::align_phase_locked()` 中触发的 `EXC_BAD_ACCESS` 闪退。
- **修复 Apple Silicon 下 Rosetta 2 架构识别：** 应用内自动更新与托管 Agent / Node.js / `uv` / Kiro 安装器现通过 `sysctl.proc_translated` 识别 Rosetta 2 转译环境，即使当前运行的是旧版 `x86_64` 包也会自动获取原生 `arm64` 更新并安装 `darwin-aarch64` 托管二进制。
- **修复 macOS `.app` 图形启动的极简 `PATH` 问题：** ACP 进程启动现与配置中心发现逻辑对齐，自动解析裸命令（如 `npx`）、新增 `~/.bun/bin` 发现路径，并将可执行文件所在目录及 macOS 常见工具目录（`/opt/homebrew/bin`、`/usr/local/bin`、`~/.local/bin`、`~/.bun/bin`）补齐到子进程 `PATH`，避免 `acp_spawn_failed` 与脚本找不到解释器。
- **修复探测任务取消泄漏孤儿进程并放宽冷启动超时：** 为所有短生命周期认证与能力探测引入取消安全的 `AcpProcessShutdownGuard`，切换 Agent 或取消扫描时立即终止并回收子进程组，防止卡死进程持续占用 CPU 拖垮其他 Agent 探测；同时将生产环境 ACP 探测超时由 20 秒放宽至 45 秒。
- **Linux 桌面端与界面细节修复：** 为 Linux 端 `gpui-fast` 补齐 AT-SPI 停用与字体加载时的保留预绘失效保护，并在非会话页面隐藏会话组标题栏标题。
- **Relay 服务端月度流量重置日配置：** `vibex-relay-server` 现支持自定义每月流量配额的重置日期。

---

### ⬆️ 升级指南

**如何升级：** 直接使用 **0.1.12** 覆盖安装旧版本即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、Provider 配置、Skills、远程主机与草稿均完整保留。

**macOS 用户注意事项：**

1. **Apple Silicon（`arm64`）切换：** 若您此前在 Apple Silicon Mac 上误装了 Intel（`x86_64`）版本，升级到 **0.1.12** 后将自动切换至原生 `macos-arm64` 包；此前在 Rosetta 2 下安装过的托管 `claude` / `antigravity` 适配器建议在配置中心重装一次以换回原生 `arm64` 二进制。
2. **首次打开提示（未公证构建）：** 将 `Vibex.app` 拖入 `/Applications` 后，若系统提示“Apple 无法检查其是否包含恶意软件”，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中允许）即可正常打开。
