# Vibex v0.1.17 Release Notes

## English

### 📌 Release Overview

**Vibex 0.1.17** is a focused hotfix release on top of **0.1.16**. It fixes a Desktop crash when switching UI language or undoing changes in **Settings**, and substantially improves **Vibex Bot** responsiveness by adding instant optimistic updates for approval, suggestion, snooze, status, and inbox cards, immediate avatar unblock on approval, coalesced/parallelized Bot refreshes, and zero-subprocess Git branch detection (#77).

---

### 🚀 What's new & fixed

- **Desktop Settings language switch crash fixed:** deferred Settings view refreshes when syncing locale changes so switching the interface language or undoing edits in **Settings** no longer triggers a re-entrant entity update panic.
- **Instant Bot card actions & rollback (#77):** clicking approve/deny, dismiss, accept suggestion, snooze, item status updates (`Done` / `Canceled`), or inbox state actions (`Read` / `Unread` / `Cleared`) in the Bot workspace now updates cards and Inspector open items immediately, suppresses in-flight bounce-backs with per-card task isolation, and rolls back cleanly if a close guard or backend call fails.
- **Immediate Bot avatar unblock & cleaner state transitions:** approving a permission request now clears the direct-chat Bot avatar's blocked state immediately without waiting for a full refresh cycle, keeps active home sessions in the working state during optimistic Needs-You downgrades, and guards expression updates against stale `NeedsYou` flashes.
- **Faster Bot status refresh & zero-subprocess Git branch reads (#77):** replaced heavyweight `git status` subprocesses during Bot managed-session collection with a fast, zero-subprocess `.git` / linked-worktree `HEAD` reader (`current_branch_fast`, including parent-directory traversal); coalesced concurrent Bot snapshot refreshes; offloaded synchronous Bot read queries via `spawn_blocking` in both local native and remote/headless runtimes; and parallelized independent snapshot and detail reads.

---

### ⬆️ Upgrading

**How to upgrade:** install **0.1.17** over the previous version. Desktop, Android, and iOS all upgrade in place while preserving your sessions, workspaces, Provider settings, Skills, remote hosts, and drafts.

**Notes for AUR, Nix & macOS users:**

1. **AUR / Nix users:** update through your package manager as usual (`vibex-bin` on AUR or `github:vibex-ai/vibex` flake).
2. **First launch on macOS (unsigned build):** if macOS reports that Apple cannot check Vibex for malicious software, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once after moving `Vibex.app` to `/Applications` (or allow it in **System Settings → Privacy & Security → Open Anyway**).

---

## 中文

### 📌 版本速览

**Vibex 0.1.17** 是基于 **0.1.16** 的热修复版本：修复桌面端在 **设置** 中切换界面语言或撤销更改时触发崩溃的问题，并大幅优化 **Vibex Bot** 的交互响应速度——为权限审批、建议、稍后提醒、任务状态与收件箱操作带来即时乐观更新与失败回滚，修复审批后 Bot 头像解除阻塞延迟，并重构 Bot 状态刷新链路与零子进程 Git 分支读取（#77）。

---

### 🚀 更新与修复

- **修复桌面端切换界面语言崩溃：** 将语言同步时的设置视图刷新改为延迟调度，彻底消除在 **设置** 中切换界面语言或撤销更改时因可重入更新引发的闪退。
- **Bot 卡片即时乐观更新与失败回滚（#77）：** 在 Bot 工作区点击权限审批/忽略、接受建议、稍后提醒、状态变更（完成 / 取消）或收件箱状态切换（已读 / 未读 / 清除）时，卡片与右侧检查器待办列表即刻响应更新，并在请求进行期间按卡片隔离抑制状态回弹；若关闭保护或后端请求失败则自动无损回滚。
- **Bot 头像即时解除阻塞与更平稳的状态过渡：** 批准权限请求后，私聊 Bot 头像立即离开阻塞状态而无需等待整轮刷新完成；乐观降级“等待处理”时保留运行中主会话的“工作中”状态，并屏蔽过期 `NeedsYou` 表情闪烁。
- **Bot 状态刷新提速与零子进程读取 Git 分支（#77）：** 将 Bot 托管会话收集中的重型 `git status` 子进程替换为零子进程 `.git` / linked worktree `HEAD` 读取（`current_branch_fast`，支持向上遍历父目录）；合并并发 Bot 快照刷新；在本地原生与远程/无头运行时中通过 `spawn_blocking` 卸载同步 Bot 只读查询，并并行化独立的快照与详情读取。

---

### ⬆️ 升级指南

**如何升级：** 直接使用 **0.1.17** 覆盖安装旧版本即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、Provider 配置、Skills、远程主机与草稿均完整保留。

**AUR、Nix 与 macOS 用户注意事项：**

1. **AUR / Nix 用户：** 继续通过系统包管理器更新即可（AUR `vibex-bin` 或 `github:vibex-ai/vibex` flake）。
2. **macOS 首次打开提示（未公证构建）：** 将 `Vibex.app` 拖入 `/Applications` 后，若系统提示“Apple 无法检查其是否包含恶意软件”，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`（或在 **系统设置 → 隐私与安全性 → 仍要打开** 中允许）即可正常打开。
