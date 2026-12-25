<h1 align="center">
  <a href="https://vibex-ai.dev/"><img src="logo-wordmark-white.svg" alt="Vibex" width="168" valign="middle" /></a>
</h1>

<p align="center">
  <a href="https://github.com/vibex-ai/vibex"><img src="https://img.shields.io/github/stars/vibex-ai/vibex?style=flat&logo=github" alt="GitHub stars" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--or--later-blue?style=flat" alt="License: AGPL-3.0-or-later" /></a>
  <img src="https://img.shields.io/badge/Rust-1.100.0-black?style=flat&logo=rust&logoColor=white" alt="Rust 1.100.0" />
  <img src="https://img.shields.io/badge/UI-GPUI-2563eb?style=flat" alt="GPUI" />
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux%20%7C%20iOS%20%7C%20Android-4493F8?style=flat" alt="Platforms: macOS, Windows, Linux, iOS, and Android" />
  <img src="https://img.shields.io/badge/status-0.2.0-22c55e?style=flat" alt="Release status: 0.2.0" />
  <a href="https://deepwiki.com/vibex-ai/vibex"><img src="docs/assets/badges/ask-deepwiki.svg" alt="Ask DeepWiki" /></a>
</p>

<p align="center">
  <a href="README.md">English</a> &nbsp;|&nbsp;
  <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <strong>Your agents. Your workspace. Your control — from prompt to commit, desktop to terminal to phone.</strong><br />
  A native, local-first AI coding workbench built on the Agent Client Protocol.
</p>

<p align="center">
  <a href="https://vibex-ai.dev/">Website</a> &nbsp;&bull;&nbsp;
  <a href="https://vibex-ai.dev/docs">Docs</a> &nbsp;&bull;&nbsp;
  <a href="#quick-start">Quick start</a> &nbsp;&bull;&nbsp;
  <a href="#features">Features</a> &nbsp;&bull;&nbsp;
  <a href="#supported-agents">Supported agents</a> &nbsp;&bull;&nbsp;
  <a href="#surfaces">Surfaces</a> &nbsp;&bull;&nbsp;
  <a href="#development">Development</a>
</p>

<p align="center">
  <img src="docs/assets/showcase/cover-en.webp" alt="Vibex desktop workbench with Agent sessions, the editor, a terminal, an embedded browser, and the paired mobile client" width="960" />
</p>

Vibex brings Agent sessions, source code, Git, terminals, an embedded browser, desktop automation, and provider configuration into one focused workbench. The desktop runtime stays in control of Agent processes, session history, workspace files, Git, PTYs, providers, and permissions. A native mobile client and a terminal client let you monitor and steer those same sessions remotely, while an optional self-hosted Relay carries only encrypted frames.

No Vibex-hosted workspace is required. Your repository, credentials, and durable session state remain on the machines you choose.

## Features

<table>
<tr>
<td width="50%" valign="middle">

### Every Agent, one workbench

Run Claude Code, Codex, ZCode, OpenCode, and any ACP-compatible Agent side by side. Vibex installs, updates, authenticates, and scopes each runtime, then keeps every session in the same timeline. You can create Agent sessions in Vibex in GUI or TUI mode, whichever you prefer.

[Docs →](https://vibex-ai.dev/docs/agents-and-providers)

</td>
<td width="50%">
  <img src="docs/assets/features/agents-home-en.webp" alt="Vibex home screen with the Agent picker, projects, and recent sessions" width="100%" /><br />
  <img src="docs/assets/features/agents-config-en.webp" alt="Config Center listing installed Agents with their runtime and credential status" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Agent teams and goals

The main Agent can delegate work to child Agents on its own, or hand a task to a specific child Agent at the right moment under your guidance. Any Agent Harness that Vibex supports can be a delegation target, which makes cross-Agent delegation possible.

[Docs →](https://vibex-ai.dev/docs/sessions)

</td>
<td width="50%">
  <img src="docs/assets/features/agent-teams-en.webp" alt="A Task Team session with a child Agent, its tool calls, and a parallel worktree pane" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Your phone, same session

Pair an Android or iOS client (neither is on the app stores yet) with the desktop or a remote instance. Read the same timeline, answer approvals and questions, send follow-ups, browse files and diffs, and use the terminal — vibe coding from anywhere.

[Docs →](https://vibex-ai.dev/docs/remote-mobile)

</td>
<td width="50%">
  <img src="docs/assets/features/mobile-pair-en.webp" alt="Android client pairing screen with Scan, Find, and Link options" width="32%" /> <img src="docs/assets/features/mobile-sessions-en.webp" alt="Android client listing projects and desktop sessions across Agents" width="32%" /> <img src="docs/assets/features/mobile-session-en.webp" alt="Android client rendering a session timeline with Markdown tables, plan status, and composer" width="32%" /><br />
  <img src="docs/assets/features/mobile-files-en.webp" alt="Android client browsing workspace files with Git status markers" width="32%" /> <img src="docs/assets/features/mobile-changes-en.webp" alt="Android client reviewing Git changes, staging files, and committing" width="32%" /> <img src="docs/assets/features/mobile-session-terminal-en.webp" alt="Android client running a Claude Code terminal session with mobile shortcut keys" width="32%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Parallel worktrees and Git review

Every session can have its own worktree, so concurrent Agents never get in each other's way. Vibex also ships the everyday Changes and Commits workflow, so you can see what an Agent changed in real time at a glance.

[Docs →](https://vibex-ai.dev/docs/git)

</td>
<td width="50%">
  <img src="docs/assets/features/git-review-en.webp" alt="Editor and Git review side by side, with a commit diff and the Changes and Commits lists" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Shared Providers and a local gateway

Configure a model Provider once and share it across Agents. A route group can hold several model Providers at once, fail over between Providers or models, and translate between OpenAI Chat, OpenAI Responses, Anthropic Messages, and Gemini — so an Agent that only speaks its own protocol can still reach models from other protocols.

[Docs →](https://vibex-ai.dev/docs/providers-and-gateway)

</td>
<td width="50%">
  <img src="docs/assets/features/providers-en.webp" alt="New Provider picker with vendor, relay, local, and user-defined presets" width="100%" /><br />
  <img src="docs/assets/features/gateway-en.webp" alt="Vibex Gateway route map and token-only request ledger" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Terminal, browser, and computer use

The Vibex editor can hold files, the terminal, and the browser at once for reading and editing. Agents can also drive the Vibex browser to browse the web, and computer use lets them control the machine — while you watch, approve, and stop them from a dedicated panel.

[Docs →](https://vibex-ai.dev/docs/browser)

</td>
<td width="50%">
  <img src="docs/assets/features/terminal-browser-en.webp" alt="Editor, an embedded browser, and a native terminal sharing one Vibex window" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Vibex TUI

The whole workbench in a terminal: sessions, streaming Markdown, approvals, the queue, settings, and pairing. It ships inside every desktop package, works over SSH and tmux, and can attach to the desktop runtime already running on your machine.

[Docs →](https://vibex-ai.dev/docs/tui)

</td>
<td width="50%">
  <img src="docs/assets/features/tui-welcome-en.webp" alt="Vibex TUI welcome screen with the Agent, workspace, and session list" width="100%" /><br />
  <img src="docs/assets/features/tui-session-en.webp" alt="Vibex TUI rendering a finished session with Markdown tables and tool results" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Remote instances and multi-machine networking

Connect one workbench across multiple machines: provision and drive Linux or macOS hosts over SSH, attach to local WSL2 distros, or pair with another desktop or self-hosted `vibex-server` via a pairing link, HTTPS, Tailnet, or your own Relay. Switch between local and remote instances from the title bar, and clone sessions across them — desktop, phone, and TUI stay clients while each runtime serves its own machine.

[Docs →](https://vibex-ai.dev/docs/ssh-runtime)

</td>
<td width="50%">
  <img src="docs/assets/features/remote-runtime-en.webp" alt="Remote instances settings for adding a runtime over SSH or WSL" width="100%" />
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Markets, context, and previews

Install MCP servers and Skills from in-app markets, write reusable Prompts, and scope each resource per Agent. Read Markdown, PDFs, Office documents, and images in the workbench, with split panes, full-screen previews, and a workbench background that is yours.

[Docs →](https://vibex-ai.dev/docs/mcp-and-skills)

</td>
<td width="50%">
  <img src="docs/assets/features/mcp-market-en.webp" alt="MCP market listing registry servers with install actions, next to the Config Center" width="100%" />
</td>
</tr>
</table>

**Also in the box:**

- **[Session cloning](https://vibex-ai.dev/docs/sessions)** — clone a session, batch selection, session group, folder, or entire project across connected instances, preserving full timeline history and native Agent context (reusing prompt cache) with optional missing Provider and model sync.
- **[Global search and command palette](https://vibex-ai.dev/docs/reference/shortcuts#search-entry-points)** — one search across sessions, settings, and quick actions.
- **[Usage statistics](https://vibex-ai.dev/docs/usage)** — tokens and cost by Agent, project, provider, model, and time range.
- **[Notifications and unread state](https://vibex-ai.dev/docs/sessions#notifications-and-unread-state)** — know when an Agent finishes, fails, or needs input.
- **[Session archive](https://vibex-ai.dev/docs/sessions)** — keep finished work out of the sidebar without losing its timeline.
- **[Auto-updates](https://vibex-ai.dev/docs/install#upgrade)** — on by default, verified against a signed release manifest.
- **[Themes and workbench backgrounds](https://vibex-ai.dev/docs/settings#appearance)** — twenty built-in themes, custom JSON themes, and still or animated backgrounds.
- **And more shipping every week** — the [changelog](https://github.com/vibex-ai/vibex/releases).

---

## Supported Agents

Vibex uses the [Agent Client Protocol](https://agentclientprotocol.com/) (ACP) as the online Agent transport. An Agent's identity and capabilities stay separate from the protocol used to connect it. Vibex ships with **60 built-in and catalog Agents** out of the box and works with **any ACP-compatible agent** — if it speaks ACP, it runs in Vibex. **53 Agents** also support launching their native terminal CLI directly inside Vibex, **23** support offline local session history import, and **27** expose native account or subscription telemetry.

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
          <sub><b>Any ACP Agent</b></sub>
        </a>
      </td>
    </tr>
  </table>
</div>

Built-in presets include **Claude Code**, **Codex**, **ZCode**, and **OpenCode**. The catalog adds **56 ACP Agents** across major vendors, open-source coding agents, and community adapters — with local-first runtime detection, managed install/update/uninstall, Provider Profile & Model Gateway projection, native terminal CLI mode, and deep L3 adaptation (offline local history import, account/quota telemetry, dialect/event normalization, and steering) on high-frequency Agents. Availability is checked against the installed runtime, provider configuration, and live capability probes.

You can also register any ACP-compatible executable with its command, arguments, environment, and display metadata. Adding an Agent does not require a new UI or a second vendor-specific session protocol.

---

## Surfaces

| Surface | Role | Entry point |
| --- | --- | --- |
| **Desktop** | Full native GPUI workbench and the authoritative `DesktopRuntime` for Agents, workspaces, files, Git, PTYs, browser, computer use, providers, permissions, and durable state. | Linux, macOS, and Windows; [download the latest release](https://github.com/vibex-ai/vibex/releases/latest). |
| **Mobile** | Native GPUI iOS and Android companion. Renders the desktop session model as a GUI timeline and sends typed remote mutations. | Android APK and unsigned iOS device IPA from [Releases](https://github.com/vibex-ai/vibex/releases/latest). |
| **TUI** | Character-grid client over the same runtime protocol. Ships inside every desktop package and can attach to a running desktop runtime. | `vibex` / `vibex-tui`, `vibex connect`, or `vibex-server tui`. |
| **Headless runtime** | `vibex-server`: the same authoritative runtime without a window, for a server or always-on machine. | `ghcr.io/vibex-ai/vibex-server` or a release binary. |
| **Relay** | Optional Rust/Axum transport for encrypted WebSocket frames. It stores no workspace, provider, Agent, or application data. | `apps/relay-server` and `deploy/relay`. |

Mobile never starts a local Agent, owns a workspace filesystem, mutates local Git, or becomes a second PTY authority. The TUI is a client too: it renders the runtime's projections and sends typed mutations. Neither client becomes a second backend.

---

## Quick Start

### Install the desktop app

Download the package for your platform from [GitHub Releases](https://github.com/vibex-ai/vibex/releases/latest):

- **Linux:** `.deb`, `.rpm`, or AppImage (x86_64); `.deb` or `.rpm` for aarch64.
- **macOS:** `.dmg` for Apple silicon or Intel.
- **Windows:** NSIS `.exe` for x86_64 or ARM64.

Arch Linux users can install from the AUR instead, which republishes the release
`.deb` with the `vibex` and `vibex-tui` commands on `PATH`:

```bash
yay -S vibex-bin     # or: paru -S vibex-bin
```

Nix users get the official flake, which packages the same release binaries for
`x86_64-linux` and `aarch64-linux`:

```bash
nix run github:vibex-ai/vibex
nix profile install github:vibex-ai/vibex#vibex
```

It installs the desktop entry and icon too, so Vibex appears in the application
menu. NixOS and home-manager configurations can add the flake as an input and
take `packages.${system}.vibex` from it.

macOS and Windows packages are currently unsigned, so the first launch needs Gatekeeper or SmartScreen approval. See [Install](https://vibex-ai.dev/docs/install) for the exact steps.

### First session

1. Open **Config Center → Agents**, add an Agent, and install its managed runtime if Vibex offers one.
2. Sign in to the Agent's own account, or add a model Provider profile with an API key.
3. Open a project folder, start a session, and send a task.
4. Review the plan, tool calls, and diff; approve or deny permission requests as they arrive.

### Try the terminal client

The TUI ships with the desktop package and works from a terminal straight after
install:

```bash
cd /path/to/your/project
vibex          # or vibex-tui; both names are the same client
```

It serves the channel it was installed as — the RC package opens `desktop-rc`,
the stable package `desktop-stable` — so nothing has to be exported first. Use
`vibex --channel stable` to serve another channel for one run. It attaches to
the runtime for that home, starting one if needed. Run `vibex status` to see
which runtime it would use, or `vibex connect vibex://…` to pair with a remote
runtime. See [Vibex TUI](https://vibex-ai.dev/docs/tui).

### Build from source

```bash
git clone https://github.com/vibex-ai/vibex.git
cd vibex
git submodule update --init --recursive
pnpm install --frozen-lockfile
pnpm dev:desktop
```

Prerequisites: Git with submodule support, Node.js 22, pnpm 11.3.0, Rust 1.100.0, and a graphical session with a working Vulkan driver.

---

## Architecture

The desktop runtime is the single authority. Shared contracts and projections keep the native desktop, mobile, and TUI behavior aligned without duplicating business state.

```text
DesktopRuntime / vibex-server
|-- ACP Agent sessions and authoritative timelines
|-- Workspace files, editor, Git, and managed worktrees
|-- Native PTYs, embedded browser, computer use, content previews
|-- Shared Providers, route groups, and the local model gateway
`-- Typed RemoteGateway v2
    |-- Direct or Tailnet transport
    `-- Encrypted self-hosted Relay
            -> AutoRemoteTransport
            -> Native mobile GPUI client
            -> Vibex TUI
```

The main ownership boundaries are:

- `crates/core` defines serialized ids, DTOs, errors, capabilities, and remote protocol contracts.
- `crates/desktop-model` owns framework-neutral session and timeline projections and reducers.
- `crates/vibex-backend` exposes provider-neutral capability facades shared by native and remote adapters.
- `crates/vibex-ui` owns semantic tokens, portable component models, workflow controllers, and shell composition.
- `crates/vibex-remote-client` owns pairing, reconnect, synchronization, and Direct, Tailnet, and Relay route selection.
- `apps/desktop` owns the native workbench and `DesktopRuntime`; `apps/mobile` and `apps/tui` compose the shared projections into their own surfaces.

Read the [UI architecture boundary](docs/architecture/ui-boundary.md), [platform support matrix](docs/platform/support-matrix.md), [Remote Protocol v2](docs/remote/protocol-v2.md), [SSH Remote Runtime](docs/remote/ssh-runtime.md), and [IM chat channels](docs/im-channels.md) for the detailed contracts.

---

## Privacy and Control

- **Local-first storage:** session timelines, workspace metadata, provider profiles, browser profiles, and runtime state are owned by the runtime and stored locally.
- **Explicit permissions:** Agent tools, terminal actions, browser navigation, computer use, device access, and remote mutations are capability-gated and auditable.
- **Encrypted remote access:** Direct, Tailnet, and Relay routes use typed handshakes and encrypted transport. Relay forwards frames but cannot decrypt business payloads.
- **Scoped provider configuration:** Vibex does not rewrite real Agent home configuration by default. Export is an explicit user action with preview and rollback boundaries.
- **Redacted diagnostics:** tokens, private keys, prompts, file contents, browser cookies, and terminal bytes are excluded from logs and diagnostic artifacts.

---

## Development

Vibex is a Rust 2024 workspace with a small Node/pnpm toolchain for packaging and release checks.

```bash
pnpm check                 # Rust fmt/clippy/tests, frontend typecheck, licenses
pnpm release:build-smoke   # desktop, mobile, and Relay build graph
pnpm check:mobile-native   # mobile crate and native project contract
```

Use the smallest relevant gate while iterating. Packaging, mobile, Relay, and release instructions live in the [developer guide](https://vibex-ai.dev/docs/developer) and [docs/operations/release.md](docs/operations/release.md).

---

## Star History

<a href="https://www.star-history.com/?repos=vibex-ai%2Fvibex&type=date&legend=bottom-right">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=vibex-ai/vibex&type=date&theme=dark&legend=bottom-right" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=vibex-ai/vibex&type=date&legend=bottom-right" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=vibex-ai/vibex&type=date&legend=bottom-right" />
 </picture>
</a>

## Contributing

Thanks to every developer who has helped Vibex. If you run into a problem, open an Issue or a Pull Request.

<a href="https://github.com/vibex-ai/vibex/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=vibex-ai/vibex" alt="Developers who contribute to Vibex" />
</a>

---

## Thanks

- [Agent Client Protocol](https://agentclientprotocol.com) — Vibex implements its Agent communication on top of ACP.
- [GPUI GPUI-KIT](https://gpui-kit.com/) — the GPUI core and the GPUI-KIT component library render the Vibex desktop and mobile apps.
- [Cua](http://cua.ai/) — Vibex builds computer use on top of Cua.
- [open-bot-avatar](https://github.com/DominikScholz/open-bot-avatar) — Vibex builds its interactive Bot avatars on the open-bot-avatar spec and design.
- [Linux.do](https://linux.do/) — Linux.do gives Vibex a place to spread the word and talk with users.

---

## License

Vibex is free software licensed under the [GNU Affero General Public License v3.0 or later](LICENSE). Third-party package, font, icon, and PDFium notices are recorded in [docs/licenses](docs/licenses/README.md).
