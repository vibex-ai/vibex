//! `vibex-server operator` — administer Vibex Operator Access and bridge MCP stdio.
//!
//! Administrative subcommands (`status`, `enable`, `disable`, `endpoint`,
//! `token *`, `policy *`, `audit *`) operate directly against `<VIBEX_HOME>/vibex.db`
//! and `<VIBEX_HOME>/operator-endpoint.json` without acquiring the runtime home
//! lock, so operators can manage tokens, policies, and listener state while
//! `vibex-server serve` or `vibex-desktop` is actively running.

use std::path::Path;
use std::time::Duration;

use vibex_core::{
    OperatorApprovalPolicy, OperatorAuditListRequest, OperatorHttpEnvelope,
    OperatorIssueTokenRequest, OperatorPreset, OperatorPrincipalId, OperatorRotateTokenRequest,
    OperatorScope, OperatorStatusSnapshot, OperatorUpdatePrincipalRequest, unix_timestamp_ms,
};
use vibex_db::OperatorDb;
use vibex_desktop_runtime::{
    DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade, home_lock_is_free,
};
use vibex_operator::{
    read_operator_endpoint_file, run_mcp_stdio_http_bridge, run_mcp_stdio_in_process,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorCommand {
    Status {
        json: bool,
    },
    Enable {
        host: Option<String>,
        port: Option<u16>,
        public_mode: Option<bool>,
        allowed_hosts: Vec<String>,
        allowed_origins: Vec<String>,
        json: bool,
    },
    Disable {
        json: bool,
    },
    Endpoint {
        json: bool,
    },
    TokenCreate {
        name: String,
        preset: OperatorPreset,
        extra_scopes: Vec<OperatorScope>,
        ttl_days: u32,
        workspaces: Vec<String>,
        agents: Vec<String>,
        rate_limit_per_minute: Option<u32>,
        webhook_url: Option<String>,
        webhook_secret: Option<String>,
        approval_policy: Option<OperatorApprovalPolicy>,
        json: bool,
    },
    TokenRotate {
        principal_id: OperatorPrincipalId,
        overlap_seconds: u32,
        extend_ttl_days: Option<u32>,
        json: bool,
    },
    TokenList {
        json: bool,
    },
    TokenRevoke {
        principal_id: OperatorPrincipalId,
        json: bool,
    },
    TokenDelete {
        principal_id: OperatorPrincipalId,
        json: bool,
    },
    TokenReveal {
        principal_id: OperatorPrincipalId,
        json: bool,
    },
    PolicySet {
        principal_id: OperatorPrincipalId,
        approval_policy: Option<OperatorApprovalPolicy>,
        clear_approval_policy: bool,
        workspaces: Option<Vec<String>>,
        agents: Option<Vec<String>>,
        rate_limit_per_minute: Option<u32>,
        clear_rate_limit: bool,
        json: bool,
    },
    Audit {
        principal_id: Option<OperatorPrincipalId>,
        limit: u32,
        json: bool,
    },
    Call {
        tool_name: String,
        args_json: String,
        endpoint: Option<String>,
        token: Option<String>,
        idempotency_key: Option<String>,
    },
    McpStdio {
        endpoint: Option<String>,
        token: Option<String>,
    },
}

impl OperatorCommand {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let Some(action) = args.first().map(String::as_str) else {
            return Err(
                "usage: vibex-server operator <status|enable|disable|endpoint|token|policy|audit|call|mcp-stdio>"
                    .to_string(),
            );
        };
        let rest = &args[1..];
        let has_flag = |name: &str| rest.iter().any(|arg| arg == name);
        let flag = |name: &str| -> Option<String> {
            rest.iter()
                .position(|arg| arg == name)
                .and_then(|idx| rest.get(idx + 1))
                .cloned()
        };
        let multi_flag = |name: &str| -> Vec<String> {
            let mut values = Vec::new();
            let mut idx = 0;
            while idx < rest.len() {
                if rest[idx] == name {
                    if let Some(val) = rest.get(idx + 1) {
                        for part in val.split(',') {
                            let trimmed = part.trim();
                            if !trimmed.is_empty() {
                                values.push(trimmed.to_string());
                            }
                        }
                    }
                    idx += 2;
                } else {
                    idx += 1;
                }
            }
            values
        };

        match action {
            "status" => Ok(Self::Status {
                json: has_flag("--json"),
            }),
            "enable" => {
                let port = flag("--port")
                    .map(|raw| {
                        raw.parse::<u16>()
                            .map_err(|_| "--port must be a valid TCP port (1..65535)".to_string())
                    })
                    .transpose()?;
                let public_mode = if has_flag("--public-mode") {
                    Some(true)
                } else if has_flag("--loopback-only") {
                    Some(false)
                } else {
                    None
                };
                Ok(Self::Enable {
                    host: flag("--host"),
                    port,
                    public_mode,
                    allowed_hosts: multi_flag("--allowed-host"),
                    allowed_origins: multi_flag("--allowed-origin"),
                    json: has_flag("--json"),
                })
            }
            "disable" => Ok(Self::Disable {
                json: has_flag("--json"),
            }),
            "endpoint" => Ok(Self::Endpoint {
                json: has_flag("--json"),
            }),
            "token" => Self::parse_token_subcommand(rest),
            "policy" => Self::parse_policy_subcommand(rest),
            "audit" => {
                let slice = if rest
                    .first()
                    .is_some_and(|sub| sub == "tail" || sub == "list")
                {
                    &rest[1..]
                } else {
                    rest
                };
                let sub_flag = |name: &str| -> Option<String> {
                    slice
                        .iter()
                        .position(|arg| arg == name)
                        .and_then(|idx| slice.get(idx + 1))
                        .cloned()
                };
                let principal_id = sub_flag("--principal")
                    .map(OperatorPrincipalId::parse)
                    .transpose()
                    .map_err(|err| err.message)?;
                let limit = sub_flag("--limit")
                    .map(|raw| {
                        raw.parse::<u32>()
                            .map_err(|_| "--limit must be a positive integer".to_string())
                    })
                    .transpose()?
                    .unwrap_or(50);
                Ok(Self::Audit {
                    principal_id,
                    limit,
                    json: slice.iter().any(|arg| arg == "--json"),
                })
            }
            "call" => {
                let Some(tool_name) = rest
                    .first()
                    .filter(|s| !s.starts_with('-'))
                    .cloned()
                    .or_else(|| flag("--tool"))
                else {
                    return Err(
                        "usage: vibex-server operator call <tool-name> [--args '<json>'] [--endpoint <url>] [--token <secret>]"
                            .to_string(),
                    );
                };
                let args_json = flag("--args")
                    .or_else(|| flag("--json"))
                    .unwrap_or_else(|| "{}".to_string());
                Ok(Self::Call {
                    tool_name,
                    args_json,
                    endpoint: flag("--endpoint"),
                    token: flag("--token"),
                    idempotency_key: flag("--idempotency-key"),
                })
            }
            "mcp-stdio" => Ok(Self::McpStdio {
                endpoint: flag("--endpoint"),
                token: flag("--token"),
            }),
            other => Err(format!("unknown operator command `{other}`")),
        }
    }

    fn parse_token_subcommand(args: &[String]) -> Result<Self, String> {
        let Some(sub) = args.first().map(String::as_str) else {
            return Err(
                "usage: vibex-server operator token <create|rotate|list|revoke>".to_string(),
            );
        };
        let rest = &args[1..];
        let has_flag = |name: &str| rest.iter().any(|arg| arg == name);
        let flag = |name: &str| -> Option<String> {
            rest.iter()
                .position(|arg| arg == name)
                .and_then(|idx| rest.get(idx + 1))
                .cloned()
        };
        let multi_flag = |name: &str| -> Vec<String> {
            let mut values = Vec::new();
            let mut idx = 0;
            while idx < rest.len() {
                if rest[idx] == name {
                    if let Some(val) = rest.get(idx + 1) {
                        for part in val.split(',') {
                            let trimmed = part.trim();
                            if !trimmed.is_empty() {
                                values.push(trimmed.to_string());
                            }
                        }
                    }
                    idx += 2;
                } else {
                    idx += 1;
                }
            }
            values
        };

        match sub {
            "create" | "issue" => {
                let name = flag("--name")
                    .or_else(|| flag("--label"))
                    .ok_or_else(|| "token create requires --name <display-name>".to_string())?;
                let preset = match flag("--preset") {
                    Some(raw) => OperatorPreset::parse(&raw).ok_or_else(|| {
                        format!(
                            "invalid --preset `{raw}`; expected observer, operator, approver, or admin"
                        )
                    })?,
                    None => OperatorPreset::Operator,
                };
                let mut extra_scopes = Vec::new();
                for raw_scope in multi_flag("--scope") {
                    let parsed = OperatorScope::parse(&raw_scope)
                        .ok_or_else(|| format!("unknown operator scope `{raw_scope}`"))?;
                    if !extra_scopes.contains(&parsed) {
                        extra_scopes.push(parsed);
                    }
                }
                let ttl_days = flag("--ttl-days")
                    .map(|raw| {
                        raw.parse::<u32>()
                            .map_err(|_| "--ttl-days must be a positive integer".to_string())
                    })
                    .transpose()?
                    .unwrap_or(30);
                let rate_limit_per_minute = flag("--rate-limit")
                    .map(|raw| {
                        raw.parse::<u32>()
                            .map_err(|_| "--rate-limit must be a positive integer".to_string())
                    })
                    .transpose()?;
                let approval_policy = flag("--policy-json")
                    .map(|raw| {
                        serde_json::from_str::<OperatorApprovalPolicy>(&raw)
                            .map_err(|err| format!("invalid --policy-json: {err}"))
                    })
                    .transpose()?;
                Ok(Self::TokenCreate {
                    name,
                    preset,
                    extra_scopes,
                    ttl_days,
                    workspaces: multi_flag("--workspace"),
                    agents: multi_flag("--agent"),
                    rate_limit_per_minute,
                    webhook_url: flag("--webhook-url"),
                    webhook_secret: flag("--webhook-secret"),
                    approval_policy,
                    json: has_flag("--json"),
                })
            }
            "rotate" => {
                let raw_id = rest
                    .first()
                    .filter(|s| !s.starts_with('-'))
                    .cloned()
                    .or_else(|| flag("--principal"))
                    .ok_or_else(|| "token rotate requires <principal-id>".to_string())?;
                let principal_id = OperatorPrincipalId::parse(raw_id).map_err(|e| e.message)?;
                let overlap_seconds = flag("--overlap-seconds")
                    .map(|raw| {
                        raw.parse::<u32>().map_err(|_| {
                            "--overlap-seconds must be a non-negative integer".to_string()
                        })
                    })
                    .transpose()?
                    .unwrap_or(300);
                let extend_ttl_days = flag("--extend-ttl-days")
                    .map(|raw| {
                        raw.parse::<u32>()
                            .map_err(|_| "--extend-ttl-days must be a positive integer".to_string())
                    })
                    .transpose()?;
                Ok(Self::TokenRotate {
                    principal_id,
                    overlap_seconds,
                    extend_ttl_days,
                    json: has_flag("--json"),
                })
            }
            "list" | "ls" => Ok(Self::TokenList {
                json: has_flag("--json"),
            }),
            "revoke" => {
                let raw_id = rest
                    .first()
                    .filter(|s| !s.starts_with('-'))
                    .cloned()
                    .or_else(|| flag("--principal"))
                    .ok_or_else(|| "token revoke requires <principal-id>".to_string())?;
                let principal_id = OperatorPrincipalId::parse(raw_id).map_err(|e| e.message)?;
                Ok(Self::TokenRevoke {
                    principal_id,
                    json: has_flag("--json"),
                })
            }
            "delete" | "rm" => {
                let raw_id = rest
                    .first()
                    .filter(|s| !s.starts_with('-'))
                    .cloned()
                    .or_else(|| flag("--principal"))
                    .ok_or_else(|| "token delete requires <principal-id>".to_string())?;
                let principal_id = OperatorPrincipalId::parse(raw_id).map_err(|e| e.message)?;
                Ok(Self::TokenDelete {
                    principal_id,
                    json: has_flag("--json"),
                })
            }
            "reveal" | "show" => {
                let raw_id = rest
                    .first()
                    .filter(|s| !s.starts_with('-'))
                    .cloned()
                    .or_else(|| flag("--principal"))
                    .ok_or_else(|| "token reveal requires <principal-id>".to_string())?;
                let principal_id = OperatorPrincipalId::parse(raw_id).map_err(|e| e.message)?;
                Ok(Self::TokenReveal {
                    principal_id,
                    json: has_flag("--json"),
                })
            }
            other => Err(format!("unknown operator token subcommand `{other}`")),
        }
    }

    fn parse_policy_subcommand(args: &[String]) -> Result<Self, String> {
        let Some(sub) = args.first().map(String::as_str) else {
            return Err("usage: vibex-server operator policy set <principal-id> ...".to_string());
        };
        if sub != "set" {
            return Err(format!("unknown operator policy subcommand `{sub}`"));
        }
        let rest = &args[1..];
        let has_flag = |name: &str| rest.iter().any(|arg| arg == name);
        let flag = |name: &str| -> Option<String> {
            rest.iter()
                .position(|arg| arg == name)
                .and_then(|idx| rest.get(idx + 1))
                .cloned()
        };
        let multi_flag = |name: &str| -> Option<Vec<String>> {
            if !rest.iter().any(|arg| arg == name) {
                return None;
            }
            let mut values = Vec::new();
            let mut idx = 0;
            while idx < rest.len() {
                if rest[idx] == name {
                    if let Some(val) = rest.get(idx + 1) {
                        for part in val.split(',') {
                            let trimmed = part.trim();
                            if !trimmed.is_empty() {
                                values.push(trimmed.to_string());
                            }
                        }
                    }
                    idx += 2;
                } else {
                    idx += 1;
                }
            }
            Some(values)
        };

        let raw_id = rest
            .first()
            .filter(|s| !s.starts_with('-'))
            .cloned()
            .or_else(|| flag("--principal"))
            .ok_or_else(|| "policy set requires <principal-id>".to_string())?;
        let principal_id = OperatorPrincipalId::parse(raw_id).map_err(|e| e.message)?;
        let approval_policy = flag("--policy-json")
            .or_else(|| flag("--policy"))
            .map(|raw| {
                serde_json::from_str::<OperatorApprovalPolicy>(&raw)
                    .map_err(|err| format!("invalid --policy-json: {err}"))
            })
            .transpose()?;
        let clear_approval_policy = has_flag("--clear") || has_flag("--clear-policy");
        let rate_limit_per_minute = flag("--rate-limit")
            .map(|raw| {
                raw.parse::<u32>()
                    .map_err(|_| "--rate-limit must be a positive integer".to_string())
            })
            .transpose()?;
        let clear_rate_limit = has_flag("--clear-rate-limit");

        Ok(Self::PolicySet {
            principal_id,
            approval_policy,
            clear_approval_policy,
            workspaces: multi_flag("--workspace"),
            agents: multi_flag("--agent"),
            rate_limit_per_minute,
            clear_rate_limit,
            json: has_flag("--json"),
        })
    }
}

pub fn print_help() {
    println!("  operator <status|enable|disable|endpoint|token|policy|audit|call|mcp-stdio>");
    println!(
        "                                       administer Operator Access, tokens, policies, and MCP"
    );
}

fn pid_is_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        pid > 0 && unsafe { libc::kill(pid as i32, 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        pid > 0
    }
}

fn live_endpoint_for_home(home_dir: &Path) -> Option<String> {
    let record = read_operator_endpoint_file(home_dir)?;
    if pid_is_alive(record.pid) {
        Some(record.endpoint)
    } else {
        None
    }
}

fn open_operator_db(config: &DesktopRuntimeConfig) -> Result<OperatorDb, String> {
    std::fs::create_dir_all(&config.home_dir)
        .map_err(|err| format!("failed to create runtime home directory: {err}"))?;
    OperatorDb::open(&config.database_path).map_err(|err| format!("{}: {}", err.code, err.message))
}

fn resolve_status_snapshot(
    config: &DesktopRuntimeConfig,
    db: &OperatorDb,
) -> Result<OperatorStatusSnapshot, String> {
    let operator_cfg = db
        .load_config()
        .map_err(|err| format!("{}: {}", err.code, err.message))?;
    let endpoint = live_endpoint_for_home(&config.home_dir);
    let active_principals = db
        .count_active_principals(unix_timestamp_ms())
        .map_err(|err| format!("{}: {}", err.code, err.message))?;
    Ok(OperatorStatusSnapshot {
        config: operator_cfg,
        running: endpoint.is_some(),
        endpoint,
        active_principals,
    })
}

fn resolve_bearer_token(explicit: Option<String>) -> Result<String, String> {
    explicit
        .or_else(|| std::env::var("VIBEX_OPERATOR_TOKEN").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "missing operator token; pass --token <secret> or set VIBEX_OPERATOR_TOKEN".to_string()
        })
}

fn resolve_target_endpoint(
    explicit: Option<String>,
    config: &DesktopRuntimeConfig,
    db: &OperatorDb,
) -> Result<String, String> {
    if let Some(url) = explicit
        .or_else(|| std::env::var("VIBEX_OPERATOR_ENDPOINT").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return Ok(url);
    }
    if let Some(live) = live_endpoint_for_home(&config.home_dir) {
        return Ok(live);
    }
    let cfg = db
        .load_config()
        .map_err(|err| format!("{}: {}", err.code, err.message))?;
    if !cfg.enabled {
        return Err(
            "operator access listener is disabled; run `vibex-server operator enable` first"
                .to_string(),
        );
    }
    let host = match cfg.listen_host.as_str() {
        "0.0.0.0" => "127.0.0.1",
        "::" | "[::]" => "[::1]",
        other if other.contains(':') && !other.starts_with('[') => {
            return Ok(format!("http://[{other}]:{}", cfg.listen_port));
        }
        other => other,
    };
    Ok(format!("http://{host}:{}", cfg.listen_port))
}

pub async fn run(config: &DesktopRuntimeConfig, command: OperatorCommand) -> Result<(), String> {
    match command {
        OperatorCommand::Status { json } => {
            let db = open_operator_db(config)?;
            let snapshot = resolve_status_snapshot(config, &db)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&snapshot).map_err(|e| e.to_string())?
                );
            } else {
                println!("enabled={}", snapshot.config.enabled);
                println!("running={}", snapshot.running);
                if let Some(ep) = &snapshot.endpoint {
                    println!("endpoint={ep}");
                }
                println!(
                    "listen={}:{}",
                    snapshot.config.listen_host, snapshot.config.listen_port
                );
                println!("public_mode={}", snapshot.config.public_mode);
                println!("active_principals={}", snapshot.active_principals);
            }
            Ok(())
        }
        OperatorCommand::Enable {
            host,
            port,
            public_mode,
            allowed_hosts,
            allowed_origins,
            json,
        } => {
            let db = open_operator_db(config)?;
            let mut cfg = db
                .load_config()
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            cfg.enabled = true;
            if let Some(h) = host {
                cfg.listen_host = h;
            }
            if let Some(p) = port {
                cfg.listen_port = p;
            }
            if let Some(pm) = public_mode {
                cfg.public_mode = pm;
            }
            if !allowed_hosts.is_empty() {
                cfg.allowed_hosts = allowed_hosts;
            }
            if !allowed_origins.is_empty() {
                cfg.allowed_origins = allowed_origins;
            }
            cfg.validate()
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            let saved = db
                .save_config(&cfg)
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&saved).map_err(|e| e.to_string())?
                );
            } else {
                println!("enabled=true");
                println!("listen={}:{}", saved.listen_host, saved.listen_port);
                println!("public_mode={}", saved.public_mode);
            }
            Ok(())
        }
        OperatorCommand::Disable { json } => {
            let db = open_operator_db(config)?;
            let mut cfg = db
                .load_config()
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            cfg.enabled = false;
            let saved = db
                .save_config(&cfg)
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&saved).map_err(|e| e.to_string())?
                );
            } else {
                println!("enabled=false");
            }
            Ok(())
        }
        OperatorCommand::Endpoint { json } => {
            let db = open_operator_db(config)?;
            let endpoint = resolve_target_endpoint(None, config, &db)?;
            let live = live_endpoint_for_home(&config.home_dir).is_some();
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "endpoint": endpoint,
                        "mcpUrl": format!("{}/operator/mcp", endpoint.trim_end_matches('/')),
                        "toolsBaseUrl": format!("{}/operator/v1/tools", endpoint.trim_end_matches('/')),
                        "running": live,
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!("{endpoint}");
            }
            Ok(())
        }
        OperatorCommand::TokenCreate {
            name,
            preset,
            extra_scopes,
            ttl_days,
            workspaces,
            agents,
            rate_limit_per_minute,
            webhook_url,
            webhook_secret,
            approval_policy,
            json,
        } => {
            let db = open_operator_db(config)?;
            let issued = db
                .issue_token(&OperatorIssueTokenRequest {
                    display_name: name,
                    preset,
                    extra_scopes,
                    custom_scopes: None,
                    ttl_days,
                    workspace_allowlist: workspaces,
                    agent_allowlist: agents,
                    approval_policy,
                    rate_limit_per_minute,
                    webhook_url,
                    webhook_secret,
                })
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&issued).map_err(|e| e.to_string())?
                );
            } else {
                println!("principal_id={}", issued.principal.principal_id);
                println!("token_id={}", issued.token_id);
                println!("display_name={}", issued.principal.display_name);
                println!(
                    "scopes={}",
                    issued
                        .principal
                        .scopes
                        .iter()
                        .map(OperatorScope::as_str)
                        .collect::<Vec<_>>()
                        .join(",")
                );
                println!("expires_at_ms={}", issued.principal.expires_at_ms);
                println!("token_secret={}", issued.secret);
            }
            Ok(())
        }
        OperatorCommand::TokenRotate {
            principal_id,
            overlap_seconds,
            extend_ttl_days,
            json,
        } => {
            let db = open_operator_db(config)?;
            let issued = db
                .rotate_token(&OperatorRotateTokenRequest {
                    principal_id,
                    overlap_seconds,
                    extend_ttl_days,
                })
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&issued).map_err(|e| e.to_string())?
                );
            } else {
                println!("principal_id={}", issued.principal.principal_id);
                println!("token_id={}", issued.token_id);
                println!("overlap_seconds={overlap_seconds}");
                println!("token_secret={}", issued.secret);
                println!("note=previous token expires after overlap window");
            }
            Ok(())
        }
        OperatorCommand::TokenList { json } => {
            let db = open_operator_db(config)?;
            let principals = db
                .list_principals()
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&principals).map_err(|e| e.to_string())?
                );
                return Ok(());
            }
            if principals.is_empty() {
                println!("no operator principals configured");
                return Ok(());
            }
            for p in principals {
                let scopes = p
                    .scopes
                    .iter()
                    .map(OperatorScope::as_str)
                    .collect::<Vec<_>>()
                    .join(",");
                println!(
                    "{}  name={:?}  status={:?}  scopes=[{}]  workspaces={}  agents={}  expires_at_ms={}",
                    p.principal_id,
                    p.display_name,
                    p.status,
                    scopes,
                    p.workspace_allowlist.len(),
                    p.agent_allowlist.len(),
                    p.expires_at_ms
                );
            }
            Ok(())
        }
        OperatorCommand::TokenRevoke { principal_id, json } => {
            let db = open_operator_db(config)?;
            let revoked = db
                .revoke_principal(&principal_id)
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&revoked).map_err(|e| e.to_string())?
                );
            } else {
                println!("revoked_principal={}", revoked.principal_id);
            }
            Ok(())
        }
        OperatorCommand::TokenDelete { principal_id, json } => {
            let db = open_operator_db(config)?;
            let deleted = db
                .delete_principal(&principal_id)
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&deleted).map_err(|e| e.to_string())?
                );
            } else {
                println!("deleted_principal={}", deleted.principal_id);
            }
            Ok(())
        }
        OperatorCommand::TokenReveal { principal_id, json } => {
            let db = open_operator_db(config)?;
            let revealed = db
                .reveal_token_secret(&principal_id)
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&revealed).map_err(|e| e.to_string())?
                );
            } else {
                println!("principal_id={}", revealed.principal_id);
                println!("token_id={}", revealed.token_id);
                println!("token_secret={}", revealed.secret);
            }
            Ok(())
        }
        OperatorCommand::PolicySet {
            principal_id,
            approval_policy,
            clear_approval_policy,
            workspaces,
            agents,
            rate_limit_per_minute,
            clear_rate_limit,
            json,
        } => {
            let db = open_operator_db(config)?;
            let updated = db
                .update_principal(&OperatorUpdatePrincipalRequest {
                    principal_id,
                    display_name: None,
                    scopes: None,
                    workspace_allowlist: workspaces,
                    agent_allowlist: agents,
                    approval_policy,
                    clear_approval_policy,
                    rate_limit_per_minute,
                    clear_rate_limit,
                    webhook_url: None,
                    clear_webhook: false,
                    webhook_secret: None,
                })
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&updated).map_err(|e| e.to_string())?
                );
            } else {
                println!("updated_principal={}", updated.principal_id);
                println!("has_approval_policy={}", updated.approval_policy.is_some());
                println!("workspaces={}", updated.workspace_allowlist.len());
                println!("agents={}", updated.agent_allowlist.len());
            }
            Ok(())
        }
        OperatorCommand::Audit {
            principal_id,
            limit,
            json,
        } => {
            let db = open_operator_db(config)?;
            let records = db
                .list_audit(&OperatorAuditListRequest {
                    principal_id,
                    limit: Some(limit),
                })
                .map_err(|err| format!("{}: {}", err.code, err.message))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&records).map_err(|e| e.to_string())?
                );
                return Ok(());
            }
            if records.is_empty() {
                println!("no operator audit records");
                return Ok(());
            }
            for rec in records {
                println!(
                    "{}  ts={}  outcome={:?}  tool={}  principal={}  duration_ms={}  err={}",
                    rec.audit_id,
                    rec.created_at_ms,
                    rec.outcome,
                    rec.tool_name,
                    rec.principal_id
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "-".to_string()),
                    rec.duration_ms,
                    rec.error_code.as_deref().unwrap_or("-"),
                );
            }
            Ok(())
        }
        OperatorCommand::Call {
            tool_name,
            args_json,
            endpoint,
            token,
            idempotency_key,
        } => {
            let db = open_operator_db(config)?;
            let bearer = resolve_bearer_token(token)?;
            let base_url = resolve_target_endpoint(endpoint, config, &db)?;
            let mut body_val: serde_json::Value = serde_json::from_str(&args_json)
                .map_err(|err| format!("invalid tool JSON arguments: {err}"))?;
            if let Some(idem) = idempotency_key
                && let Some(obj) = body_val.as_object_mut()
            {
                obj.insert(
                    "idempotencyKey".to_string(),
                    serde_json::Value::String(idem),
                );
            }
            let url = format!(
                "{}/operator/v1/tools/{tool_name}",
                base_url.trim_end_matches('/')
            );
            let (status, raw_text) = execute_operator_http_call(
                &url,
                &bearer,
                &body_val,
                MAX_OPERATOR_CLI_RESPONSE_BYTES,
            )
            .await?;
            if let Ok(envelope) = serde_json::from_str::<OperatorHttpEnvelope>(&raw_text) {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&envelope).map_err(|e| e.to_string())?
                );
                if !envelope.ok {
                    let msg = envelope
                        .error
                        .map(|e| format!("{}: {}", e.code, e.message))
                        .unwrap_or_else(|| format!("HTTP {status}"));
                    return Err(msg);
                }
                Ok(())
            } else {
                println!("{raw_text}");
                if !status.is_success() {
                    return Err(format!("operator HTTP request failed with status {status}"));
                }
                Ok(())
            }
        }
        OperatorCommand::McpStdio { endpoint, token } => {
            let bearer = resolve_bearer_token(token)?;
            let explicit_or_env = endpoint
                .or_else(|| std::env::var("VIBEX_OPERATOR_ENDPOINT").ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            if let Some(target) = explicit_or_env {
                return run_mcp_stdio_http_bridge(&target, &bearer)
                    .await
                    .map_err(|err| format!("{}: {}", err.code, err.message));
            }

            if let Some(live) = live_endpoint_for_home(&config.home_dir) {
                return run_mcp_stdio_http_bridge(&live, &bearer)
                    .await
                    .map_err(|err| format!("{}: {}", err.code, err.message));
            }

            if home_lock_is_free(&config.home_dir) {
                let mut embedded_cfg = config.clone();
                embedded_cfg.remote_gateway.service.enabled = false;
                let runtime = DesktopRuntime::start(embedded_cfg)
                    .await
                    .map_err(|err| format!("{}: {}", err.code, err.message))?;
                let result = run_mcp_stdio_in_process(runtime.operator().service(), bearer).await;
                let _ = runtime.shutdown().await;
                return result.map_err(|err| format!("{}: {}", err.code, err.message));
            }

            let db = open_operator_db(config)?;
            let fallback_endpoint = resolve_target_endpoint(None, config, &db)?;
            run_mcp_stdio_http_bridge(&fallback_endpoint, &bearer)
                .await
                .map_err(|err| format!("{}: {}", err.code, err.message))
        }
    }
}

const MAX_OPERATOR_CLI_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const OPERATOR_CLI_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const OPERATOR_CLI_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

fn build_operator_cli_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(OPERATOR_CLI_CONNECT_TIMEOUT)
        .timeout(OPERATOR_CLI_REQUEST_TIMEOUT)
        .build()
        .map_err(|err| format!("failed to build HTTP client: {err}"))
}

async fn read_bounded_operator_cli_text(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    if let Some(content_length) = response.content_length()
        && content_length > max_bytes as u64
    {
        return Err(format!(
            "operator response exceeded {max_bytes}-byte limit (Content-Length: {content_length})"
        ));
    }
    let initial_capacity = response
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map_or(0, |len| len.min(max_bytes).min(64 * 1024));
    let mut bytes = Vec::with_capacity(initial_capacity);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| format!("failed reading operator response: {err}"))?
    {
        if bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|total| total > max_bytes)
        {
            return Err(format!("operator response exceeded {max_bytes}-byte limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()))
}

async fn execute_operator_http_call(
    url: &str,
    bearer: &str,
    body_val: &serde_json::Value,
    max_bytes: usize,
) -> Result<(reqwest::StatusCode, String), String> {
    let client = build_operator_cli_http_client()?;
    let response = client
        .post(url)
        .bearer_auth(bearer)
        .json(body_val)
        .send()
        .await
        .map_err(|err| format!("operator HTTP call to `{url}` failed: {err}"))?;
    let status = response.status();
    if status.is_redirection() {
        return Err(format!(
            "operator HTTP call to `{url}` refused redirect (HTTP {status})"
        ));
    }
    let raw_text = read_bounded_operator_cli_text(response, max_bytes).await?;
    Ok((status, raw_text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{OperatorApprovalDecision, OperatorPrincipalStatus};

    #[test]
    fn cli_parses_enable_token_policy_audit_and_mcp_stdio() {
        let enable = OperatorCommand::parse(&[
            "enable".to_string(),
            "--host".to_string(),
            "0.0.0.0".to_string(),
            "--port".to_string(),
            "9876".to_string(),
            "--public-mode".to_string(),
            "--allowed-host".to_string(),
            "vibex.tailnet.ts.net:9876".to_string(),
        ])
        .expect("enable parses");
        assert_eq!(
            enable,
            OperatorCommand::Enable {
                host: Some("0.0.0.0".to_string()),
                port: Some(9876),
                public_mode: Some(true),
                allowed_hosts: vec!["vibex.tailnet.ts.net:9876".to_string()],
                allowed_origins: Vec::new(),
                json: false,
            }
        );

        let token_create = OperatorCommand::parse(&[
            "token".to_string(),
            "create".to_string(),
            "--name".to_string(),
            "CI Supervisor".to_string(),
            "--preset".to_string(),
            "approver".to_string(),
            "--scope".to_string(),
            "workbench.read".to_string(),
            "--ttl-days".to_string(),
            "14".to_string(),
            "--workspace".to_string(),
            "/srv/repo".to_string(),
            "--agent".to_string(),
            "codex".to_string(),
            "--json".to_string(),
        ])
        .expect("token create parses");
        match token_create {
            OperatorCommand::TokenCreate {
                name,
                preset,
                extra_scopes,
                ttl_days,
                workspaces,
                agents,
                json,
                ..
            } => {
                assert_eq!(name, "CI Supervisor");
                assert_eq!(preset, OperatorPreset::Approver);
                assert_eq!(extra_scopes, vec![OperatorScope::WorkbenchRead]);
                assert_eq!(ttl_days, 14);
                assert_eq!(workspaces, vec!["/srv/repo".to_string()]);
                assert_eq!(agents, vec!["codex".to_string()]);
                assert!(json);
            }
            other => panic!("unexpected parsed command: {other:?}"),
        }

        let stdio = OperatorCommand::parse(&[
            "mcp-stdio".to_string(),
            "--endpoint".to_string(),
            "http://127.0.0.1:8766".to_string(),
        ])
        .expect("mcp-stdio parses");
        assert_eq!(
            stdio,
            OperatorCommand::McpStdio {
                endpoint: Some("http://127.0.0.1:8766".to_string()),
                token: None,
            }
        );
    }

    #[tokio::test]
    async fn cli_enable_token_lifecycle_and_public_mode_guard_work() {
        let dir =
            std::env::temp_dir().join(format!("vibex-operator-cli-test-{}", unix_timestamp_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = DesktopRuntimeConfig::isolated_preview(dir.clone());

        // Refuses non-loopback bind without public_mode + allowed_hosts
        let bad_enable = run(
            &config,
            OperatorCommand::Enable {
                host: Some("0.0.0.0".to_string()),
                port: Some(8766),
                public_mode: None,
                allowed_hosts: Vec::new(),
                allowed_origins: Vec::new(),
                json: true,
            },
        )
        .await;
        assert!(bad_enable.is_err());

        // Loopback enable succeeds
        run(
            &config,
            OperatorCommand::Enable {
                host: Some("127.0.0.1".to_string()),
                port: Some(8766),
                public_mode: None,
                allowed_hosts: Vec::new(),
                allowed_origins: Vec::new(),
                json: true,
            },
        )
        .await
        .expect("loopback enable succeeds");

        let db = OperatorDb::open(&config.database_path).unwrap();
        assert!(db.load_config().unwrap().enabled);

        // Mint, policy-update, rotate, and revoke principal
        let issued = db
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Ops Bot".to_string(),
                preset: OperatorPreset::Approver,
                extra_scopes: Vec::new(),
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec!["/srv/app".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        run(
            &config,
            OperatorCommand::PolicySet {
                principal_id: issued.principal.principal_id.clone(),
                approval_policy: Some(OperatorApprovalPolicy {
                    rules: Vec::new(),
                    default_decision: OperatorApprovalDecision::Escalate,
                    elicitation_decision: OperatorApprovalDecision::Deny,
                }),
                clear_approval_policy: false,
                workspaces: None,
                agents: None,
                rate_limit_per_minute: Some(120),
                clear_rate_limit: false,
                json: true,
            },
        )
        .await
        .expect("policy set succeeds");

        let updated = db
            .get_principal(&issued.principal.principal_id)
            .unwrap()
            .unwrap();
        assert_eq!(updated.rate_limit_per_minute, Some(120));
        assert_eq!(
            updated.approval_policy.unwrap().default_decision,
            OperatorApprovalDecision::Escalate
        );

        run(
            &config,
            OperatorCommand::TokenRevoke {
                principal_id: issued.principal.principal_id.clone(),
                json: true,
            },
        )
        .await
        .expect("revoke succeeds");

        let after_revoke = db
            .get_principal(&issued.principal.principal_id)
            .unwrap()
            .unwrap();
        assert_eq!(after_revoke.status, OperatorPrincipalStatus::Revoked);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn operator_call_refuses_redirects_without_leaking_bearer_token() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let leak_hits = Arc::new(AtomicUsize::new(0));
        let leak_hits_server = Arc::clone(&leak_hits);
        let leak_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let leak_addr = leak_listener.local_addr().unwrap();
        let leak_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = leak_listener.accept().await else {
                    break;
                };
                leak_hits_server.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0_u8; 4096];
                let _ = socket.read(&mut buf).await;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    )
                    .await;
            }
        });

        let redirect_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let redirect_addr = redirect_listener.local_addr().unwrap();
        let redirect_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = redirect_listener.accept().await else {
                    break;
                };
                let mut buf = [0_u8; 4096];
                let _ = socket.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{leak_addr}/leak\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        // Direct HTTP helper refuses redirect without touching leak_addr.
        let err = execute_operator_http_call(
            &format!("http://{redirect_addr}/operator/v1/tools/ping"),
            "vbx_secret_token",
            &serde_json::json!({}),
            MAX_OPERATOR_CLI_RESPONSE_BYTES,
        )
        .await
        .expect_err("redirect response must be refused");
        assert!(
            err.contains("redirect") && err.contains("307"),
            "unexpected redirect error: {err}"
        );
        assert_eq!(
            leak_hits.load(Ordering::SeqCst),
            0,
            "redirect target must never be contacted or receive Authorization header"
        );

        // Full OperatorCommand::Call path also refuses redirect.
        let temp = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_preview(temp.path().to_path_buf());
        let cmd_err = run(
            &config,
            OperatorCommand::Call {
                tool_name: "ping".to_string(),
                args_json: "{}".to_string(),
                endpoint: Some(format!("http://{redirect_addr}")),
                token: Some("vbx_secret_token".to_string()),
                idempotency_key: None,
            },
        )
        .await
        .expect_err("OperatorCommand::Call must refuse redirect");
        assert!(
            cmd_err.contains("redirect") && cmd_err.contains("307"),
            "unexpected command redirect error: {cmd_err}"
        );
        assert_eq!(
            leak_hits.load(Ordering::SeqCst),
            0,
            "OperatorCommand::Call must never forward bearer token across redirects"
        );

        redirect_task.abort();
        leak_task.abort();
    }

    #[tokio::test]
    async fn operator_call_enforces_bounded_response_body_size() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        // 1. Oversized Content-Length is rejected upfront.
        let cl_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let cl_addr = cl_listener.local_addr().unwrap();
        let cl_task = tokio::spawn(async move {
            if let Ok((mut socket, _)) = cl_listener.accept().await {
                let mut req_buf = [0_u8; 4096];
                let _ = socket.read(&mut req_buf).await;
                let body = vec![b'a'; 2048];
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            }
        });

        let cl_err = execute_operator_http_call(
            &format!("http://{cl_addr}/operator/v1/tools/cl"),
            "vbx_test_token",
            &serde_json::json!({}),
            1024,
        )
        .await
        .expect_err("oversized Content-Length must be rejected");
        assert!(
            cl_err.contains("1024-byte limit"),
            "unexpected Content-Length error: {cl_err}"
        );
        cl_task.abort();

        // 2. Oversized chunked stream (no Content-Length) aborts early without draining 64 MiB.
        let bytes_written = Arc::new(AtomicUsize::new(0));
        let bytes_written_server = Arc::clone(&bytes_written);
        let chunked_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let chunked_addr = chunked_listener.local_addr().unwrap();
        let chunked_task = tokio::spawn(async move {
            if let Ok((mut socket, _)) = chunked_listener.accept().await {
                let mut req_buf = [0_u8; 4096];
                let _ = socket.read(&mut req_buf).await;
                let head = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                if socket.write_all(head).await.is_err() {
                    return;
                }
                let payload = vec![b'b'; 64 * 1024];
                let chunk_header = format!("{:x}\r\n", payload.len());
                for _ in 0..1024 {
                    if socket.write_all(chunk_header.as_bytes()).await.is_err()
                        || socket.write_all(&payload).await.is_err()
                        || socket.write_all(b"\r\n").await.is_err()
                    {
                        break;
                    }
                    bytes_written_server.fetch_add(payload.len(), Ordering::SeqCst);
                }
                let _ = socket.write_all(b"0\r\n\r\n").await;
            }
        });

        let chunked_err = execute_operator_http_call(
            &format!("http://{chunked_addr}/operator/v1/tools/chunked"),
            "vbx_test_token",
            &serde_json::json!({}),
            8 * 1024,
        )
        .await
        .expect_err("oversized chunked stream must be rejected");
        assert!(
            chunked_err.contains("8192-byte limit"),
            "unexpected chunked error: {chunked_err}"
        );
        let written = bytes_written.load(Ordering::SeqCst);
        assert!(
            written < 16 * 1024 * 1024,
            "chunked read must stop early without draining 64 MiB, written={written}"
        );
        chunked_task.abort();

        // 3. Chunked response within cap succeeds cleanly.
        let ok_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let ok_addr = ok_listener.local_addr().unwrap();
        let ok_task = tokio::spawn(async move {
            if let Ok((mut socket, _)) = ok_listener.accept().await {
                let mut req_buf = [0_u8; 4096];
                let _ = socket.read(&mut req_buf).await;
                let resp = concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: application/json\r\n",
                    "Transfer-Encoding: chunked\r\n",
                    "Connection: close\r\n\r\n",
                    "7\r\n{\"ok\":t\r\n",
                    "4\r\nrue}\r\n",
                    "0\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let (status, body) = execute_operator_http_call(
            &format!("http://{ok_addr}/operator/v1/tools/ok"),
            "vbx_test_token",
            &serde_json::json!({}),
            1024,
        )
        .await
        .expect("bounded chunked response within cap must succeed");
        assert_eq!(status, reqwest::StatusCode::OK);
        assert_eq!(body, r#"{"ok":true}"#);
        ok_task.abort();
    }
}
