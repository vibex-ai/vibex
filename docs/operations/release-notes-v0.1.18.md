# Vibex v0.1.18 Release Notes

## English

### 📌 Release Overview

**Vibex 0.1.18** is a focused hotfix release on top of **0.1.16** (superseding the cancelled `0.1.17` cut). It fixes the Windows UI repaint freeze introduced with `gpui-fast-windows 0.1.23` (#78), eliminates Linux CJK font weight jumpiness, preserves remote sidebar session ordering across reconnects, fixes a Desktop crash when switching UI language or undoing changes in **Settings**, and substantially improves **Vibex Bot** responsiveness with instant optimistic card actions and zero-subprocess Git branch detection (#77).

---

### 🚀 What's new & fixed

- **Windows UI repaint freeze fixed (#78):** added a Windows VSync frame-schedule adapter (`PENDING | DEFERRED` state machine matching upstream `longbridge/gpui-fast#268`) so a frame request fired while a window is hidden on startup, minimized, or DWM-cloaked never wedges `FrameRequest` and freezes rendering until minimize/restore.
- **Linux CJK fallback & font weight consistency:** unified Linux CJK fallback resolution around a single locale-preferred multi-weight family via fontconfig (falling back cleanly to bundled `WenQuanYi Micro Hei` when no single family covers both regular and bold) and added intermediate `medium`/`semibold` font queries so toggling weight no longer causes CJK size jumps or vertical bouncing.
- **Remote sidebar order persistence & parked mutations:** persisted user-defined remote session ordering across reconnects and allowed sidebar mutations to queue cleanly while a desktop runtime is parked.
- **Desktop Settings language switch crash fixed:** deferred Settings view refreshes when syncing locale changes so switching the interface language or undoing edits in **Settings** no longer triggers a re-entrant entity update panic.
- **Instant Bot card actions & rollback (#77):** clicking approve/deny, dismiss, accept suggestion, snooze, item status updates (`Done` / `Canceled`), or inbox state actions (`Read` / `Unread` / `Cleared`) in the Bot workspace now updates cards and Inspector open items immediately, suppresses in-flight bounce-backs with per-card task isolation, and rolls back cleanly if a close guard or backend call fails.
- **Immediate Bot avatar unblock & cleaner state transitions:** approving a permission request now clears the direct-chat Bot avatar's blocked state immediately without waiting for a full refresh cycle, keeps active home sessions in the working state during optimistic Needs-You downgrades, and guards expression updates against stale `NeedsYou` flashes.
- **Faster Bot status refresh & zero-subprocess Git branch reads (#77):** replaced heavyweight `git status` subprocesses during Bot managed-session collection with a fast, zero-subprocess `.git` / linked-worktree `HEAD` reader (`current_branch_fast`, including parent-directory traversal); coalesced concurrent Bot snapshot refreshes; offloaded synchronous Bot read queries via `spawn_blocking` in both local native and remote/headless runtimes; and parallelized independent snapshot and detail reads.

---

### ⬆️ Upgrading

**How to upgrade:** install **0.1.18** over the previous version. Desktop, Android, and iOS all upgrade in place while preserving your sessions, workspaces, Provider settings, Skills, remote hosts, and drafts.

**Notes for AUR, Nix & macOS users:**

1. **AUR / Nix users:** update through your package manager as usual (`vibex-bin` on AUR or `github:vibex-ai/vibex` flake).
2. **First launch on macOS (unsigned build):** if macOS reports that Apple cannot check Vibex for malicious software, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once after moving `Vibex.app` to `/Applications` (or allow it in **System Settings → Privacy & Security → Open Anyway**).

---

## 中文

### 📌 版本速览

**Vibex 0.1.18** 是基于 **0.1.16** 的热修复版本（替代已取消发布的 `0.1.17`）：重点修复 `gpui-fast-windows 0.1.23` 导致的 Windows 界面停止重绘卡死问题（#78），统一 Linux CJK 回退字体与字重阶梯，持久化远程侧边栏会话排序，修复桌面端在 **设置** 中切换界面语言或撤销更改时的崩溃，并大幅优化 **Vibex Bot** 的交互响应速度与零子进程 Git 分支读取（#77）。

---

### 🚀 更新与修复

- **修复 Windows 页面停止自动重绘卡死（#78）：** 在桌面端接入对齐上游 `longbridge/gpui-fast#268` 的 `PENDING | DEFERRED` 帧调度适配层，避免窗口启动隐藏态、最小化或 DWM cloak 期间触发的帧请求卡死 VSync 唤醒导致界面停止刷新、必须最小化再恢复才更新的问题。
- **Linux CJK 字体回退与字重一致性修复：** 通过 fontconfig 按 locale 统一解析同时具备常规与粗体字重的单一 CJK 字体族（若系统缺失则统一回退到内置 `WenQuanYi Micro Hei`），并补充 `medium` / `semibold` 中间字重加载，消除切换粗细时中文大小跳变与上下抖动。
- **远程侧边栏会话排序持久化：** 跨重连保留用户在远程侧边栏调整的会话顺序，并支持在桌面端暂泊状态下的侧边栏变更同步。
- **修复桌面端切换界面语言崩溃：** 将语言同步时的设置视图刷新改为延迟调度，彻底消除在 **设置** 中切换界面语言或撤销更改时因可重入更新引发的闪退。
- **Bot 卡片即时乐观更新与失败回滚（#77）：** 在 Bot 工作区点击权限审批/忽略、接受建议、稍后提醒、状态变更（完成 / 取消）或收件箱状态切换（已读 / 未读 / 清除）时，卡片与右侧检查器待办列表即刻响应更新，并在请求进行期间按卡片隔离抑制状态回弹；若关闭保护或后端请求失败则自动无损回滚。
- **Bot 头像即时解除阻塞与更平稳的状态过渡：** 批准权限请求后，私聊 Bot 头像立即离开阻塞状态而无需等待整轮刷新完成；乐观降级“等待处理”时保留运行中主会话的“工作中”状态，并屏蔽过期 `NeedsYou` 表情闪烁。
- **Bot 状态刷新提速与零子进程读取 Git 分支（#77）：** 将 Bot 托管会话收集中的重型 `git status` 子进程替换为零子进程 `.git` / linked worktree `HEAD` 读取（`current_branch_fast`，支持向上遍历父目录）；合并并发 Bot 快照刷新；在本地原生与远程/无头运行时中通过 `spawn_blocking` 卸载同步 Bot 只读查询，并并行化独立的快照与详情读取。

---

### ⬆️ 升级指南

**如何升级：** 直接使用 **0.1.18** 覆盖安装旧版本即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、Provider 配置、Skills、远程主机与草稿均完整保留。

**AUR、Nix 与 macOS 用户注意事项：**

1. **AUR / Nix 用户：** 继续通过系统包管理器更新即可（AUR `vibex-bin` 或 `github:vibex-ai/vibex` flake）。
2. **macOS 首次打开提示（未公证构建）：** 将 `Vibex.app` 拖入 `/Applications` 后，若系统提示“Apple 无法检查其是否包含恶意软件”，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中允许）即可正常打开。
