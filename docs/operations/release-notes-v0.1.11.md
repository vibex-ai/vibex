# Vibex v0.1.11 Release Notes

## English

### 📌 Release Overview

**Vibex 0.1.11**: This release brings a newly adapted Antigravity integration with a smoother experience; comprehensively optimizes remote instances, multi-machine connectivity, and cross-instance session cloning; introduces a redesigned Usage dashboard with Agent subscription quota tracking and an interactive context map in the composer; adds native terminal sessions in the main view and sidebar filtering and sorting on mobile; and introduces Relay E2EE frame compression and anti-abuse quotas while hardening SSH, WSL, and remote connection stability across the board.

---

### 🚀 What's new

- **Usage dashboard, per-agent quotas, and interactive context map:** the Usage view is redesigned with cleaner charts and live per-agent subscription quota tracking via official CLI probes (including Antigravity through `agy`). Hovering the composer token indicator now opens a rich card with an interactive context map showing what occupies your context window.
- **Redesigned remote instance switcher and remote browser OAuth sign-in:** the remote instance indicator, switcher popover, and unified SSH edit dialog are refreshed for clearer multi-machine management. Signing into an Agent running on a remote machine now bridges the browser OAuth flow through your local desktop browser automatically.
- **Native terminal sessions and sidebar filtering on mobile:** terminal-based Agent sessions now render directly inside the mobile main session view instead of redirecting to the right rail (keeping workbench Files/Changes/Terminal tabs independent for user shells), with remote terminal restart support. The mobile sidebar also adds session filtering and sorting, faster local collapse, and smoother new-session handoff.
- **Compressed Relay traffic and anti-abuse controls:** Relay E2EE frames now negotiate raw-deflate plaintext compression (`plaintext_deflate_v1`), cutting wire payloads by 5×–8× while remaining fully compatible with 0.1.10 relays and clients. `vibex-relay-server` also adds configurable cumulative, daily, and weekly traffic quotas, token buckets, and an IP penalty box, alongside fixes for event-pump leaks on reconnect and Relay pairing transcript verification.
- **Turn-windowed timeline budgets and faster remote loading:** timeline pages now stay strictly inside their requested byte budget (with remote page cap tightened to 256 KiB), eliminating Relay queue drops and mobile open timeouts on huge tool-driven turns.
- **Viewed timeline images as collapsible preview cards:** images viewed during an Agent turn now render cleanly as collapsible preview cards right in the desktop timeline.
- **Antigravity and ACP resilience:** Antigravity command descriptions appear in the timeline, slash commands are available before session activation, turns wedged on orphaned background tasks settle cleanly, and swallowed execution errors are detected for auto-continue. ACP `session/new`, `session/fork`, and session restore automatically retry on transient network or TLS errors, and abandoned user-input cards are retired when a turn fails.
- **Deep SSH, WSL, and session-cloning hardening:** eliminated local/remote split-brain state, event spin-loops, and `DomainSyncEngine` pause wedges; fixed runtime home switching, gateway health readiness, SSH/WSL aliases/proxies/tunnels, and session cloning remote browse fallback with automatic target workspace creation.

---

### ⬆️ Upgrading

**How to upgrade:** install **0.1.11** over the previous version. Desktop, Android, and iOS all upgrade in place while preserving your sessions, workspaces, Provider settings, Skills, remote hosts, and drafts.

**Notes:**

1. **Relay compatibility:** E2EE plaintext compression is negotiated automatically — 0.1.11 clients still work seamlessly with 0.1.10 `vibex-relay-server` deployments, and upgrading both ends enables the 5×–8× payload reduction.
2. **Remote servers:** SSH-managed remote `vibex-server` hosts will prompt to upgrade when reconnecting so remote browser OAuth bridging and gateway health checks are available.
3. **Self-hosted Relay operators:** review the new optional cumulative, daily, and weekly traffic quota and anti-abuse environment variables in `deploy/relay/README.md` if you run a public or shared relay.

---

## 中文

### 📌 版本速览

**Vibex 0.1.11**：该版本带来全新适配后的 Antigravity，拥有了更好的使用体验；全面针对远程实例，多机互联与会话克隆流转功能进行了优化；引入全新的用量面板、支持了 Agent 订阅配额查询与输入框交互式上下文地图；移动端现支持主视图原生终端会话与侧栏筛选排序；同时引入了 Relay 端到端加密帧压缩与防滥用配额，全面加固了 SSH、WSL 与远程连接稳定性。

---

### 🚀 更新内容

- **全新用量面板、Agent 订阅配额与交互式上下文地图：** 重构了 Usage 用量视图与图表布局，并通过官方 CLI 探针（含 Antigravity 的 `agy` CLI）实时展示各 Agent 的订阅配额。悬停输入框 Token 指示器即可展开丰富的卡片与交互式上下文地图，直观查看上下文窗口占用构成。
- **远程实例切换体验升级与远程浏览器 OAuth 桥接：** 全新设计了远程实例状态指示器、切换浮层及统一的 SSH 编辑对话框。在远程机器上登录 Agent 账号时，现在会自动将 OAuth 认证流程桥接到本地桌面浏览器中完成。
- **移动端主视图原生终端会话与侧栏筛选排序：** 终端类 Agent 会话现直接渲染在手机端主会话视图中，不再跳往右侧栏（工作台的文件/变更/终端标签页保持独立供用户 Shell 使用），并支持远程终端重启。侧栏新增会话筛选与排序，同时优化了本地折叠性能与新建会话衔接体验。
- **Relay 加密帧压缩与防滥用治理：** Relay 端到端加密帧新增可协商的 raw-deflate 明文压缩（`plaintext_deflate_v1`），在完全兼容 0.1.10 中继与客户端的前提下将传输体积压缩 5–8 倍。`vibex-relay-server` 同时新增可配置的累计/按日/按周流量配额、令牌桶与 IP 惩罚箱，并修复了重连时的事件泵泄漏与 Relay 配对权限上下文校验问题。
- **时间线分页字节预算严格收敛：** 远程时间线分页现严格受控于字节预算（默认上限收紧至 256 KiB），彻底消除超大工具轮次触发 Relay 队列丢帧与移动端打开超时的问题。
- **时间线图片可折叠预览卡片：** Agent 轮次中查看的图片现在会以更整洁的可折叠预览卡片呈现在桌面端时间线中。
- **Antigravity 与 ACP 容错增强：** 时间线现展示 Antigravity 命令描述、会话激活前即可使用斜杠命令、孤立后台任务导致的卡死轮次可正常收敛，并可识别被吞掉的执行错误以配合自动继续。ACP 在 `session/new`、`session/fork` 与会话恢复遇到临时网络/TLS 错误时自动重试，失败轮次遗留的用户输入卡片也会被自动清理。
- **SSH、WSL 与跨实例克隆深度加固：** 消除本地/远程脑裂状态、事件空转与 `DomainSyncEngine` 暂停卡死；修复运行时目录切换、网关健康就绪检测、SSH/WSL 别名/代理/隧道问题，并为跨实例会话克隆补齐远程目录浏览回退与目标工作区自动创建。

---

### ⬆️ 升级指南

**如何升级：** 直接用 **0.1.11** 覆盖安装旧版本即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、Provider 配置、Skills、远程主机与草稿均完整保留。

**注意事项：**

1. **Relay 兼容性：** E2EE 帧压缩采用能力协商机制，0.1.11 客户端可无缝兼容 0.1.10 的 `vibex-relay-server`，两端同时升级即可享受 5–8 倍传输压缩效果。
2. **远程服务端：** 通过 SSH 管理的远程 `vibex-server` 会在重新连接时提示升级，升级后即可启用远程浏览器 OAuth 桥接与新版网关健康检查。
3. **自建 Relay 运维：** 若您运维公开或共享 Relay 实例，可参考 `deploy/relay/README.md` 按需启用累计/每日/每周流量配额与防滥用限流配置。
