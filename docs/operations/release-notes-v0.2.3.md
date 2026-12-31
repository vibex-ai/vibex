# Vibex v0.2.3 Release Notes

## English

### 📌 Highlights

- **Bot Category Tabs & Mobile Linked Bots**: Switch between `All`, `Bots`, `Groups`, `Cloud`, and `Linked` right at the top of the Bot sidebar on Desktop and Mobile, and discover and chat directly with linked Bots on Mobile.
- **Richer Reply Cards**: Inline AI cards now render bold, italics, code, and clickable links across Desktop, Mobile, and TUI, with drag-to-select and a right-click menu on Desktop.
- **Cleaner Glass & Smoother Motion**: Crisper frosted menus and popovers, better wallpaper contrast in light and dark modes, smoother mouse-wheel scrolling, and seamless panel animations.
- **Faster & Lighter Overall**: Quicker, more responsive startup, lower idle resource usage, smaller Windows installers, and Chinese search support in the MCP Marketplace.

---

### 🚀 What's New & Fixed

- **Bot Space & Mobile:**
  - Added a top category pill bar (`All`, `Bots`, `Groups`, `Cloud`, `Linked`) to the Bot sidebar on Desktop and Mobile, hidden automatically when fewer than two categories are present.
  - Mobile now discovers online linked peer Bots with live avatars and supports direct 1-on-1 chat.
  - Preserved full peer Bot replies with Markdown formatting inside **Needs you** review cards.
  - Kept the Bot sidebar active when opening Config Center, Usage, Repo Hub, or Workflows, and improved Bot loading and compatibility when connecting to existing or older runtimes.
- **Reply Cards & Reading:**
  - Rendered inline formatting (bold, italics, code, strikethrough, and clickable links) inside AI reply cards across Desktop, Mobile, and TUI.
  - Added drag-to-select and a right-click menu (copy, quote, find, open link, enlarge) on Desktop reply cards, and fixed a CJK line-wrapping spacing issue in TUI.
- **Visual Polish & Usability:**
  - Made frosted menus, popovers, and title-bar window controls cleaner and easier to read over underlying text and wallpapers.
  - Added smoother mouse-wheel timeline scrolling and eliminated text jumping when opening or closing side panels.
  - Prevented text overlap in narrow runtime switcher popovers, standardized Repo Hub tab order, and added **Allow** / **Deny** approval actions with thumbnails to iOS notifications.
- **Search, Performance & Packaging:**
  - MCP Marketplace now supports searching in Simplified and Traditional Chinese, with clear notices when a query needs refinement.
  - Faster, more responsive app startup, lower background resource usage, smoother scrolling in Settings and Management views, and smaller Windows installers.

---

### ⬆️ Upgrading

Install **0.2.3** directly over your existing version. Desktop, Android, and iOS upgrade in place and preserve all sessions, workspaces, settings, Bots, and paired devices.

- **Recommended:** Upgrade Desktop, Server, and Mobile together so Mobile linked Bot chat and Chinese MCP search work end to end.
- **AUR / Nix:** Update via `vibex-bin` (AUR) or `github:vibex-ai/vibex` (Nix flake).
- **macOS first launch:** If macOS blocks the unsigned build, run `xattr -dr com.apple.quarantine /Applications/Vibex.app` once or allow it in **System Settings → Privacy & Security → Open Anyway**.

---

## 中文

### 📌 核心亮点

- **Bot 顶部分类切换与移动端互联私聊**：桌面端与移动端 Bot 侧边栏顶部均新增 `全部 / Bot / 群聊 / 云端 / 互联` 分类切换，移动端现可直接发现互联 Bot 并发起私聊。
- **更丰富的 AI 回复卡片**：桌面端、移动端与 TUI 的内嵌回复卡片现已统一支持粗体、斜体、行内代码与可点击链接，桌面端还支持划词选中与右键菜单。
- **更通透的磨砂视觉与丝滑动效**：提升磨砂菜单和弹层的清晰度，优化深浅壁纸层次与透明窗口按钮，新增更顺滑的鼠标滚轮滚动与侧栏收展动画。
- **整体更快更轻**：启动更迅速且不卡顿、后台更省资源、Windows 安装包进一步瘦身，MCP 市场新增中文搜索支持。

---

### 🚀 主要更新与修复

- **Bot Space 与移动端：**
  - 桌面端与移动端 Bot 侧边栏顶部新增横向分类胶囊栏（`全部 / Bot / 群聊 / 云端 / 互联`），分类少于两项时自动隐藏。
  - 移动端支持发现已连接的对端 Bot、查看动态头像，并新增专属私聊页面。
  - 完整保留对端 Bot 回复，并在 **Needs you** 审批卡片中以 Markdown 清晰呈现。
  - 从 Bot Space 打开配置中心、用量统计、Repo Hub 或工作流时保持 Bot 侧边栏不变，并优化连接已有或旧版运行环境时的加载稳定性与兼容性。
- **回复卡片与阅读体验：**
  - 桌面端、移动端与 TUI 的 AI 回复卡片统一支持粗体、斜体、代码、删除线与可点击链接。
  - 桌面端回复卡片支持划词选中及右键菜单（复制、引用、查找、打开链接、放大预览）；修复 TUI 中英文混排换行时多余空格的问题。
- **视觉打磨与交互体验：**
  - 优化磨砂菜单、弹层与悬浮纸片下标题栏窗口按钮的融合度与可读性，避免底层文字透字干扰，并调优深浅壁纸对比度。
  - 桌面端时间线新增更顺滑的鼠标滚轮滚动，收展侧边面板时对话内容平滑过渡、不再跳动。
  - 修复窄窗口下运行环境切换列表的文字重叠，统一 Repo Hub 标签顺序，并为 iOS 通知新增带图标的「允许 / 拒绝」审批快捷操作。
- **搜索、性能与安装包：**
  - MCP 市场支持简体/繁体中文搜索，并在搜索词需要调整时给出清晰提示。
  - 显著优化应用启动流畅度与日常操作响应速度，降低待机资源占用，提升设置与管理页面滚动体验，并进一步缩小 Windows 安装包体积。

---

### ⬆️ 升级指南

直接使用 **0.2.3** 覆盖安装即可，桌面端、Android 与 iOS 均支持原地升级，原有会话、工作区、配置、Bot 与远程设备都会完整保留。

- **建议同步升级：** 桌面端、Server 与移动端均升级至 0.2.3 后，移动端互联 Bot 私聊与中文 MCP 搜索体验更完整。
- **AUR / Nix 用户：** 照常通过 `vibex-bin`（AUR）或 `github:vibex-ai/vibex`（Nix flake）更新即可。
- **macOS 首次打开提示：** 如系统提示无法验证开发者，在终端执行一次 `xattr -dr com.apple.quarantine /Applications/Vibex.app`，或在 **系统设置 → 隐私与安全性 → 仍要打开** 中放行。
