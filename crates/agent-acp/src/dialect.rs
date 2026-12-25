//! Per-agent ACP dialect knowledge for agents without a managed adapter
//! descriptor.
//!
//! [`AcpAgentCompatibility`](crate::registry::AcpAgentCompatibility) models a
//! *managed* adapter: it pins an exact npm package, an integrity hash and a
//! compatibility identity, which only Claude and Codex have. The catalog ships
//! 30+ further agents that launch from `PATH` or `npx`, so they can never carry
//! that descriptor — yet each still has real wire behavior the runtime must
//! respect (credential scrubbing, launch flags, whether MCP forwarding reaches
//! the model at all, which private requests block the agent).
//!
//! This module is where that knowledge lives. Every field here has a live
//! consumer in `runtime.rs`; a profile is never decoration:
//!
//! | field | consumer |
//! | --- | --- |
//! | `credential_env_keys_to_unset` | `AcpRuntimeClient::agent_account_env_unsets` |
//! | `required_launch_env` | process spawn |
//! | `launch_args` | process spawn |
//! | `mcp_wire_delivery` | `AcpProcess::wire_mcp_servers` |
//! | `event_enricher` | `AcpRuntimeClient::effective_adapter_identity` |
//! | `host_request_dialects` | inbound request dispatch |
//! | `restore_policy` | `AcpRuntimeClient::restore_policy_for_agent` |
//! | `parameterized_model_picker` | `initialize` client capabilities |
//! | `advertise_client_fs_capabilities` | `initialize` client capabilities |
//! | `v1_capabilities` | `initialize` ACP v1 `1.26.0` client capabilities |
//!
//! A descriptor always wins over a profile: managed adapters are exact-version
//! contracts, profiles are best-effort family knowledge.

use crate::goal::GoalDialect;
use crate::protocol::ClientV1CapabilitiesPolicy;
use crate::registry::{AgentEventEnricherKind, RestorePolicy};

/// How much is actually known about an agent's ACP behavior. Product surfaces
/// must not imply that a `Generic` agent is supported to the same degree as a
/// descriptor-backed one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentSupportTier {
    /// Exact-version managed adapter with an integrity-checked install, a
    /// compatibility identity and bridge-contract evidence.
    DescriptorBacked,
    /// No managed install, but the agent's dialect is modeled here.
    DialectProfiled,
    /// Generic ACP happy path only. Capability comes from runtime probing.
    Generic,
}

/// Whether MCP servers forwarded over `session/new.mcpServers` actually reach
/// the agent's model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpWireDelivery {
    /// Normal case: forwarded servers reach the model.
    Delivered,
    /// The agent reads its own MCP configuration file at launch. Forwarding
    /// the same servers over the wire would double-register them.
    NativeConfig,
    /// The agent accepts the `mcpServers` field but never forwards it to the
    /// model. Sending entries is futile and makes tools look available that
    /// the agent can never call.
    AcceptedButDropped,
    /// Any entry makes `session/new` fail. The field itself is tolerated as an
    /// empty array.
    Rejected,
}

impl McpWireDelivery {
    /// Only `Delivered` agents may receive entries; every other tier keeps the
    /// array empty for a different reason.
    pub fn forwards_servers(self) -> bool {
        matches!(self, Self::Delivered)
    }

    /// Whether the tier may receive a **built-in** server over the wire.
    ///
    /// [`Self::NativeConfig`] agents read their own MCP file, and forwarding a
    /// server that is also written there would register it twice. Vibex never
    /// writes a built-in server to a native file — they are product
    /// capabilities with a per-session endpoint and token, and a static file
    /// could not hold either — so the double-registration reason does not apply
    /// to them. Forwarding the built-ins is what makes the browser and
    /// delegation tools reach the Agents whose CLI the runtime otherwise cannot
    /// configure.
    pub fn forwards_builtin_servers(self) -> bool {
        matches!(self, Self::Delivered | Self::NativeConfig)
    }
}

/// Where a dialect launch flag belongs relative to the configured arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchArgPlacement {
    /// Before the configured arguments. Required by CLIs whose root parser
    /// owns the flag and whose subcommand rejects it (`grok --no-auto-update
    /// agent stdio`).
    Leading,
    /// After the configured arguments.
    Trailing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialectLaunchArg {
    pub value: &'static str,
    pub placement: LaunchArgPlacement,
}

const fn leading(value: &'static str) -> DialectLaunchArg {
    DialectLaunchArg {
        value,
        placement: LaunchArgPlacement::Leading,
    }
}

const fn trailing(value: &'static str) -> DialectLaunchArg {
    DialectLaunchArg {
        value,
        placement: LaunchArgPlacement::Trailing,
    }
}

/// A private request an agent issues and **blocks on**. Replying
/// `method-not-found` does not degrade gracefully here: the agent's own tool
/// call fails outright, so each dialect needs a real bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentHostRequestDialect {
    /// `_x.ai/ask_user_question` — Grok's native question tool. Blocks until
    /// the host answers with `{outcome, answers, partial_answers}`.
    GrokAskUserQuestion,
    /// `_x.ai/exit_plan_mode` — Grok's plan approval. Blocks until the host
    /// answers with `{outcome, feedback}`; the agent stays in plan mode until
    /// then.
    GrokExitPlanMode,
    /// `cursor/ask_question` — Cursor's multiple-choice question. Blocking;
    /// the turn waits for the host's answered/skipped/cancelled outcome.
    CursorAskQuestion,
    /// `cursor/create_plan` — Cursor's plan approval. Blocking; Cursor waits
    /// for accepted/rejected/cancelled before continuing.
    CursorCreatePlan,
}

impl AgentHostRequestDialect {
    pub fn method(self) -> &'static str {
        match self {
            Self::GrokAskUserQuestion => "_x.ai/ask_user_question",
            Self::GrokExitPlanMode => "_x.ai/exit_plan_mode",
            Self::CursorAskQuestion => crate::grok::CURSOR_ASK_QUESTION_METHOD,
            Self::CursorCreatePlan => crate::grok::CURSOR_CREATE_PLAN_METHOD,
        }
    }
}

/// Dialect knowledge for one agent id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentDialectProfile {
    pub agent_id: &'static str,
    pub support_tier: AgentSupportTier,
    /// Cleared only on the agent-account launch path, which is exactly the
    /// "the user signed in through the agent's own CLI" case: an inherited
    /// `XAI_API_KEY` from a dev shell would otherwise be validated by the CLI
    /// and beat the browser-login credential. A provider profile declares its
    /// credentials explicitly and stays authoritative.
    pub credential_env_keys_to_unset: &'static [&'static str],
    pub required_launch_env: &'static [(&'static str, &'static str)],
    pub launch_args: &'static [DialectLaunchArg],
    pub mcp_wire_delivery: McpWireDelivery,
    /// Whether `McpWireDelivery::NativeConfig` may still forward Vibex's
    /// built-in MCP servers on the wire (`session/new` / `session/fork`).
    /// Agents that reject non-empty `mcpServers` on `session/fork` (such as
    /// Jcode, which instead loads private `$JCODE_HOME/mcp.json`) set this to
    /// `false`.
    pub forwards_builtin_mcp_on_wire: bool,
    pub event_enricher: AgentEventEnricherKind,
    pub host_request_dialects: &'static [AgentHostRequestDialect],
    pub restore_policy: RestorePolicy,
    /// The agent's ACP server publishes every model parameter (`fast`,
    /// `thinking`, `effort`, `context`, ...) as its own config option once the
    /// client advertises `clientCapabilities._meta.parameterizedModelPicker`.
    /// Without the capability the agent collapses each model into a single
    /// pre-parameterized variant id.
    pub parameterized_model_picker: bool,
    /// Whether `initialize` should advertise `clientCapabilities.fs`
    /// (`readTextFile` / `writeTextFile`). Most ACP agents work well with
    /// host filesystem callbacks, but some swap in client-callback file tools
    /// whose lifecycle updates are broken and work reliably only with their
    /// own built-in file tools.
    pub advertise_client_fs_capabilities: bool,
    /// Per-agent policy for ACP v1 `1.26.0` client capabilities
    /// (`session.notices`, `session.compaction`, `session.tokenUsage`,
    /// `elicitation.url`). Defaults to [`ClientV1CapabilitiesPolicy::full_v1`]
    /// so every Tier 1/2/3 agent benefits automatically while keeping surgical
    /// per-dialect opt-out available.
    pub v1_capabilities: ClientV1CapabilitiesPolicy,
    /// The agent implements the bare `session/steer` method, which is not ACP
    /// core and carries no capability flag: it arrives over the extension
    /// channel, so `initialize` never announces it and the only way to learn
    /// that it exists is to ask. Recorded here so the host can offer steering
    /// before the first attempt instead of after it.
    pub standard_steering: bool,
    /// Why this agent deviates from the generic path. Recorded for
    /// diagnostics and to keep the table auditable.
    pub rationale: &'static str,
    /// Goal wire dialect this agent speaks. Agents without a goal surface keep
    /// [`GoalDialect::unsupported`].
    pub goal: GoalDialect,
}

impl AgentDialectProfile {
    const fn generic(agent_id: &'static str) -> Self {
        Self {
            agent_id,
            support_tier: AgentSupportTier::Generic,
            credential_env_keys_to_unset: &[],
            required_launch_env: &[],
            launch_args: &[],
            mcp_wire_delivery: McpWireDelivery::Delivered,
            forwards_builtin_mcp_on_wire: true,
            event_enricher: AgentEventEnricherKind::Passthrough,
            host_request_dialects: &[],
            restore_policy: RestorePolicy::ResumeThenLoadThenNew,
            parameterized_model_picker: false,
            advertise_client_fs_capabilities: true,
            v1_capabilities: ClientV1CapabilitiesPolicy::full_v1(),
            standard_steering: false,
            rationale: "generic ACP behavior only; capability comes from runtime probing",
            goal: GoalDialect::unsupported(),
        }
    }

    const fn profiled(mut self, rationale: &'static str) -> Self {
        self.support_tier = AgentSupportTier::DialectProfiled;
        self.rationale = rationale;
        self
    }

    const fn with_credential_scrub(mut self, keys: &'static [&'static str]) -> Self {
        self.credential_env_keys_to_unset = keys;
        self
    }

    const fn with_required_env(mut self, env: &'static [(&'static str, &'static str)]) -> Self {
        self.required_launch_env = env;
        self
    }

    const fn with_launch_args(mut self, args: &'static [DialectLaunchArg]) -> Self {
        self.launch_args = args;
        self
    }

    const fn with_mcp_delivery(mut self, delivery: McpWireDelivery) -> Self {
        self.mcp_wire_delivery = delivery;
        self
    }

    const fn without_wire_builtin_mcp(mut self) -> Self {
        self.forwards_builtin_mcp_on_wire = false;
        self
    }

    const fn with_enricher(mut self, enricher: AgentEventEnricherKind) -> Self {
        self.event_enricher = enricher;
        self
    }

    const fn with_host_request_dialects(
        mut self,
        dialects: &'static [AgentHostRequestDialect],
    ) -> Self {
        self.host_request_dialects = dialects;
        self
    }

    const fn with_parameterized_model_picker(mut self) -> Self {
        self.parameterized_model_picker = true;
        self
    }

    const fn without_client_fs_capabilities(mut self) -> Self {
        self.advertise_client_fs_capabilities = false;
        self
    }

    #[allow(dead_code)]
    const fn with_v1_capabilities(mut self, policy: ClientV1CapabilitiesPolicy) -> Self {
        self.v1_capabilities = policy;
        self
    }

    const fn with_standard_steering(mut self) -> Self {
        self.standard_steering = true;
        self
    }

    pub fn handles_host_request(&self, method: &str) -> Option<AgentHostRequestDialect> {
        let mut index = 0;
        while index < self.host_request_dialects.len() {
            let dialect = self.host_request_dialects[index];
            if dialect.method() == method {
                return Some(dialect);
            }
            index += 1;
        }
        None
    }
}

const GROK_LAUNCH_ARGS: &[DialectLaunchArg] = &[leading("--no-auto-update")];
const GEMINI_LAUNCH_ARGS: &[DialectLaunchArg] = &[trailing("--skip-trust")];
const JCODE_LAUNCH_ARGS: &[DialectLaunchArg] =
    &[leading("--no-update"), leading("--no-serverless")];

const AGENT_DIALECT_PROFILES: &[AgentDialectProfile] = &[
    // Grok reads `~/.grok/config.toml` (`[mcp_servers.<name>]`) at launch, so
    // wire forwarding would double-register the same servers. Its root parser
    // owns `--no-auto-update`; the `agent stdio` subcommand rejects it, hence
    // the leading placement. Vibex pins the catalog version, so letting the
    // CLI self-update would drift the process off that pin.
    AgentDialectProfile::generic("grok")
        .profiled("native MCP config, root-level launch flags and blocking `_x.ai` host requests")
        .with_credential_scrub(&["XAI_API_KEY"])
        .with_launch_args(GROK_LAUNCH_ARGS)
        .with_mcp_delivery(McpWireDelivery::NativeConfig)
        .with_enricher(AgentEventEnricherKind::Grok)
        .with_host_request_dialects(&[
            AgentHostRequestDialect::GrokAskUserQuestion,
            AgentHostRequestDialect::GrokExitPlanMode,
        ]),
    // Copilot CLI activates BYOK purely from `COPILOT_PROVIDER_BASE_URL`
    // (`copilot help providers`): when that variable is present the CLI stops
    // using the GitHub login entirely. An inherited value from a dev shell
    // would therefore silently redirect an agent-account session to a foreign
    // endpoint, so the whole `COPILOT_PROVIDER_*` credential surface is cleared
    // on that path. A provider profile sets these keys explicitly and stays
    // authoritative.
    AgentDialectProfile::generic("copilot")
        .profiled("`COPILOT_PROVIDER_BASE_URL` alone switches the CLI off the GitHub login")
        .with_credential_scrub(&[
            "COPILOT_PROVIDER_BASE_URL",
            "COPILOT_PROVIDER_API_KEY",
            "COPILOT_PROVIDER_BEARER_TOKEN",
            "COPILOT_PROVIDER_TYPE",
            "COPILOT_PROVIDER_WIRE_API",
            "COPILOT_PROVIDER_HEADERS",
            "COPILOT_PROVIDER_MODEL_ID",
            "COPILOT_PROVIDER_WIRE_MODEL",
            "COPILOT_MODEL",
        ]),
    // cursor-agent reads `~/.cursor/mcp.json`, shared with the IDE. A stale
    // `CURSOR_API_KEY` makes the CLI validate that key instead of falling back
    // to the browser login credential. Its ACP server also keeps the model
    // picker in a legacy "variants" mode (one frozen id per parameter
    // combination, e.g. `claude-opus-5[thinking=true,context=300k]`) unless the
    // client opts into `_meta.parameterizedModelPicker`, which is the only
    // shape that exposes `fast` and the other per-model parameters.
    AgentDialectProfile::generic("cursor")
        .profiled(
            "native MCP config shared with the IDE; API-key env beats the browser login; \
             parameterized model picker exposes per-model parameters",
        )
        .with_credential_scrub(&["CURSOR_API_KEY", "CURSOR_API_BASE_URL"])
        .with_mcp_delivery(McpWireDelivery::NativeConfig)
        .with_parameterized_model_picker()
        // Both requests block the turn until the host answers. Replying
        // `method-not-found` fails Cursor's tool call instead of degrading, so
        // they are bridged onto the elicitation surface like Grok's.
        .with_host_request_dialects(&[
            AgentHostRequestDialect::CursorAskQuestion,
            AgentHostRequestDialect::CursorCreatePlan,
        ]),
    // pi-acp accepts `mcpServers` and drops it: it never forwards MCP to the
    // inner `pi --mode rpc` process, and pi has no native MCP either.
    // Workspace trust gates config/skill loading only, never execution.
    AgentDialectProfile::generic("pi")
        .profiled("accepts `mcpServers` but never forwards it to the inner pi process")
        .with_required_env(&[("PI_ACP_TRUST_WORKSPACE", "1")])
        .with_mcp_delivery(McpWireDelivery::AcceptedButDropped),
    // Hermes registers `~/.hermes/config.yaml` `mcp_servers` as `mcp-<name>`
    // toolsets at launch.
    AgentDialectProfile::generic("hermes")
        .profiled("registers MCP toolsets from ~/.hermes/config.yaml at launch")
        .with_enricher(AgentEventEnricherKind::Hermes)
        .with_mcp_delivery(McpWireDelivery::NativeConfig),
    // Kimi Code CLI accepts ACP MCP descriptors directly. Its state root is
    // selected with KIMI_CODE_HOME (the archived Python CLI used
    // KIMI_SHARE_DIR); provider/model configuration is loaded from that
    // root's config.toml before session/new. Both names stay in the scrub list
    // because either can name real credential state on a machine that has run
    // both CLIs.
    //
    // 2.2.0 added an interactive "trust this folder?" gate that skips
    // project-level MCP servers and skills while the workspace is untrusted.
    // Vibex always owns the workspace it launches into, so the launch declares
    // it trusted instead of letting the Agent drop repository configuration.
    AgentDialectProfile::generic("kimi")
        .profiled("forwards ACP MCP descriptors and loads provider state from KIMI_CODE_HOME")
        .with_required_env(&[("KIMI_CODE_TRUST_WORKSPACE", "1")])
        .with_credential_scrub(&[
            "KIMI_SHARE_DIR",
            "KIMI_CODE_HOME",
            "KIMI_HOME",
            "KIMI_BASE_URL",
            "KIMI_API_KEY",
            "KIMI_MODEL_BASE_URL",
            "KIMI_MODEL_API_KEY",
            "KIMI_MODEL_NAME",
            "KIMI_MODEL_PROVIDER_TYPE",
            "OPENAI_BASE_URL",
            "OPENAI_API_KEY",
        ]),
    // CodeBuddy virtualizes MCP tool calls behind `DeferExecuteTool`, so the
    // live tool call reports the wrapper instead of the real `mcp__…` tool.
    AgentDialectProfile::generic("codebuddy-code")
        .profiled("wraps MCP tool calls in DeferExecuteTool and re-serializes their results")
        .with_enricher(AgentEventEnricherKind::CodeBuddy)
        // `session/steer` buffers a message into the running turn and returns
        // immediately, so a user can redirect work without cancelling it. It is
        // an extension method with no capability flag, which is why it has to be
        // recorded here rather than discovered from `initialize`.
        .with_standard_steering(),
    // gemini-cli prompts for workspace trust on stdin, which no ACP client can
    // answer; without the flag the handshake stalls until the timeout.
    AgentDialectProfile::generic("gemini")
        .profiled("interactive workspace-trust prompt blocks the ACP handshake")
        .with_credential_scrub(&["GEMINI_API_KEY", "GOOGLE_API_KEY"])
        .with_launch_args(GEMINI_LAUNCH_ARGS),
    // Antigravity (`agy_acp_server`) emits generic ACP tool kinds alongside
    // `Running <tool>` titles, structured exec/image rawOutput envelopes, diff
    // content blocks, and `_meta.mcp` envelopes. Inherited Gemini/Vertex/gateway
    // environment variables override its OAuth account flow unless cleared on
    // the agent-account path.
    //
    // When `clientCapabilities.fs` is advertised, Antigravity registers custom
    // client-callback file tools (`client_view_file`, `client_create_file`,
    // `client_edit_file`) whose terminal completion updates are never emitted
    // when the call succeeds. Those calls remain open until any later step
    // error or turn abort sweeps every accumulated read/edit into a false
    // failure carrying that unrelated error. Advertising `fs` capabilities as
    // false keeps Antigravity on its native file tools (`view_file`,
    // `create_file`, `edit_file`), which emit immediate terminal updates.
    AgentDialectProfile::generic("antigravity")
        .profiled(
            "Antigravity ACP event normalization, OAuth credential scrubbing, \
             and native file-tool selection",
        )
        .with_credential_scrub(&[
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_GEMINI_BASE_URL",
            "GOOGLE_VERTEX_BASE_URL",
            "AGY_ACP_DEFAULT_MODEL",
            "AGY_LLM_GATEWAY_URL",
            "AGY_LLM_GATEWAY_MODELS",
            "AGY_ACP_ENABLE_GATEWAY_AUTH",
        ])
        .with_enricher(AgentEventEnricherKind::Antigravity)
        .without_client_fs_capabilities(),
    // Factory Droid rejects forwarded MCP entries; the catalog already opts
    // out of the preset feature, and this keeps the wire empty on every path.
    AgentDialectProfile::generic("factory-droid")
        .profiled("rejects forwarded MCP server entries; normalizes standard coding tool events")
        .with_mcp_delivery(McpWireDelivery::Rejected)
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    // OpenCode carries substantial runtime handling (wire-API projection,
    // stream-error classification, prompt correlation) but no managed
    // descriptor; record the tier so coverage reporting is honest. Its restore
    // and MCP behavior are deliberately left at the generic defaults — the
    // runtime negotiates both, and guessing here would override live evidence.
    AgentDialectProfile::generic("opencode")
        .profiled("dedicated runtime handling for wire APIs and stream-error recovery"),
    // Meta Muse Code requires `MUSE_EXPERIMENTAL_ACP=on` to enable its ACP server.
    AgentDialectProfile::generic("muse-code")
        .profiled("requires experimental ACP gate and scrubs Meta API key on account launches")
        .with_required_env(&[("MUSE_EXPERIMENTAL_ACP", "on")])
        .with_credential_scrub(&["META_API_KEY"]),
    // fast-agent expects a starting model environment variable when launched from
    // the Registry spec and scrubs conflicting API keys on account launches.
    AgentDialectProfile::generic("fast-agent")
        .profiled("sets default model environment variable and scrubs provider keys")
        .with_required_env(&[("FAST_AGENT_MODEL", "codexplan")])
        .with_credential_scrub(&["GENERIC_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"]),
    // Augment CLI self-updates unless disabled in environment.
    AgentDialectProfile::generic("auggie")
        .profiled("disables background CLI auto-update during ACP sessions")
        .with_required_env(&[("AUGMENT_DISABLE_AUTO_UPDATE", "1")])
        .with_credential_scrub(&["AUGMENT_SESSION_AUTH", "AUGMENT_API_TOKEN"]),
    // VT Code requires ACP enablement flags in its process environment.
    AgentDialectProfile::generic("vtcode")
        .profiled("enables ACP protocol mode via VT_ACP_ENABLED environment flags")
        .with_required_env(&[("VT_ACP_ENABLED", "1"), ("VT_ACP_ZED_ENABLED", "1")]),
    // Kimchi disables background update checks and telemetry under managed launches.
    AgentDialectProfile::generic("kimchi")
        .profiled("disables update checks/telemetry and normalizes standard coding tool events")
        .with_required_env(&[
            ("KIMCHI_NO_UPDATE_CHECK", "1"),
            ("KIMCHI_TELEMETRY_ENABLED", "0"),
        ])
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    // Qwen Code scrubs inherited OpenAI/DashScope keys on agent-account launches.
    AgentDialectProfile::generic("qwen-code")
        .profiled(
            "scrubs inherited API keys on Qwen OAuth launches and normalizes standard coding tools",
        )
        .with_credential_scrub(&["OPENAI_API_KEY", "OPENAI_BASE_URL", "DASHSCOPE_API_KEY"])
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    // TRAE CLI scrubs inherited provider keys on personal/enterprise account launches.
    AgentDialectProfile::generic("trae")
        .profiled(
            "scrubs inherited provider keys on TRAE account launches and normalizes coding tools",
        )
        .with_credential_scrub(&["TRAE_API_KEY", "OPENAI_API_KEY"])
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    // OMP (Oh My Pi) emits standard ACP coding tool calls over `omp acp`.
    AgentDialectProfile::generic("omp")
        .profiled("normalizes OMP standard coding tool calls into canonical timeline cards")
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    // Kilo CLI shares OpenCode's ACP coding tool conventions and scrubs KILO_API_KEY on OAuth launches.
    AgentDialectProfile::generic("kilo")
        .profiled(
            "normalizes Kilo standard coding tool calls and scrubs API key on account launches",
        )
        .with_credential_scrub(&["KILO_API_KEY"])
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    // Goose emits standard ACP tool calls (`developer__shell`, file ops, web search).
    AgentDialectProfile::generic("goose")
        .profiled("normalizes Goose standard coding tool calls into canonical timeline cards")
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    // Kiro CLI emits standard ACP coding tool calls and scrubs AWS/API overrides on account launches.
    AgentDialectProfile::generic("kiro")
        .profiled("normalizes Kiro standard coding tool calls into canonical timeline cards")
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    // Qoder & Qoder CN emit standard ACP coding tool calls and scrub QODER_API_KEY on OAuth launches.
    AgentDialectProfile::generic("qoder")
        .profiled("scrubs inherited Qoder API key on OAuth launches and normalizes coding tools")
        .with_credential_scrub(&["QODER_API_KEY"])
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    AgentDialectProfile::generic("qoder-cn")
        .profiled("scrubs inherited Qoder API key on CN OAuth launches and normalizes coding tools")
        .with_credential_scrub(&["QODER_API_KEY"])
        .with_enricher(AgentEventEnricherKind::StandardCoding),
    // OpenHands reads LLM_* environment variables unless scrubbed on account launches.
    AgentDialectProfile::generic("openhands")
        .profiled("scrubs inherited LLM_* keys on OpenHands account launches")
        .with_credential_scrub(&["LLM_API_KEY", "LLM_BASE_URL", "LLM_MODEL"]),
    // GitLab Duo reads GITLAB_TOKEN unless scrubbed on interactive OAuth launches.
    AgentDialectProfile::generic("gitlab-duo")
        .profiled("scrubs inherited GitLab token on account launches")
        .with_credential_scrub(&["GITLAB_TOKEN"]),
    // Blackbox AI reads BLACKBOX_API_KEY unless scrubbed on account launches.
    AgentDialectProfile::generic("blackbox")
        .profiled("scrubs inherited Blackbox API key on account launches")
        .with_credential_scrub(&["BLACKBOX_API_KEY"]),
    // Docker Agent (cagent) disables telemetry banner noise, normalizes coding
    // tool calls, and advertises `_meta.steering.supported = true` over ACP.
    AgentDialectProfile::generic("cagent")
        .profiled(
            "disables anonymous telemetry notice, normalizes coding tools, and supports steering",
        )
        .with_required_env(&[("TELEMETRY_ENABLED", "false")])
        .with_enricher(AgentEventEnricherKind::StandardCoding)
        .with_standard_steering(),
    // Jcode loads MCP servers from `$JCODE_HOME/mcp.json` at daemon startup;
    // `jcode acp` ignores `session/new.mcpServers` and rejects non-empty
    // `session/fork.mcpServers`, so wire delivery stays empty while Vibex
    // materializes private `$JCODE_HOME/mcp.json` on projected sessions.
    AgentDialectProfile::generic("jcode")
        .profiled(
            "reads $JCODE_HOME/mcp.json, rejects non-empty wire mcpServers on session/fork, \
             and requires root-level --no-update/--no-serverless flags",
        )
        .with_credential_scrub(&[
            "JCODE_HOME",
            "JCODE_SOCKET",
            "JCODE_TEMP_SERVER",
            "JCODE_TEMP_SERVER_IDLE_SECS",
            "JCODE_DISABLE_CLAUDE_MCP",
            "JCODE_PROVIDER_PROFILE_NAME",
            "JCODE_PROVIDER_PROFILE_ACTIVE",
            "JCODE_NAMED_PROVIDER_PROFILE",
            "JCODE_ANTHROPIC_API_BASE",
            "JCODE_ANTHROPIC_API_KEY_NAME",
            "JCODE_OPENROUTER_API_BASE",
            "JCODE_OPENROUTER_API_KEY_NAME",
            "JCODE_OPENAI_COMPAT_API_BASE",
            "JCODE_OPENAI_COMPAT_API_KEY_NAME",
            "VIBEX_JCODE_API_KEY",
        ])
        .with_launch_args(JCODE_LAUNCH_ARGS)
        .with_mcp_delivery(McpWireDelivery::NativeConfig)
        .without_wire_builtin_mcp()
        .with_enricher(AgentEventEnricherKind::StandardCoding),
];

/// Dialect profile for `agent_id`, or the generic fallback.
pub fn agent_dialect_profile(agent_id: &str) -> AgentDialectProfile {
    AGENT_DIALECT_PROFILES
        .iter()
        .find(|profile| profile.agent_id == agent_id)
        .copied()
        .unwrap_or(AgentDialectProfile::generic("generic"))
}

/// Every profiled agent, for coverage reporting and tests.
pub fn agent_dialect_profiles() -> &'static [AgentDialectProfile] {
    AGENT_DIALECT_PROFILES
}

/// Whether `initialize` must advertise the parameterized model picker for this
/// agent. The capability changes the config-option shape the agent returns, so
/// live sessions and probes must agree on it.
pub fn agent_supports_parameterized_model_picker(agent_id: &str) -> bool {
    agent_dialect_profile(agent_id).parameterized_model_picker
}

/// Whether `initialize` should advertise `clientCapabilities.fs` for this agent.
pub fn agent_advertises_client_fs_capabilities(agent_id: &str) -> bool {
    agent_dialect_profile(agent_id).advertise_client_fs_capabilities
}

/// ACP v1 `1.26.0` client capability policy advertised in `initialize` for
/// this agent (covers Tier 1, Tier 2 profiled, and Tier 3 generic/custom agents).
pub fn agent_v1_capabilities_policy(agent_id: &str) -> ClientV1CapabilitiesPolicy {
    agent_dialect_profile(agent_id).v1_capabilities
}

/// Whether this agent implements the bare `session/steer` method.
///
/// Nothing advertises it — it is reached over the extension channel — so the
/// host has to know from its own table whether offering steering is honest.
pub fn agent_supports_standard_steering(agent_id: &str) -> bool {
    agent_dialect_profile(agent_id).standard_steering
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn profiles_are_unique_and_only_registered_for_catalog_or_builtin_agents() {
        let mut ids = BTreeSet::new();
        for profile in agent_dialect_profiles() {
            assert!(
                ids.insert(profile.agent_id),
                "duplicate dialect profile for {}",
                profile.agent_id
            );
            assert_ne!(
                profile.support_tier,
                AgentSupportTier::Generic,
                "{} is registered but still marked generic",
                profile.agent_id
            );
            assert!(
                !profile.rationale.is_empty(),
                "{} must record why it deviates",
                profile.agent_id
            );
        }

        let known: BTreeSet<&str> = vibex_core::acp_agent_catalog_entries()
            .iter()
            .map(|entry| entry.id)
            .chain(["claude", "codex", "opencode"])
            .collect();
        for profile in agent_dialect_profiles() {
            assert!(
                known.contains(profile.agent_id),
                "{} has a dialect profile but is not a selectable agent",
                profile.agent_id
            );
        }
    }

    #[test]
    fn only_the_parameterized_picker_agents_advertise_the_capability() {
        assert!(agent_supports_parameterized_model_picker("cursor"));
        for agent_id in ["claude", "codex", "grok", "gemini", "not-a-real-agent"] {
            assert!(
                !agent_supports_parameterized_model_picker(agent_id),
                "{agent_id} must not receive the Cursor picker capability"
            );
        }
    }

    /// Only one Agent implements `session/steer`, and nothing on the wire says
    /// so: it arrives over the extension channel without a capability flag, so
    /// this table is what keeps the host from either hiding steering from an
    /// Agent that supports it or offering it for one that does not.
    #[test]
    fn only_the_standard_steering_agent_is_recorded_as_supporting_it() {
        assert!(agent_supports_standard_steering("codebuddy-code"));
        assert!(agent_supports_standard_steering("cagent"));
        for agent_id in [
            "claude",
            "codex",
            "grok",
            "gemini",
            "opencode",
            "not-a-real-agent",
        ] {
            assert!(
                !agent_supports_standard_steering(agent_id),
                "{agent_id} must not be offered bare session/steer"
            );
        }
    }

    #[test]
    fn high_frequency_new_agents_use_standard_coding_enricher() {
        for agent_id in [
            "qwen-code",
            "trae",
            "omp",
            "cagent",
            "kilo",
            "goose",
            "kiro",
            "kimchi",
            "qoder",
            "qoder-cn",
            "factory-droid",
            "jcode",
        ] {
            assert_eq!(
                agent_dialect_profile(agent_id).event_enricher,
                AgentEventEnricherKind::StandardCoding,
                "{agent_id} should use StandardCoding enricher"
            );
        }
    }

    #[test]
    fn unknown_agents_fall_back_to_the_generic_profile() {
        let profile = agent_dialect_profile("not-a-real-agent");
        assert_eq!(profile.support_tier, AgentSupportTier::Generic);
        assert!(profile.mcp_wire_delivery.forwards_servers());
        assert!(profile.credential_env_keys_to_unset.is_empty());
        assert!(profile.launch_args.is_empty());
        assert!(profile.host_request_dialects.is_empty());
        assert_eq!(profile.event_enricher, AgentEventEnricherKind::Passthrough);
    }

    #[test]
    fn native_config_and_dropping_agents_never_forward_wire_servers() {
        for agent_id in ["grok", "cursor", "hermes", "jcode", "pi", "factory-droid"] {
            assert!(
                !agent_dialect_profile(agent_id)
                    .mcp_wire_delivery
                    .forwards_servers(),
                "{agent_id} must not receive forwarded MCP servers"
            );
        }
        assert_eq!(
            agent_dialect_profile("hermes").event_enricher,
            AgentEventEnricherKind::Hermes
        );
        for agent_id in ["gemini", "kimi"] {
            assert!(
                agent_dialect_profile(agent_id)
                    .mcp_wire_delivery
                    .forwards_servers(),
                "{agent_id} must receive forwarded ACP MCP servers"
            );
        }
    }

    /// The market install path sits below the dialect layer, so
    /// `vibex-config-switch` restates which Agents deviate from the wire path.
    /// This test fails the moment the two tables disagree, which is what keeps
    /// a market install from claiming delivery it cannot make.
    #[test]
    fn market_delivery_classification_matches_the_dialect_table() {
        use vibex_config_switch::mcp_delivery::{
            AgentMcpDelivery, agent_has_native_mcp_file, agent_mcp_delivery,
        };

        let mut agent_ids: BTreeSet<&str> = agent_dialect_profiles()
            .iter()
            .map(|p| p.agent_id)
            .collect();
        agent_ids.extend(vibex_core::acp_agent_catalog_entries().iter().map(|e| e.id));

        for agent_id in agent_ids {
            let delivery = agent_dialect_profile(agent_id).mcp_wire_delivery;
            let market = agent_mcp_delivery(agent_id);
            match delivery {
                McpWireDelivery::Delivered => assert_eq!(
                    market,
                    AgentMcpDelivery::Wire,
                    "{agent_id} forwards the wire but the market treats it as {market:?}"
                ),
                McpWireDelivery::NativeConfig => {
                    assert_eq!(
                        market,
                        AgentMcpDelivery::NativeFile,
                        "{agent_id} reads its own file but the market treats it as {market:?}"
                    );
                    assert!(
                        agent_has_native_mcp_file(agent_id),
                        "{agent_id} needs a native MCP surface or it has no delivery path"
                    );
                }
                McpWireDelivery::AcceptedButDropped | McpWireDelivery::Rejected => assert_eq!(
                    market,
                    AgentMcpDelivery::Unsupported,
                    "{agent_id} drops or rejects the wire but the market treats it as {market:?}"
                ),
            }
        }
    }

    /// BYOK activates from the presence of `COPILOT_PROVIDER_BASE_URL` alone,
    /// so an inherited dev-shell value would redirect an agent-account session
    /// to a foreign endpoint without any visible signal.
    #[test]
    fn copilot_scrubs_the_whole_byok_env_surface_on_the_agent_account_path() {
        let copilot = agent_dialect_profile("copilot");
        assert_eq!(copilot.support_tier, AgentSupportTier::DialectProfiled);
        for key in [
            "COPILOT_PROVIDER_BASE_URL",
            "COPILOT_PROVIDER_API_KEY",
            "COPILOT_PROVIDER_BEARER_TOKEN",
            "COPILOT_MODEL",
        ] {
            assert!(
                copilot.credential_env_keys_to_unset.contains(&key),
                "{key} must be cleared before an agent-account launch"
            );
        }
        // Copilot has no launch-flag or MCP deviation; the catalog command
        // already carries `--acp` and the private home isolates its config.
        assert!(copilot.launch_args.is_empty());
        assert!(copilot.mcp_wire_delivery.forwards_servers());
    }

    #[test]
    fn kimi_scrubs_current_and_legacy_provider_state_from_agent_account_launches() {
        let kimi = agent_dialect_profile("kimi");
        for key in [
            "KIMI_SHARE_DIR",
            "KIMI_CODE_HOME",
            "KIMI_MODEL_BASE_URL",
            "KIMI_MODEL_API_KEY",
            "OPENAI_BASE_URL",
            "OPENAI_API_KEY",
        ] {
            assert!(
                kimi.credential_env_keys_to_unset.contains(&key),
                "{key} must not redirect a Kimi agent-account launch"
            );
        }
        assert!(kimi.mcp_wire_delivery.forwards_servers());
        assert!(
            kimi.required_launch_env
                .contains(&("KIMI_CODE_TRUST_WORKSPACE", "1")),
            "a managed Kimi launch must declare its own workspace trusted"
        );
    }

    #[test]
    fn grok_declares_its_blocking_host_requests_and_leading_flags() {
        let grok = agent_dialect_profile("grok");
        assert_eq!(
            grok.handles_host_request("_x.ai/ask_user_question"),
            Some(AgentHostRequestDialect::GrokAskUserQuestion)
        );
        assert_eq!(
            grok.handles_host_request("_x.ai/exit_plan_mode"),
            Some(AgentHostRequestDialect::GrokExitPlanMode)
        );
        assert_eq!(grok.handles_host_request("session/update"), None);
        let cursor = agent_dialect_profile("cursor");
        assert_eq!(
            cursor.handles_host_request("cursor/ask_question"),
            Some(AgentHostRequestDialect::CursorAskQuestion)
        );
        assert_eq!(
            cursor.handles_host_request("cursor/create_plan"),
            Some(AgentHostRequestDialect::CursorCreatePlan)
        );
        let claude = agent_dialect_profile("claude");
        assert_eq!(claude.handles_host_request("cursor/ask_question"), None);
        // `agent stdio` rejects the flag, so it must precede the configured
        // subcommand arguments.
        assert_eq!(
            grok.launch_args,
            &[DialectLaunchArg {
                value: "--no-auto-update",
                placement: LaunchArgPlacement::Leading,
            }]
        );
    }

    #[test]
    fn antigravity_uses_its_enricher_forwards_mcp_and_scrubs_gateway_and_gemini_env() {
        let antigravity = agent_dialect_profile("antigravity");
        assert_eq!(antigravity.support_tier, AgentSupportTier::DialectProfiled);
        assert_eq!(
            antigravity.event_enricher,
            AgentEventEnricherKind::Antigravity
        );
        assert!(antigravity.mcp_wire_delivery.forwards_servers());
        assert!(!antigravity.advertise_client_fs_capabilities);
        let jcode = agent_dialect_profile("jcode");
        assert_eq!(jcode.support_tier, AgentSupportTier::DialectProfiled);
        assert_eq!(jcode.mcp_wire_delivery, McpWireDelivery::NativeConfig);
        assert!(!jcode.forwards_builtin_mcp_on_wire);
        assert_eq!(
            jcode.launch_args,
            &[
                DialectLaunchArg {
                    value: "--no-update",
                    placement: LaunchArgPlacement::Leading,
                },
                DialectLaunchArg {
                    value: "--no-serverless",
                    placement: LaunchArgPlacement::Leading,
                },
            ]
        );
        assert!(jcode.credential_env_keys_to_unset.contains(&"JCODE_HOME"));
        assert!(jcode.credential_env_keys_to_unset.contains(&"JCODE_SOCKET"));
        assert!(
            jcode
                .credential_env_keys_to_unset
                .contains(&"VIBEX_JCODE_API_KEY")
        );
        assert!(!agent_advertises_client_fs_capabilities("antigravity"));
        for other in ["claude", "codex", "gemini", "cursor", "not-a-real-agent"] {
            assert!(
                agent_advertises_client_fs_capabilities(other),
                "{other} should keep advertising ACP fs capabilities"
            );
        }
        for key in [
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_GEMINI_BASE_URL",
            "GOOGLE_VERTEX_BASE_URL",
            "AGY_ACP_DEFAULT_MODEL",
            "AGY_LLM_GATEWAY_URL",
            "AGY_LLM_GATEWAY_MODELS",
            "AGY_ACP_ENABLE_GATEWAY_AUTH",
        ] {
            assert!(
                antigravity.credential_env_keys_to_unset.contains(&key),
                "{key} must be scrubbed on the Antigravity agent-account path"
            );
        }
    }
}
