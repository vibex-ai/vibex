//! AI-assisted plugin authoring: starter scaffolding (`native-ui`, `theme`,
//! `mcp-bundle`), built-in `vibex-plugin-dev` Skill, runtime authoring tool
//! specifications/executors, and lightweight `agentTools` MCP bridge projection.
//!
//! Strictly governed by `docs/specs/runtime/plugins.md` §5.4 & §6.4 and
//! `docs/specs/surfaces/plugins.md` §6.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vibex_core::{
    PLUGIN_MANIFEST_SCHEMA_VERSION, PLUGIN_MAX_AGENT_TOOL_NAME_CHARS, PluginCheckReport, PluginId,
    PluginLifecycleState, PluginLocalAttachRequest, PluginManifest, VibexError, VibexResult,
    is_plugin_segment,
};
use vibex_db::PluginRepository;

use crate::plugin::PluginConfigService;
use crate::plugin_publish::build_deterministic_vbxpkg;

/// Canonical identifier for the built-in plugin authoring Skill.
pub const BUILTIN_PLUGIN_DEV_SKILL_ID: &str = "vibex-plugin-dev";

/// Built-in concise authoring Skill seeded into `Create with AI` sessions.
pub const BUILTIN_PLUGIN_DEV_SKILL_MARKDOWN: &str = r#"# Vibex Plugin Development Guide (`vibex-plugin-dev`)

You are authoring a Vibex plugin (`vibex-plugin.v1`).

## Required Package Layout
- `vibex-plugin.json`: canonical manifest (`schemaVersion: "vibex-plugin.v1"`, `id: "<publisher>.<slug>"`, `slug`, `name`, `version`, `minVibexVersion: "0.2.0"`, `publisher`, `license`, `description`, `category`, `contributes`, `capabilities`).
- `README.md`: short user-facing overview and usage guide.
- Native UI plugins (`contributes.views`): JS bundle (`ui/bundle.js`) importing `{ host } from "nsh"` and invoking declared `@vibex/api` RPCs (`vibex.workspace.*`, `vibex.git.*`, `vibex.agent.*`, `vibex.ui.*`, `vibex.theme.*`, `vibex.storage.kv.*`, `vibex.secrets.has`, `vibex.mcp.*`). Never ship raw unsigned `.nshc` bytecode.
- Theme plugins (`contributes.themes`): `vibex-theme-file.v1` JSON with paired light/dark semantic colors meeting ≥ 4.5:1 WCAG AA contrast on all text/background pairs.
- Workflow bundles: `contributes.mcpServers`, `contributes.agentTools`, `contributes.skills`, `contributes.prompts`.

## Authoring Workflow
1. Run `plugin_scaffold` to generate a validated starter folder.
2. Edit files inside the plugin directory; Vibex watches local folders and hot-reloads UI/theme changes automatically.
3. Run `plugin_check` before previewing or publishing to confirm zero hard validation findings.
4. Run `plugin_preview_load` to attach or reload the plugin in local dev mode (permission expansions pause behind explicit user approval).
5. Run `plugin_publish` to prepare a publish draft; Vibex presents the native Publish Confirmation Card using host-held GitHub credentials (never ask the user for raw tokens).
"#;

/// Starter template kinds offered in the `Create with AI` starter dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginStarterTemplate {
    NativeUi,
    Theme,
    McpBundle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginScaffoldRequest {
    pub template: PluginStarterTemplate,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub publisher: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub target_parent_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginScaffoldResult {
    pub directory: String,
    pub plugin_id: PluginId,
    pub manifest: PluginManifest,
    pub check_report: PluginCheckReport,
    pub starter_prompt: String,
}

/// One lightweight plugin `agentTool` projected onto Vibex's internal loopback
/// MCP bridge (`/mcp/vibex/plugins/<slug>`) when `expose_tools_to_agents == true`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExposedPluginAgentTool {
    pub plugin_id: PluginId,
    pub plugin_slug: String,
    pub bridge_path: String,
    pub tool_name: String,
    pub raw_tool_name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Prepared non-executing publish preview returned by `plugin_publish` tool so
/// the host opens the blocking native Publish Confirmation Card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPublishDraftPreview {
    pub source_dir: String,
    pub manifest: PluginManifest,
    pub archive_sha256: String,
    pub archive_bytes: usize,
    pub files: Vec<String>,
    pub check_report: PluginCheckReport,
}

/// Canonical `<slug>_<tool>` MCP tool name capped at 64 ASCII bytes (§5.4).
pub fn canonical_plugin_tool_name(slug: &str, raw_tool: &str) -> String {
    let sanitize = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect()
    };
    let combined = format!("{}_{}", sanitize(slug), sanitize(raw_tool));
    combined
        .chars()
        .take(PLUGIN_MAX_AGENT_TOOL_NAME_CHARS)
        .collect()
}

/// Validates JSON tool call arguments against a lightweight JSON Schema
/// (`type: "object"`, `required`, and `properties.<k>.type`).
pub fn validate_agent_tool_arguments(schema: &Value, args: &Value) -> VibexResult<()> {
    let Some(schema_obj) = schema.as_object() else {
        return Ok(());
    };
    if schema_obj.get("type").and_then(Value::as_str) == Some("object") && !args.is_object() {
        return Err(VibexError::validation(
            "plugin_tool_args_invalid",
            "tool arguments must be a JSON object",
        ));
    }
    let Some(args_obj) = args.as_object() else {
        return Ok(());
    };
    if let Some(required) = schema_obj.get("required").and_then(Value::as_array) {
        for req_key in required.iter().filter_map(Value::as_str) {
            if !args_obj.contains_key(req_key) {
                return Err(VibexError::validation(
                    "plugin_tool_args_invalid",
                    format!("missing required tool argument `{req_key}`"),
                ));
            }
        }
    }
    if let Some(props) = schema_obj.get("properties").and_then(Value::as_object) {
        for (key, prop_schema) in props {
            if let Some(val) = args_obj.get(key)
                && let Some(expected_type) = prop_schema.get("type").and_then(Value::as_str)
            {
                let ok = match expected_type {
                    "string" => val.is_string(),
                    "boolean" => val.is_boolean(),
                    "integer" => val.as_i64().is_some() || val.as_u64().is_some(),
                    "number" => val.is_number(),
                    "array" => val.is_array(),
                    "object" => val.is_object(),
                    _ => true,
                };
                if !ok {
                    return Err(VibexError::validation(
                        "plugin_tool_args_invalid",
                        format!("tool argument `{key}` must be of JSON type `{expected_type}`"),
                    ));
                }
            }
        }
    }
    Ok(())
}

impl PluginConfigService {
    /// Scaffolds a validated starter plugin folder (`native-ui`, `theme`, or
    /// `mcp-bundle`) and returns its `plugin_check` report plus pre-seeded AI
    /// authoring prompt.
    pub fn scaffold_plugin(&self, req: PluginScaffoldRequest) -> VibexResult<PluginScaffoldResult> {
        let slug = req.slug.trim().to_ascii_lowercase();
        if !is_plugin_segment(&slug, 48) {
            return Err(VibexError::validation(
                "plugin_manifest_slug_invalid",
                format!("plugin slug `{slug}` must be lowercase kebab-case (<=48 chars)"),
            ));
        }
        let publisher = req
            .publisher
            .as_deref()
            .map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "local".to_owned());
        if !is_plugin_segment(&publisher, 32) {
            return Err(VibexError::validation(
                "plugin_manifest_publisher_invalid",
                format!("publisher `{publisher}` must be lowercase kebab-case (<=32 chars)"),
            ));
        }
        let plugin_id = PluginId::parse(format!("{publisher}.{slug}"))?;
        let display_name = if req.name.trim().is_empty() {
            slug.replace('-', " ")
        } else {
            req.name.trim().to_owned()
        };
        let description = req
            .description
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| match req.template {
                PluginStarterTemplate::NativeUi => {
                    format!("Interactive Vibex native UI panel for {display_name}")
                }
                PluginStarterTemplate::Theme => {
                    format!("Paired Light and Dark Vibex theme pack for {display_name}")
                }
                PluginStarterTemplate::McpBundle => {
                    format!("Agent skills, prompts, and tools bundle for {display_name}")
                }
            });

        let parent = req
            .target_parent_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.plugins_root().join("dev"));
        let target_dir = parent.join(&slug);
        if target_dir.exists() && fs::read_dir(&target_dir).is_ok_and(|mut it| it.next().is_some())
        {
            return Err(VibexError::conflict(
                "plugin_scaffold_dir_exists",
                format!(
                    "target directory `{}` already exists and is not empty",
                    target_dir.display()
                ),
            ));
        }
        fs::create_dir_all(&target_dir)
            .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

        match req.template {
            PluginStarterTemplate::NativeUi => {
                write_native_ui_starter(
                    &target_dir,
                    &plugin_id,
                    &slug,
                    &publisher,
                    &display_name,
                    &description,
                )?;
            }
            PluginStarterTemplate::Theme => {
                write_theme_starter(
                    &target_dir,
                    &plugin_id,
                    &slug,
                    &publisher,
                    &display_name,
                    &description,
                )?;
            }
            PluginStarterTemplate::McpBundle => {
                write_mcp_bundle_starter(
                    &target_dir,
                    &plugin_id,
                    &slug,
                    &publisher,
                    &display_name,
                    &description,
                )?;
            }
        }

        let check_report = self.check_local_plugin(&target_dir)?;
        if !check_report.valid {
            return Err(VibexError::validation(
                "plugin_scaffold_invalid",
                "generated plugin scaffold failed plugin_check",
            ));
        }
        let manifest = check_report
            .manifest
            .clone()
            .ok_or_else(|| VibexError::validation("plugin_manifest_missing", "manifest missing"))?;

        let starter_prompt = format!(
            "Build and refine the Vibex plugin `{display_name}` (`{plugin_id}`) in `{}` using the `vibex-plugin-dev` guidelines. Run `plugin_check` after edits and preview live changes in Vibex.",
            target_dir.display()
        );

        Ok(PluginScaffoldResult {
            directory: target_dir.to_string_lossy().into_owned(),
            plugin_id,
            manifest,
            check_report,
            starter_prompt,
        })
    }

    /// Prepares a read-only publish preview (`plugin_publish` authoring tool)
    /// without invoking network upload — the host opens the native Publish
    /// Confirmation Card from this payload.
    pub fn prepare_publish_preview(
        &self,
        directory: &Path,
    ) -> VibexResult<PluginPublishDraftPreview> {
        let report = self.check_local_plugin(directory)?;
        let manifest = report.manifest.clone().ok_or_else(|| {
            VibexError::validation(
                "plugin_manifest_invalid",
                "plugin_check failed; resolve manifest findings before publishing",
            )
        })?;
        if !report.valid {
            let first = report
                .findings
                .iter()
                .find(|f| f.severity == vibex_core::PluginCheckSeverity::Error)
                .map(|f| f.message.clone())
                .unwrap_or_else(|| "plugin_check failed".to_owned());
            return Err(VibexError::validation("plugin_manifest_invalid", first));
        }
        let packed = build_deterministic_vbxpkg(directory, &manifest)?;
        Ok(PluginPublishDraftPreview {
            source_dir: directory.to_string_lossy().into_owned(),
            manifest,
            archive_sha256: packed.sha256,
            archive_bytes: packed.bytes.len(),
            files: packed.files,
            check_report: report,
        })
    }

    /// Collects all lightweight `contributes.agentTools` from enabled plugins
    /// whose `expose_tools_to_agents` flag is `true` (respecting the
    /// `hide_from_agents` toggle cleanly without disabling plugin UI/themes).
    pub fn collect_exposed_plugin_agent_tools(&self) -> VibexResult<Vec<ExposedPluginAgentTool>> {
        let conn = self.open_migrated_db()?;
        let plugins = PluginRepository::list_plugins(&conn)?;
        let mut out = Vec::new();
        for plugin in plugins {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled
                || !plugin.expose_tools_to_agents
            {
                continue;
            }
            let bridge_path = format!("/mcp/vibex/plugins/{}", plugin.slug);
            for tool in &plugin.manifest.contributes.agent_tools {
                out.push(ExposedPluginAgentTool {
                    plugin_id: plugin.plugin_id.clone(),
                    plugin_slug: plugin.slug.clone(),
                    bridge_path: bridge_path.clone(),
                    tool_name: canonical_plugin_tool_name(&plugin.slug, &tool.name),
                    raw_tool_name: tool.name.clone(),
                    description: tool.description.clone(),
                    input_schema: tool.input_schema.clone(),
                });
            }
        }
        Ok(out)
    }

    /// Executes one structured runtime plugin authoring tool (`plugin_scaffold`,
    /// `plugin_check`, `plugin_preview_load`, `plugin_publish`, `plugin_mine`).
    pub fn execute_authoring_tool(&self, tool_name: &str, args: Value) -> VibexResult<Value> {
        match tool_name {
            "plugin_scaffold" => {
                let req: PluginScaffoldRequest = serde_json::from_value(args).map_err(|err| {
                    VibexError::validation(
                        "plugin_tool_args_invalid",
                        format!("invalid plugin_scaffold args: {err}"),
                    )
                })?;
                let res = self.scaffold_plugin(req)?;
                serde_json::to_value(res)
                    .map_err(|err| VibexError::storage("plugin_serialize_failed", err.to_string()))
            }
            "plugin_check" => {
                let dir = args
                    .get("directory")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        VibexError::validation(
                            "plugin_tool_args_invalid",
                            "`directory` string is required",
                        )
                    })?;
                let report = self.check_local_plugin(Path::new(dir))?;
                serde_json::to_value(report)
                    .map_err(|err| VibexError::storage("plugin_serialize_failed", err.to_string()))
            }
            "plugin_preview_load" => {
                let dir = args
                    .get("directory")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        VibexError::validation(
                            "plugin_tool_args_invalid",
                            "`directory` string is required",
                        )
                    })?;
                let installed = self.attach_local_plugin(PluginLocalAttachRequest {
                    directory: dir.to_owned(),
                    created_by_session_id: None,
                    approved_permissions: Vec::new(),
                })?;
                serde_json::to_value(installed)
                    .map_err(|err| VibexError::storage("plugin_serialize_failed", err.to_string()))
            }
            "plugin_publish" => {
                let dir = args
                    .get("directory")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        VibexError::validation(
                            "plugin_tool_args_invalid",
                            "`directory` string is required",
                        )
                    })?;
                let preview = self.prepare_publish_preview(Path::new(dir))?;
                Ok(json!({
                    "requiresUserConfirmation": true,
                    "preview": preview
                }))
            }
            "plugin_mine" => {
                let resp = self.list_published_plugins_full()?;
                serde_json::to_value(resp)
                    .map_err(|err| VibexError::storage("plugin_serialize_failed", err.to_string()))
            }
            other => Err(VibexError::validation(
                "plugin_tool_unknown",
                format!("unknown plugin authoring tool `{other}`"),
            )),
        }
    }
}

fn write_native_ui_starter(
    dir: &Path,
    plugin_id: &PluginId,
    slug: &str,
    publisher: &str,
    name: &str,
    description: &str,
) -> VibexResult<()> {
    fs::create_dir_all(dir.join("ui"))
        .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;
    fs::create_dir_all(dir.join("assets"))
        .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    let manifest = json!({
        "schemaVersion": PLUGIN_MANIFEST_SCHEMA_VERSION,
        "id": plugin_id.as_str(),
        "slug": slug,
        "name": name,
        "version": "0.1.0",
        "minVibexVersion": "0.2.0",
        "nshRuntimeVersion": "0.11.0",
        "publisher": publisher,
        "license": "MIT",
        "description": description,
        "category": "native_ui",
        "icon": "assets/icon.svg",
        "contributes": {
            "views": [{
                "id": "panel",
                "title": name,
                "slot": "right_rail",
                "entry": "ui/bundle.js",
                "supportsCompactMobile": true
            }]
        },
        "capabilities": {
            "workspace": ["read"],
            "storage": true,
            "notifications": true
        }
    });
    fs::write(
        dir.join("vibex-plugin.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    let bundle_js = format!(
        r#"import {{ host }} from "nsh";

// Starter sandboxed nsh(js) plugin bundle for {name}.
async function init() {{
  const ws = await host.call("vibex.workspace.activeWorkspace", {{}});
  await host.call("vibex.storage.kv.set", {{
    key: "lastOpened",
    value: {{ workspace: ws ? ws.projectName : null, version: host.params.version }}
  }});
}}

host.on("visibility", (state) => {{
  if (state === "visible") {{
    init().catch(() => {{}});
  }}
}});

init().catch(() => {{}});
"#
    );
    fs::write(dir.join("ui/bundle.js"), bundle_js)
        .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    let icon_svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="3" y="3" width="18" height="18" rx="4"/><path d="M8 12h8M12 8v8"/></svg>"#;
    fs::write(dir.join("assets/icon.svg"), icon_svg)
        .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    fs::write(
        dir.join("README.md"),
        format!("# {name}\n\n{description}\n\n## Development\n\nEdit `ui/bundle.js` and `vibex-plugin.json`; Vibex watches this folder and hot-reloads changes automatically.\n"),
    )
    .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;
    Ok(())
}

fn write_theme_starter(
    dir: &Path,
    plugin_id: &PluginId,
    slug: &str,
    publisher: &str,
    name: &str,
    description: &str,
) -> VibexResult<()> {
    fs::create_dir_all(dir.join("themes"))
        .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    let theme_rel = format!("themes/{slug}.json");
    let manifest = json!({
        "schemaVersion": PLUGIN_MANIFEST_SCHEMA_VERSION,
        "id": plugin_id.as_str(),
        "slug": slug,
        "name": name,
        "version": "0.1.0",
        "minVibexVersion": "0.2.0",
        "publisher": publisher,
        "license": "MIT",
        "description": description,
        "category": "theme",
        "contributes": {
            "themes": [{
                "path": theme_rel
            }]
        },
        "capabilities": {
            "theme": ["provide"]
        }
    });
    fs::write(
        dir.join("vibex-plugin.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    // Paired WCAG AA (>= 4.5:1) Light & Dark theme pack using canonical
    // kebab-case semantic roles matching `crates/vibex-ui/theme/tokens.json`.
    let theme_json = json!({
        "schemaVersion": "vibex-theme-file.v1",
        "themes": [
            {
                "id": format!("{slug}-light"),
                "name": format!("{name} Light"),
                "mode": "light",
                "semanticColors": {
                    "background": "#f8f9fb",
                    "foreground": "#111827",
                    "primary": "#1d4ed8",
                    "primary-foreground": "#ffffff",
                    "secondary": "#eef2f7",
                    "secondary-foreground": "#1f2937",
                    "muted": "#f1f5f9",
                    "muted-foreground": "#475569",
                    "border": "#d6dde8"
                }
            },
            {
                "id": format!("{slug}-dark"),
                "name": format!("{name} Dark"),
                "mode": "dark",
                "semanticColors": {
                    "background": "#0f141c",
                    "foreground": "#f3f6fc",
                    "primary": "#60a5fa",
                    "primary-foreground": "#0b1220",
                    "secondary": "#18202c",
                    "secondary-foreground": "#e5ecf7",
                    "muted": "#161d28",
                    "muted-foreground": "#94a3b8",
                    "border": "#263244"
                }
            }
        ]
    });
    fs::write(
        dir.join(&theme_rel),
        serde_json::to_string_pretty(&theme_json).unwrap(),
    )
    .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    fs::write(
        dir.join("README.md"),
        format!("# {name}\n\n{description}\n\nEdit `{theme_rel}` to customize Light and Dark palette tokens. Changes hot-reload automatically without restarting Vibex.\n"),
    )
    .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;
    Ok(())
}

fn write_mcp_bundle_starter(
    dir: &Path,
    plugin_id: &PluginId,
    slug: &str,
    publisher: &str,
    name: &str,
    description: &str,
) -> VibexResult<()> {
    fs::create_dir_all(dir.join("skills"))
        .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;
    fs::create_dir_all(dir.join("prompts"))
        .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    let skill_rel = format!("skills/{slug}.md");
    let prompt_rel = "prompts/workflow.md";
    let manifest = json!({
        "schemaVersion": PLUGIN_MANIFEST_SCHEMA_VERSION,
        "id": plugin_id.as_str(),
        "slug": slug,
        "name": name,
        "version": "0.1.0",
        "minVibexVersion": "0.2.0",
        "publisher": publisher,
        "license": "MIT",
        "description": description,
        "category": "mcp_bundle",
        "contributes": {
            "skills": [skill_rel],
            "prompts": [prompt_rel],
            "agentTools": [{
                "name": "summarize_status",
                "description": format!("Summarize workflow status for {name}"),
                "inputSchema": {
                    "type": "object",
                    "required": ["scope"],
                    "properties": {
                        "scope": { "type": "string" }
                    }
                }
            }]
        },
        "capabilities": {
            "workspace": ["read"]
        }
    });
    fs::write(
        dir.join("vibex-plugin.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    fs::write(
        dir.join(&skill_rel),
        format!("# {name} Skill\n\nUse this workflow guide when assisting with {name} tasks.\n"),
    )
    .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    fs::write(
        dir.join(prompt_rel),
        format!("# {name} Workflow Prompt\n\nInspect the active workspace and report actionable next steps.\n"),
    )
    .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;

    fs::write(
        dir.join("README.md"),
        format!("# {name}\n\n{description}\n\nIncludes reusable Agent skills, prompts, and lightweight tools.\n"),
    )
    .map_err(|err| VibexError::storage("plugin_scaffold_failed", err.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::PluginToolsExposedRequest;

    fn home_tmp_dir(prefix: &str) -> tempfile::TempDir {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(base)
            .expect("tempdir")
    }

    #[test]
    fn all_three_starter_templates_scaffold_and_pass_plugin_check() {
        let dir = home_tmp_dir("vibex-scaffold-");
        let home = dir.path().join("home");
        let db_path = home.join("vibex.db");
        fs::create_dir_all(&home).expect("home");
        let service = PluginConfigService::new(&home, &db_path);

        for (template, slug, name) in [
            (PluginStarterTemplate::NativeUi, "ui-starter", "UI Starter"),
            (PluginStarterTemplate::Theme, "ink-theme", "Ink Theme"),
            (PluginStarterTemplate::McpBundle, "ops-kit", "Ops Kit"),
        ] {
            let res = service
                .scaffold_plugin(PluginScaffoldRequest {
                    template,
                    slug: slug.to_owned(),
                    name: name.to_owned(),
                    publisher: Some("acme".to_owned()),
                    description: None,
                    target_parent_dir: Some(dir.path().to_string_lossy().into_owned()),
                })
                .expect("scaffold should pass plugin_check");
            assert!(res.check_report.valid);
            assert_eq!(res.manifest.slug, slug);
        }
    }

    #[test]
    fn agent_tools_bridge_prefixes_names_validates_schema_and_respects_hide_toggle() {
        let dir = home_tmp_dir("vibex-agent-tools-");
        let home = dir.path().join("home");
        let db_path = home.join("vibex.db");
        fs::create_dir_all(&home).expect("home");
        let service = PluginConfigService::new(&home, &db_path);

        let scaffold = service
            .scaffold_plugin(PluginScaffoldRequest {
                template: PluginStarterTemplate::McpBundle,
                slug: "ops-kit".to_owned(),
                name: "Ops Kit".to_owned(),
                publisher: Some("local".to_owned()),
                description: None,
                target_parent_dir: Some(dir.path().to_string_lossy().into_owned()),
            })
            .expect("scaffold");
        let installed = service
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: scaffold.directory.clone(),
                created_by_session_id: None,
                approved_permissions: vec!["workspace.read".to_owned()],
            })
            .expect("attach");

        let tools = service
            .collect_exposed_plugin_agent_tools()
            .expect("collect tools");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].tool_name, "ops-kit_summarize_status");
        assert_eq!(tools[0].bridge_path, "/mcp/vibex/plugins/ops-kit");

        // Validate arguments against schema
        assert!(
            validate_agent_tool_arguments(&tools[0].input_schema, &json!({ "scope": "ci" }))
                .is_ok()
        );
        assert!(validate_agent_tool_arguments(&tools[0].input_schema, &json!({})).is_err());
        assert!(
            validate_agent_tool_arguments(&tools[0].input_schema, &json!({ "scope": 123 }))
                .is_err()
        );

        // Toggle `expose_to_agents = false` hides tools immediately
        service
            .set_plugin_tools_exposed(PluginToolsExposedRequest {
                plugin_id: installed.plugin_id.clone(),
                expose_to_agents: false,
            })
            .expect("hide tools");
        let hidden = service
            .collect_exposed_plugin_agent_tools()
            .expect("collect hidden");
        assert!(hidden.is_empty());

        // Authoring tool `plugin_publish` returns confirmation preview without uploading
        let preview = service
            .execute_authoring_tool("plugin_publish", json!({ "directory": scaffold.directory }))
            .expect("publish preview");
        assert_eq!(preview["requiresUserConfirmation"], json!(true));
        assert!(preview["preview"]["archiveSha256"].as_str().is_some());
    }
}
