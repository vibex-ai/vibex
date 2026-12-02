# Vibex v0.1.13 Release Notes

## English

### 📌 Release Overview

**Vibex 0.1.13** introduces **External Control (Operator Access)**, letting external Agents, orchestrators, CI pipelines, and MCP clients drive a running Vibex runtime safely through a unified, fully audited 58-tool surface — enabling AI to control AI; adds **native terminal sessions** and **Agent subscription quota queries** on remote instances; significantly hardens **mobile and Relay connection recovery** across Wi-Fi, cellular, and proxy transitions; improves **Linux external package manager (AUR / Nix)** update detection and external upgrade reconciliation; and includes Agent, desktop, and security fixes.

---

### 🚀 What's new & fixed

- **External Control (Native Operator Access):** added a native, opt-in Operator Access layer across `DesktopRuntime`, `vibex-server operator` CLI, HTTP JSON API, Streamable HTTP MCP, MCP stdio, and a redesigned **Settings → External Control** UI. Disabled by default (`127.0.0.1:8766`), it provides 58 unified tools (sessions, sidebar folders/pinning, workspace file/path operations, Git, runtime selection, team delegation, approvals, automations, scheduled tasks, and timeline attachment reads), 17 fine-grained scopes with 4 presets (`observer`, `operator`, `approver`, `admin`), SHA-256 hashed tokens with on-demand viewable secrets, token rotation grace windows, instant revocation, workspace/agent allowlists, non-loopback `publicMode` + `allowedHosts` guards, durable audit logs, and fail-fast checks on failed runtimes.
- **Remote instance native terminals & subscription quotas:** connected remote Vibex instances now support creating native terminal sessions directly from the desktop client, as well as querying Agent subscription quotas (`GetSubscriptionQuota` / `ListSubscriptionQuotas`) with clean state resets when switching authorities.
- **Mobile & Relay connection resilience:** fixed stalls and ghost sessions after Wi-Fi/cellular handoffs and proxy switches by using a fresh ephemeral `RelayPeerId` per connection attempt, enabling same-peer takeover and idle half-open socket eviction in `vibex-relay-server`, gating server WebSocket Ping probes on the `ws_ping_v1` capability for backward compatibility with older mobile apps, bounding socket writes, waking the mobile connection loop immediately on resume/retry, and rebuilding the mobile session service when re-pairing rotates credentials.
- **Linux external package manager & auto-update reconciliation:** `vibex-app-update` now recognizes Arch/AUR (`pacman`), Nix, and Flatpak installations as externally managed packages instead of falling back to RPM or staging incompatible installers; when the installed binary is replaced externally on disk (e.g., via AUR, `apt`, or `dnf`), Vibex transitions cleanly to restart-required state and prunes stale update downloads on startup.
- **Agent, desktop & security fixes:** disabled Antigravity's `run_workflow` tool in `agent-acp` to prevent unintended workspace skill creation; gated `TimelineScrollTrace` behind `debug_assertions` in release builds; refined Settings highlight styling; and resolved open Dependabot and CodeQL alerts (including pinning transitive `cross-spawn` to `7.1.2`).

---

### ⬆️ Upgrading

**How to upgrade:** install **0.1.13** over the previous version. Desktop, Android, and iOS all upgrade in place while preserving your sessions, workspaces, Provider settings, Skills, remote hosts, and drafts.

**Notes for Linux & macOS users:**

1. **AUR / Nix users:** update through your package manager as usual (`vibex-bin` on AUR or `github:vibex-ai/vibex` flake). Starting with **0.1.13**, Vibex recognizes externally managed installs automatically and will no longer attempt to download standalone installers over them.
2. **First launch on macOS (unsigned build):** if macOS reports that Apple cannot check Vibex for malicious software, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once after moving `Vibex.app` to `/Applications` (or allow it in **System Settings → Privacy & Security → Open Anyway**).

---

## 中文

### 📌 版本速览

**Vibex 0.1.13** 带来 **外部控制（Operator Access）** 功能，让外部 Agent、外部编排器、CI 流水线与 MCP 客户端可以通过统一且带完整审计的 58 个工具安全操控运行中的 Vibex 运行时，你可以实现 AI 控制 AI 了；为远程实例补齐 **原生终端会话创建** 与 **Agent 订阅配额查询**；大幅强化 **移动端与 Relay 在 Wi-Fi / 蜂窝网络与代理切换后的断线重连能力**；完善 **Linux 外部包管理器（AUR / Nix）** 的更新识别与外部升级状态同步；并包含多项 Agent、桌面端细节与安全修复。

---

### 🚀 更新与修复

- **外部控制（原生 Operator Access）：** 在 `DesktopRuntime`、`vibex-server operator` CLI、HTTP JSON API、Streamable HTTP MCP、MCP stdio 及全新设计的 **设置 → 外部控制** 界面中完整支持原生 Operator 访问。默认关闭（仅监听 `127.0.0.1:8766`），提供 58 个统一工具（覆盖会话、侧边栏文件夹/置顶组织、工作区文件与目录操作、Git、运行时切换、团队委派、审批、自动化流程、定时任务及时间线附件读取）、17 项细粒度权限与 4 套预设（`observer` / `operator` / `approver` / `admin`）、SHA-256 哈希令牌与按需查看密钥、轮换宽限期、即时吊销、工作区/Agent 白名单、非回环地址 `publicMode` + `allowedHosts` 护栏、持久化审计日志，以及运行时失败时的快速失败提示。
- **远程实例原生终端与订阅配额：** 桌面端现支持在已连接的远程 Vibex 实例上直接创建原生终端会话，并支持查询远程实例上的 Agent 订阅配额，切换控制端时自动清理旧配额缓存。
- **移动端与 Relay 重连稳定性：** 彻底治理切换 Wi-Fi / 蜂窝网络与代理后出现的半开连接和幽灵会话问题——每次重连生成新的临时 `RelayPeerId`、`vibex-relay-server` 支持同端接管并驱逐空闲半开连接、基于 `ws_ping_v1` 能力按需开启服务端 WebSocket Ping（兼容旧版移动端）、为 Socket 写入增加超时边界、移动端恢复前台与点击重试时立即唤醒连接循环，并修复重新配对轮换凭证后未重建会话服务的问题。
- **Linux 外部包管理器与更新状态同步：** 自动更新现准确识别 Arch/AUR（`pacman`）、Nix 与 Flatpak 等外部包管理器安装方式，不再将未知 Linux 安装误判为 RPM 或下载不匹配的独立安装包；当运行中的二进制文件已被外部包管理器（如 AUR、`apt`、`dnf`）替换升级时，自动转为待重启状态并在启动时清理过期的更新下载缓存。
- **Agent、桌面端与安全修复：** 在 `agent-acp` 中禁用 Antigravity 的 `run_workflow` 工具以避免意外在工作区创建 Skill；将 `TimelineScrollTrace` 限制在 `debug_assertions` 调试构建中；优化设置项定位高亮样式；并修复多项 Dependabot 与 CodeQL 安全告警（包含将传递依赖 `cross-spawn` 固定至 `7.1.2`）。

---

### ⬆️ 升级指南

**如何升级：** 直接使用 **0.1.13** 覆盖安装旧版本即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、Provider 配置、Skills、远程主机与草稿均完整保留。

**Linux 与 macOS 用户注意事项：**

1. **AUR / Nix 用户：** 继续通过系统包管理器更新即可（AUR `vibex-bin` 或 `github:vibex-ai/vibex` flake）。自 **0.1.13** 起，Vibex 会自动识别外部包管理器安装方式，不再尝试通过内置更新器覆盖安装。
2. **macOS 首次打开提示（未公证构建）：** 将 `Vibex.app` 拖入 `/Applications` 后，若系统提示“Apple 无法检查其是否包含恶意软件”，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中允许）即可正常打开。
