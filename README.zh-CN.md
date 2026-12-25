<h1 align="center">
  <a href="https://vibex-ai.dev/"><img src="logo-wordmark-white.svg" alt="Vibex" width="168" valign="middle" /></a>
</h1>

<p align="center">
  <a href="https://github.com/vibex-ai/vibex"><img src="https://img.shields.io/github/stars/vibex-ai/vibex?style=flat&logo=github" alt="GitHub stars" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--or--later-blue?style=flat" alt="许可证: AGPL-3.0 或更高版本" /></a>
  <img src="https://img.shields.io/badge/Rust-1.100.0-black?style=flat&logo=rust&logoColor=white" alt="Rust 1.100.0" />
  <img src="https://img.shields.io/badge/UI-GPUI-2563eb?style=flat" alt="GPUI" />
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux%20%7C%20iOS%20%7C%20Android-4493F8?style=flat" alt="支持平台: macOS、Windows、Linux、iOS 和 Android" />
  <img src="https://img.shields.io/badge/status-0.2.0-22c55e?style=flat" alt="发布状态: 0.2.0" />
  <a href="https://deepwiki.com/vibex-ai/vibex"><img src="docs/assets/badges/ask-deepwiki.svg" alt="在 DeepWiki 对 Vibex 提问" /></a>
</p>

<p align="center">
  <a href="README.md">English</a> &nbsp;|&nbsp;
  <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <strong>你的 Agent，你的工作区，你来掌控——从提示词到提交，从桌面到终端再到手机。</strong><br />
  面向 Agent 驱动软件开发的原生、本地优先 AI 编程工作台，建立在 Agent Client Protocol 之上。
</p>

<p align="center">
  <a href="https://vibex-ai.dev/">网站</a> &nbsp;&bull;&nbsp;
  <a href="https://vibex-ai.dev/docs">文档</a> &nbsp;&bull;&nbsp;
  <a href="#快速开始">快速开始</a> &nbsp;&bull;&nbsp;
  <a href="#功能">功能</a> &nbsp;&bull;&nbsp;
  <a href="#支持的-agent">支持的 Agent</a> &nbsp;&bull;&nbsp;
  <a href="#产品形态">产品形态</a> &nbsp;&bull;&nbsp;
  <a href="#开发">开发</a>
</p>

<p align="center">
  <img src="docs/assets/showcase/cover-zh.webp" alt="Vibex 桌面工作台：Agent 会话、编辑器、终端、内嵌浏览器与配对移动端" width="960" />
</p>

Vibex 将 Agent 会话、源代码、Git、终端、内嵌浏览器、电脑操作和供应商配置整合到一个专注的工作台中。桌面运行时统一管理 Agent 进程、会话历史、工作区文件、Git、PTY、供应商和权限。原生移动端和终端客户端可以远程监控并操控相同的会话，可选的自托管 Relay 只承载加密帧。

运行 Vibex 无需任何由 Vibex 托管的工作区。你的代码仓库、凭据和持久化会话状态都会保留在你选择的设备上。

## 功能

<table>
<tr>
<td width="50%" valign="middle">

### 所有 Agent，一个工作台

并排运行 Claude Code、Codex、ZCode、OpenCode，以及任何兼容 ACP 的 Agent。Vibex 负责安装、升级、登录和按 Agent 隔离运行时，再把所有会话收进同一条时间线。你可以在 Vibex 中自由使用 GUI 或 TUI 模式创建 Agent 会话。 

[文档 →](https://vibex-ai.dev/docs/agents-and-providers)

</td>
<td width="50%">
  <img src="docs/assets/features/agents-home-zh.webp" alt="Vibex 首页：Agent 选择器、项目与最近会话" width="100%" /><br />
  <img src="docs/assets/features/agents-config-zh.webp" alt="配置中心列出已安装 Agent 的运行时与登录状态" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Agent 团队与目标

主 Agent 可以自主将任务委派给子 Agent，或在你的引导下在必要时刻委派指定的子 Agent。Vibex 中支持的所有类型的 Agent Harness 都是可选对象，实现跨 Agent 委派。

[文档 →](https://vibex-ai.dev/docs/sessions)

</td>
<td width="50%">
  <img src="docs/assets/features/agent-teams-zh.webp" alt="Task Team 会话：子 Agent、工具调用与并行 worktree 面板" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 手机，同一个会话

将 Android 或 iOS 客户端（未上架商店）与桌面或远程实例配对。查看同一条时间线、处理审批与提问、发送后续消息、浏览文件和差异，并使用终端——随时随地 Vibe coding。

[文档 →](https://vibex-ai.dev/docs/remote-mobile)

</td>
<td width="50%">
  <img src="docs/assets/features/mobile-pair-zh.webp" alt="Android 客户端配对界面：支持扫码、查找和链接连接桌面端" width="32%" /> <img src="docs/assets/features/mobile-sessions-zh.webp" alt="Android 客户端列出项目与跨 Agent 的桌面会话列表" width="32%" /> <img src="docs/assets/features/mobile-session-zh.webp" alt="Android 客户端渲染会话时间线，含 Markdown 表格、计划进度与输入框" width="32%" /><br />
  <img src="docs/assets/features/mobile-files-zh.webp" alt="Android 客户端浏览工作区文件与 Git 状态标记" width="32%" /> <img src="docs/assets/features/mobile-changes-zh.webp" alt="Android 客户端查看 Git 变更、暂存文件并提交" width="32%" /> <img src="docs/assets/features/mobile-session-terminal-zh.webp" alt="Android 客户端运行 Claude Code 终端会话与移动端快捷键栏" width="32%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 并行 Worktree 与 Git 审查

每一个会话都能拥有自己的 Worktree，并发 Agent 开发时互不影响，Vibex 同时提供常用的 变更 与 提交 管理功能，可以清晰明了的看见实时的 Agent 变更。

[文档 →](https://vibex-ai.dev/docs/git)

</td>
<td width="50%">
  <img src="docs/assets/features/git-review-zh.webp" alt="编辑器与 Git 审查并排：提交差异、变更与提交列表" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 共享供应商与本地网关

模型供应商只需配置一次，就能供多个 Agent 使用。路由组能同时配置多个模型供应商，并在供应商或模型之间故障转移，在 OpenAI Chat、OpenAI Responses、Anthropic Messages 与 Gemini 之间转换协议，实现只支持自有协议的 Agent 也能同时接入其他协议的模型。

[文档 →](https://vibex-ai.dev/docs/providers-and-gateway)

</td>
<td width="50%">
  <img src="docs/assets/features/providers-zh.webp" alt="新建供应商：厂商、中转、本地与自定义预设" width="100%" /><br />
  <img src="docs/assets/features/gateway-zh.webp" alt="Vibex Gateway 路由图与仅含 token 的请求台账" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 终端、浏览器与电脑操作

Vibex 中的编辑器中可以同时打开文件，终端，浏览器进行阅读与编辑，Agent 也可以操作 Vibex 中的浏览器浏览网页，同时也支持通过电脑操作控制电脑——你可以从专用面板观看、批准并随时停止。

[文档 →](https://vibex-ai.dev/docs/browser)

</td>
<td width="50%">
  <img src="docs/assets/features/terminal-browser-zh.webp" alt="编辑器、内嵌浏览器与原生终端共用一个 Vibex 窗口" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Vibex TUI

把整个工作台装进终端：会话、流式 Markdown、审批、队列、设置与配对。它随每个桌面安装包一起发布，支持 SSH 和 tmux，也能附着到本机正在运行的桌面运行时。

[文档 →](https://vibex-ai.dev/docs/tui)

</td>
<td width="50%">
  <img src="docs/assets/features/tui-welcome-zh.webp" alt="Vibex TUI 欢迎界面：Agent、工作区与会话列表" width="100%" /><br />
  <img src="docs/assets/features/tui-session-zh.webp" alt="Vibex TUI 渲染已完成的会话，含 Markdown 表格与工具结果" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 远程实例与多机互联

在一个工作台里连接多台开发机：通过 SSH 自动部署并驱动 Linux 或 macOS 主机、接入本机 WSL2，或通过配对链接、HTTPS、Tailnet 与自托管 Relay 连接另一台桌面端或 `vibex-server`。从标题栏即可在本地与多个远程实例之间随时切换，并支持跨实例克隆会话——桌面端、手机和 TUI 始终是客户端，由对应机器上的运行时服务一切。

[文档 →](https://vibex-ai.dev/docs/ssh-runtime)

</td>
<td width="50%">
  <img src="docs/assets/features/remote-runtime-zh.webp" alt="远程实例设置：通过 SSH 或 WSL 添加运行时" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 市场、上下文与预览

从应用内市场安装 MCP 服务器和 Skill，编写可复用 Prompt，并按 Agent 限定每项资源。在工作台里阅读 Markdown、PDF、Office 文档和图片，支持分栏、全屏预览，以及属于你的工作台背景。

[文档 →](https://vibex-ai.dev/docs/mcp-and-skills)

</td>
<td width="50%">
  <img src="docs/assets/features/mcp-market-zh.webp" alt="MCP 市场列出注册表服务器与安装入口，旁边是配置中心" width="100%" />
</td>
</tr>
</table>

**另外还内置了：**

- **[会话克隆](https://vibex-ai.dev/docs/sessions)** —— 支持将单个会话、批量会话、会话组、文件夹或整个项目跨实例克隆到目标机器，完整保留会话历史与原生上下文（复用 Prompt 缓存），并可按需同步缺失的供应商与模型配置。
- **[全局搜索与命令面板](https://vibex-ai.dev/docs/reference/shortcuts#搜索入口一览)** —— 一次搜索会话、设置和快捷操作。
- **[用量统计](https://vibex-ai.dev/docs/usage)** —— 按 Agent、项目、供应商、模型和时间范围查看 token 与成本。
- **[通知与未读状态](https://vibex-ai.dev/docs/sessions#通知与未读)** —— Agent 完成、失败或需要输入时及时知道。
- **[会话归档](https://vibex-ai.dev/docs/sessions)** —— 把完成的工作移出侧栏，同时保留完整时间线。
- **[自动更新](https://vibex-ai.dev/docs/install#升级)** —— 默认开启，更新清单经过签名校验。
- **[主题与工作台背景](https://vibex-ai.dev/docs/settings#外观)** —— 二十套内置主题、自定义 JSON 主题，以及静态或动态背景。
- **还有更多，每周都在发布** —— [更新日志](https://github.com/vibex-ai/vibex/releases)。

---

## 支持的 Agent

Vibex 使用 [Agent Client Protocol](https://agentclientprotocol.com/)（ACP）作为在线 Agent 传输协议。Agent 的身份和能力与连接它所使用的协议彼此分离。Vibex 开箱即用内置与收录了 **60 个 Agent**，同时兼容 **任何 ACP Agent**——只要说 ACP，就能在 Vibex 中运行。其中 **53 个 Agent** 支持在 Vibex 中直接使用原生终端 CLI 模式，**23 个**支持离线本地历史会话导入，**27 个**支持原生账号或订阅额度状态探测。

<div align="center">
  <table>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.anthropic.com/en/docs/claude-code">
          <img src="docs/assets/agents/claude.svg" alt="Claude Code logo" width="28" /><br />
          <sub><b>Claude Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/openai/codex">
          <img src="docs/assets/agents/codex.svg" alt="Codex logo" width="28" /><br />
          <sub><b>Codex</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://z.ai">
          <img src="docs/assets/agents/zcode.svg" alt="ZCode logo" width="28" /><br />
          <sub><b>ZCode</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://opencode.ai">
          <img src="docs/assets/agents/opencode.svg" alt="OpenCode logo" width="28" /><br />
          <sub><b>OpenCode</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://antigravity.google/docs/ide/extensions">
          <img src="docs/assets/agents/antigravity.svg" alt="Antigravity logo" width="28" /><br />
          <sub><b>Antigravity</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://cline.bot/cli">
          <img src="docs/assets/agents/cline.svg" alt="Cline logo" width="28" /><br />
          <sub><b>Cline</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://www.codebuddy.cn/cli/">
          <img src="docs/assets/agents/codebuddy-code.svg" alt="Codebuddy logo" width="28" /><br />
          <sub><b>Codebuddy</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.cursor.com/en/cli/overview">
          <img src="docs/assets/agents/cursor.svg" alt="Cursor logo" width="28" /><br />
          <sub><b>Cursor</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://geminicli.com">
          <img src="docs/assets/agents/gemini.svg" alt="Gemini CLI logo" width="28" /><br />
          <sub><b>Gemini CLI</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.github.com/en/copilot/concepts/agents/about-copilot-cli">
          <img src="docs/assets/agents/copilot.svg" alt="GitHub Copilot logo" width="28" /><br />
          <sub><b>GitHub Copilot</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://cli.devin.ai/docs">
          <img src="docs/assets/agents/devin.svg" alt="Devin logo" width="28" /><br />
          <sub><b>Devin</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.x.ai/build/overview">
          <img src="docs/assets/agents/grok.svg" alt="Grok Build logo" width="28" /><br />
          <sub><b>Grok Build</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://hermes-agent.nousresearch.com/docs/user-guide/features/acp">
          <img src="docs/assets/agents/hermes.svg" alt="Hermes logo" width="28" /><br />
          <sub><b>Hermes</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/MoonshotAI/kimi-cli">
          <img src="docs/assets/agents/kimi.svg" alt="Kimi Code logo" width="28" /><br />
          <sub><b>Kimi Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/svkozak/pi-acp">
          <img src="docs/assets/agents/pi.svg" alt="Pi logo" width="28" /><br />
          <sub><b>Pi</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/vibex-ai/deepseek-harness-acp">
          <img src="docs/assets/agents/deepseek-harness.svg" alt="DeepSeek Harness logo" width="28" /><br />
          <sub><b>DeepSeek Harness</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/QwenLM/qwen-code">
          <img src="docs/assets/agents/qwen-code.svg" alt="Qwen Code logo" width="28" /><br />
          <sub><b>Qwen Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://www.trae.ai">
          <img src="docs/assets/agents/trae.svg" alt="TRAE CLI logo" width="28" /><br />
          <sub><b>TRAE CLI</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/can1357/oh-my-pi">
          <img src="docs/assets/agents/omp.svg" alt="OMP logo" width="28" /><br />
          <sub><b>OMP</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/docker/cagent">
          <img src="docs/assets/agents/cagent.svg" alt="Docker Agent logo" width="28" /><br />
          <sub><b>Docker Agent</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://kilo.ai">
          <img src="docs/assets/agents/kilo.svg" alt="Kilo logo" width="28" /><br />
          <sub><b>Kilo</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://kiro.dev">
          <img src="docs/assets/agents/kiro.svg" alt="Kiro logo" width="28" /><br />
          <sub><b>Kiro</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://block.github.io/goose/">
          <img src="docs/assets/agents/goose.svg" alt="goose logo" width="28" /><br />
          <sub><b>goose</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://qoder.com">
          <img src="docs/assets/agents/qoder.svg" alt="Qoder logo" width="28" /><br />
          <sub><b>Qoder</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.qoder.cn/cli/installation">
          <img src="docs/assets/agents/qoder.svg" alt="Qoder CN logo" width="28" /><br />
          <sub><b>Qoder CN</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://factory.ai/product/cli">
          <img src="docs/assets/agents/factory-droid.svg" alt="Factory Droid logo" width="28" /><br />
          <sub><b>Factory Droid</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.gitlab.com/user/gitlab_duo_cli/use/#use-the-gitlab-duo-cli-in-an-acp-client">
          <img src="docs/assets/agents/gitlab-duo.svg" alt="GitLab Duo logo" width="28" /><br />
          <sub><b>GitLab Duo</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://junie.jetbrains.com/docs/junie-cli-acp.html">
          <img src="docs/assets/agents/junie.svg" alt="Junie logo" width="28" /><br />
          <sub><b>Junie</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/mistralai/mistral-vibe">
          <img src="docs/assets/agents/mistral-vibe.svg" alt="Mistral Vibe logo" width="28" /><br />
          <sub><b>Mistral Vibe</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.openhands.dev/openhands/usage/run-openhands/acp">
          <img src="docs/assets/agents/openhands.svg" alt="OpenHands logo" width="28" /><br />
          <sub><b>OpenHands</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://agent.minimax.io">
          <img src="docs/assets/agents/minimax-code.svg" alt="MiniMax Code logo" width="28" /><br />
          <sub><b>MiniMax Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://dev.meta.ai/docs/muse-code">
          <img src="docs/assets/agents/muse-code.svg" alt="Muse Code logo" width="28" /><br />
          <sub><b>Muse Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://bob.ibm.com/docs/shell/getting-started/install-and-setup">
          <img src="docs/assets/agents/bob.svg" alt="IBM Bob logo" width="28" /><br />
          <sub><b>IBM Bob</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.snowflake.com/en/user-guide/cortex-code/cortex-code-cli">
          <img src="docs/assets/agents/cortex-code.svg" alt="Cortex Code logo" width="28" /><br />
          <sub><b>Cortex Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/tao12345666333/amp-acp">
          <img src="docs/assets/agents/amp-acp.svg" alt="Amp logo" width="28" /><br />
          <sub><b>Amp</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://www.augmentcode.com/">
          <img src="docs/assets/agents/auggie.svg" alt="Augment CLI logo" width="28" /><br />
          <sub><b>Augment CLI</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.openclaw.ai/cli/acp">
          <img src="docs/assets/agents/openclaw.svg" alt="OpenClaw logo" width="28" /><br />
          <sub><b>OpenClaw</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://kimchi.dev">
          <img src="docs/assets/agents/kimchi.svg" alt="Kimchi logo" width="28" /><br />
          <sub><b>Kimchi</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.blackbox.ai/features/blackbox-cli/acp-integration">
          <img src="docs/assets/agents/blackbox.svg" alt="Blackbox AI logo" width="28" /><br />
          <sub><b>Blackbox AI</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://commandcode.ai/docs/acp">
          <img src="docs/assets/agents/command-code.svg" alt="Command Code logo" width="28" /><br />
          <sub><b>Command Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/phodal/auto-dev">
          <img src="docs/assets/agents/autodev.svg" alt="AutoDev logo" width="28" /><br />
          <sub><b>AutoDev</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/autohandai/code-cli/blob/main/docs/guides/ACP.md">
          <img src="docs/assets/agents/autohand.svg" alt="Autohand Code logo" width="28" /><br />
          <sub><b>Autohand Code</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/vinhnx/VTCode/blob/main/docs/guides/zed-acp.md">
          <img src="docs/assets/agents/vtcode.svg" alt="VT Code logo" width="28" /><br />
          <sub><b>VT Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://fast-agent.ai/acp/">
          <img src="docs/assets/agents/fast-agent.svg" alt="fast-agent logo" width="28" /><br />
          <sub><b>fast-agent</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.langchain.com/oss/javascript/deepagents/overview">
          <img src="docs/assets/agents/deepagents.svg" alt="DeepAgents logo" width="28" /><br />
          <sub><b>DeepAgents</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://docs.poolside.ai/cli/pool">
          <img src="docs/assets/agents/poolside.svg" alt="Poolside logo" width="28" /><br />
          <sub><b>Poolside</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://stakpak.dev/">
          <img src="docs/assets/agents/stakpak.svg" alt="Stakpak logo" width="28" /><br />
          <sub><b>Stakpak</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/stefandevo/glm-acp-agent">
          <img src="docs/assets/agents/glm-acp-agent.svg" alt="GLM Agent logo" width="28" /><br />
          <sub><b>GLM Agent</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://codewhale.net/">
          <img src="docs/assets/agents/codewhale.svg" alt="CodeWhale logo" width="28" /><br />
          <sub><b>CodeWhale</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://www.compassap.ai/portfolio/nova.html">
          <img src="docs/assets/agents/nova.svg" alt="Nova logo" width="28" /><br />
          <sub><b>Nova</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/getsigit/sigit">
          <img src="docs/assets/agents/sigit.svg" alt="siGit Code logo" width="28" /><br />
          <sub><b>siGit Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/jorgejhms/aider-acp">
          <img src="docs/assets/agents/aider.svg" alt="Aider logo" width="28" /><br />
          <sub><b>Aider</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/charmbracelet/crush">
          <img src="docs/assets/agents/crush.svg" alt="Crush logo" width="28" /><br />
          <sub><b>Crush</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://corust.ai/">
          <img src="docs/assets/agents/corust-agent.svg" alt="Corust Agent logo" width="28" /><br />
          <sub><b>Corust Agent</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://crow-ai.dev/">
          <img src="docs/assets/agents/crow-cli.svg" alt="crow-cli logo" width="28" /><br />
          <sub><b>crow-cli</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://dimcode.dev/docs/acp.html">
          <img src="docs/assets/agents/dimcode.svg" alt="DimCode logo" width="28" /><br />
          <sub><b>DimCode</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://dirac.run">
          <img src="docs/assets/agents/dirac.svg" alt="Dirac logo" width="28" /><br />
          <sub><b>Dirac</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://harnlang.com">
          <img src="docs/assets/agents/harn.svg" alt="Harn logo" width="28" /><br />
          <sub><b>Harn</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://github.com/femto/minion-code">
          <img src="docs/assets/agents/minion-code.svg" alt="Minion Code logo" width="28" /><br />
          <sub><b>Minion Code</b></sub>
        </a>
      </td>
      <td align="center" valign="middle" width="135" height="84">
        <a href="https://jcode.sh">
          <img src="docs/assets/agents/jcode.svg" alt="Jcode logo" width="28" /><br />
          <sub><b>Jcode</b></sub>
        </a>
      </td>
    </tr>
    <tr>
      <td colspan="6" align="center" valign="middle" height="72">
        <a href="https://agentclientprotocol.com">
          <img src="https://mintcdn.com/zed-685ed6d6/ZwvtxaoaZwBJrK5s/logo/dark.svg" alt="Agent Client Protocol logo" width="28" /><br />
          <sub><b>任意 ACP Agent</b></sub>
        </a>
      </td>
    </tr>
  </table>
</div>

内置预设包括 **Claude Code**、**Codex**、**ZCode** 和 **OpenCode**；ACP 目录额外收录了 **56 个 Agent**，覆盖主流大厂 CLI、开源多供应商 Agent 与社区桥接适配器——全面支持本地优先探测、托管安装/更新/卸载、模型供应商与网关路由组投影、原生终端 CLI 模式，并对高频 Agent 补齐了离线本地历史导入、账号/额度状态探测、事件归一化与 Steering 等 L3 深度适配。Vibex 会根据本机已安装的运行时、供应商配置和实时能力探测结果判断可用性。

你也可以注册任意兼容 ACP 的可执行程序，配置其命令、参数、环境变量和显示元数据。新增 Agent 无需修改 UI，也无需再实现一套厂商专用的会话协议。

---

## 产品形态

| 产品形态 | 作用 | 入口 |
| --- | --- | --- |
| **桌面端** | 完整的原生 GPUI 工作台，也是 Agent、工作区、文件、Git、PTY、浏览器、电脑操作、供应商、权限和持久化状态的权威 `DesktopRuntime`。 | 支持 Linux、macOS 和 Windows；[下载最新版本](https://github.com/vibex-ai/vibex/releases/latest)。 |
| **移动端** | 原生 GPUI iOS 和 Android 伴侣应用。将桌面会话模型渲染为 GUI 时间线，并发送类型化远程变更。 | 从 [Releases](https://github.com/vibex-ai/vibex/releases/latest) 获取 Android APK 和未签名 iOS 真机 IPA。 |
| **TUI** | 基于同一套运行时协议的字符网格客户端。随每个桌面安装包发布，也能附着到正在运行的桌面运行时。 | `vibex` / `vibex-tui`、`vibex connect` 或 `vibex-server tui`。 |
| **无头运行时** | `vibex-server`：没有窗口的同一套权威运行时，适合服务器或常开机器。 | `ghcr.io/vibex-ai/vibex-server` 或发布二进制。 |
| **Relay** | 可选的 Rust/Axum 加密 WebSocket 帧传输服务，不存储工作区、供应商、Agent 或应用数据。 | `apps/relay-server` 和 `deploy/relay`。 |

移动端不会启动本地 Agent，不拥有工作区文件系统，不修改本地 Git，也不会成为第二个 PTY 权威。TUI 同样只是客户端：它渲染运行时的投影并发送类型化变更。两者都不会成为第二个后端。

---

## 快速开始

### 安装桌面端

从 [GitHub Releases](https://github.com/vibex-ai/vibex/releases/latest) 下载与你平台匹配的安装包：

- **Linux：** x86_64 使用 `.deb`、`.rpm` 或 AppImage；aarch64 使用 `.deb` 或 `.rpm`。
- **macOS：** Apple 芯片或 Intel 使用 `.dmg`。
- **Windows：** x86_64 或 ARM64 使用 NSIS `.exe`。

Arch Linux 用户也可以直接从 AUR 安装：该包由正式版的 `.deb` 重新打包，并把 `vibex` 与 `vibex-tui` 命令放进 `PATH`。

```bash
yay -S vibex-bin     # 或：paru -S vibex-bin
```

Nix 用户使用官方 flake：它同样打包发布出来的 Linux 二进制，覆盖 `x86_64-linux` 与 `aarch64-linux`。

```bash
nix run github:vibex-ai/vibex
nix profile install github:vibex-ai/vibex#vibex
```

它还会安装 `.desktop` 文件与图标，因此 Vibex 会出现在应用菜单里。NixOS 与 home-manager 配置可以把该 flake 作为 input，并取用其中的 `packages.${system}.vibex`。

macOS 和 Windows 安装包目前没有代码签名，首次打开需要 Gatekeeper 或 SmartScreen 放行。具体步骤见[安装](https://vibex-ai.dev/docs/install)。

### 第一次会话

1. 打开 **配置中心 → Agent**，添加一个 Agent；如果 Vibex 提供托管运行时，就安装它。
2. 登录 Agent 自己的账号，或添加一套带 API Key 的模型供应商配置。
3. 打开一个项目目录，新建会话并发送任务。
4. 检查计划、工具调用和差异；权限请求到达时逐项批准或拒绝。

### 试试终端客户端

TUI 随桌面安装包一起发布，装完即可在终端里使用：

```bash
cd /path/to/your/project
vibex          # 或 vibex-tui，两个名字是同一个客户端
```

它服务于所安装的那个 channel（RC 包打开 `desktop-rc`，正式版打开 `desktop-stable`），无需设置任何环境变量；要临时换一个 channel，用 `vibex --channel stable`。它会附着到该 home 对应的运行时，必要时自己启动一个。运行 `vibex status` 可以查看它会使用哪个运行时；运行 `vibex connect vibex://…` 可以配对远程运行时。详见 [Vibex TUI](https://vibex-ai.dev/docs/tui)。

### 从源码构建

```bash
git clone https://github.com/vibex-ai/vibex.git
cd vibex
git submodule update --init --recursive
pnpm install --frozen-lockfile
pnpm dev:desktop
```

前置条件：支持子模块的 Git、Node.js 22、pnpm 11.3.0、Rust 1.100.0，以及带可用 Vulkan 驱动的图形会话。

---

## 架构

桌面运行时是唯一的权威状态所有者。共享契约和投影让原生桌面端、移动端和 TUI 保持一致，同时避免重复业务状态。

```text
DesktopRuntime / vibex-server
|-- ACP Agent 会话与权威时间线
|-- 工作区文件、编辑器、Git 与托管 worktree
|-- 原生 PTY、内嵌浏览器、电脑操作、内容预览
|-- 共享供应商、路由组与本地模型网关
`-- 类型化 RemoteGateway v2
    |-- Direct 或 Tailnet 传输
    `-- 加密的自托管 Relay
            -> AutoRemoteTransport
            -> 原生移动端 GPUI 客户端
            -> Vibex TUI
```

主要的所有权边界如下：

- `crates/core` 定义序列化 id、DTO、错误、能力以及远程协议契约。
- `crates/desktop-model` 负责与框架无关的会话和时间线投影及 reducer。
- `crates/vibex-backend` 提供原生适配器与远程适配器共享的、与供应商无关的能力 facade。
- `crates/vibex-ui` 负责语义化 token、可移植组件模型、工作流控制器和 shell 组合。
- `crates/vibex-remote-client` 负责配对、重连、同步以及 Direct、Tailnet 和 Relay 路由选择。
- `apps/desktop` 负责原生工作台和 `DesktopRuntime`；`apps/mobile` 与 `apps/tui` 只把共享投影组合成各自的界面。

详细契约请阅读 [UI 架构边界](docs/architecture/ui-boundary.md)、[平台支持矩阵](docs/platform/support-matrix.md)、[Remote Protocol v2](docs/remote/protocol-v2.md)、[SSH Remote Runtime](docs/remote/ssh-runtime.md)，以及 [IM 聊天频道](docs/im-channels.md)。

---

## 隐私与控制

- **本地优先存储：** 会话时间线、工作区元数据、供应商配置、浏览器配置和运行时状态由运行时持有并存储在本地。
- **明确的权限控制：** Agent 工具、终端操作、浏览器导航、电脑操作、设备访问和远程变更都经过能力门控并可审计。
- **加密远程访问：** Direct、Tailnet 和 Relay 路由都使用类型化握手与加密传输。Relay 只转发帧，无法解密业务载荷。
- **有作用域的供应商配置：** 默认情况下 Vibex 不会改写真实 Agent home 配置。导出操作需要用户明确触发，并提供预览和回滚边界。
- **脱敏诊断：** token、私钥、提示词、文件内容、浏览器 Cookie 和终端字节不会写入日志和诊断产物。

---

## 开发

Vibex 是一个 Rust 2024 workspace，只用一小套 Node/pnpm 工具处理打包和发布检查。

```bash
pnpm check                 # Rust fmt/clippy/tests、前端类型检查、许可证
pnpm release:build-smoke   # 桌面端、移动端和 Relay 构建图
pnpm check:mobile-native   # 移动端 crate 与原生项目契约
```

迭代时运行与改动相关的最小检查集。打包、移动端、Relay 和发布说明见[开发者指南](https://vibex-ai.dev/docs/developer)与 [docs/operations/release.md](docs/operations/release.md)。

---

## Star 历史

<a href="https://www.star-history.com/?repos=vibex-ai%2Fvibex&type=date&legend=bottom-right">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=vibex-ai/vibex&type=date&theme=dark&legend=bottom-right" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=vibex-ai/vibex&type=date&legend=bottom-right" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=vibex-ai/vibex&type=date&legend=bottom-right" />
 </picture>
</a>

## 参与贡献
感谢每一位为 Vibex 提供帮助的开发者，使用中存在问题时欢迎提交 Issue 和 Pull Request

<a href="https://github.com/vibex-ai/vibex/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=vibex-ai/vibex" alt="参与 Vibex 贡献的开发者" />
</a>

---

## 感谢
- [Agent Client Protocol](https://agentclientprotocol.com) — Vibex 基于 ACP 协议实现与各类 Agent 通信
- [GPUI GPUI-KIT](https://gpui-kit.com/) — GPUI 内核与 GPUI-KIT 组件库提供了对 Vibex 桌面端与移动端的渲染
- [Cua](http://cua.ai/) —  Vibex 借助 Cua 实现了电脑操作
- [open-bot-avatar](https://github.com/DominikScholz/open-bot-avatar) — Vibex 的交互式 Bot 形象基于 open-bot-avatar 的规范与设计实现
- [Linux.do](https://linux.do/) — Linux.do 为 Vibex 提供了宣发与交流的平台

---

## 许可证

Vibex 是自由软件，采用 [GNU Affero General Public License v3.0 或更高版本](LICENSE) 授权。第三方包、字体、图标和 PDFium 的声明记录在 [docs/licenses](docs/licenses/README.md) 中。
