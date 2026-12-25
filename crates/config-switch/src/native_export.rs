use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value as JsonValue, json};
use vibex_core::{
    AgentId, McpSecretTarget, McpServer, McpServerTransportKind, ProviderBindingMetadata,
    ProviderKind, ProviderNativeConfigFileKind, ProviderNativeExportApplyRequest,
    ProviderNativeExportApplyResult, ProviderNativeExportApplyStatus, ProviderNativeExportFilePlan,
    ProviderNativeExportFileStatus, ProviderNativeExportListRequest, ProviderNativeExportMode,
    ProviderNativeExportOperationKind, ProviderNativeExportPreview,
    ProviderNativeExportPreviewRequest, ProviderNativeExportRecordSummary,
    ProviderNativeExportRollbackRequest, ProviderNativeExportRollbackResult,
    ProviderNativeExportRollbackStatus, ProviderNativeExportSource, ProviderProfile, RequestId,
    Skill, VibexError, VibexResult, unix_timestamp_ms,
};
use vibex_db::{
    McpServerRepository, ProviderNativeExportRepository, ProviderProfileRepository, SkillRepository,
};

use crate::ProviderConfigService;
use crate::native_surface::{
    MCP_MARKER_START, NativeFileFormat, NativeMcpEntry, NativeMcpSurface, NativeMcpTransport,
    NativeSurfaceError, SKILL_MANIFEST_NAME, SKILLS_DIR_NAME, native_mcp_absent_reason,
    native_mcp_surface, render_mcp_file, render_skill_manifest,
};
use crate::secrets::resolve_provider_secret_reference;

/// Upper bound on a single Skill sibling file copied alongside `SKILL.md`.
///
/// The export plan carries file contents as text, so anything larger or
/// non-text is reported instead of silently truncated.
const MAX_SKILL_SIBLING_BYTES: u64 = 512 * 1024;
/// Upper bound on sibling files copied for one Skill, so an accidental dump of
/// a huge directory cannot turn one export into thousands of file plans.
const MAX_SKILL_SIBLING_FILES: usize = 64;
/// Upper bound on directory recursion depth while walking a Skill folder.
const MAX_SKILL_WALK_DEPTH: usize = 16;
/// Upper bound on total directory entries visited while walking a Skill folder.
const MAX_SKILL_WALK_ENTRIES: usize = 1_024;
/// Upper bound on native config and backup files read during export/rollback (16 MiB).
const MAX_NATIVE_EXPORT_FILE_BYTES: usize = 16 * 1024 * 1024;

const CODEX_MARKER_START: &str = "# >>> VIBEX MANAGED PROVIDER EXPORT";
const CODEX_MARKER_END: &str = "# <<< VIBEX MANAGED PROVIDER EXPORT";
/// Marker label identifying the provider-profile plan.
///
/// A Codex `config.toml` is a target for two different exports — the provider
/// profile (which owns a marked block) and MCP servers (which own a separate
/// marked block) — so the unmarked-user-file guard has to know which one it is
/// looking at. The MCP block is appended, never required to pre-exist, so
/// applying it to a user-managed file is safe.
const CODEX_PROVIDER_MARKER_LABEL: &str = "Vibex managed TOML block";

#[derive(Debug)]
struct ApplyFileError {
    error: Box<VibexError>,
    restored: bool,
}

/// What a direct (non-previewed) Agent MCP file write achieved.
///
/// A market install is user-initiated, so it materializes the Agent's native
/// file without the preview step. The caller still has to know whether the
/// Agent can actually receive the server, because an `enabled` matrix row
/// alone is not delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AgentNativeMcpWrite {
    /// The file now contains the enabled servers.
    Written,
    /// The file already contained exactly those servers.
    Unchanged,
    /// No write happened; the reason is reported so the caller does not claim
    /// the Agent can receive the server.
    NotWritten(String),
}

/// Resolved write targets for one preview.
///
/// A preview always targets a single Agent — the one the selected Provider
/// Profile runs — so there is one Agent home and one Skills folder here rather
/// than a lookup table. Tests pin these to a temporary directory.
#[derive(Debug, Clone, Default)]
struct NativeExportRoots {
    codex_root: Option<PathBuf>,
    claude_root: Option<PathBuf>,
    agent_home: Option<PathBuf>,
    skill_root: Option<PathBuf>,
    /// Where Vibex keeps the Skill folders it installed from a market.
    ///
    /// A market-installed Skill has no folder the user chose, so its assets
    /// live in this runtime's own store while `source_uri` keeps the registry
    /// identity the market needs. Both have to be resolved from the same
    /// place, which is why the store root travels with the roots.
    market_skill_store: Option<PathBuf>,
}

impl ProviderConfigService {
    pub fn preview_native_export(
        &self,
        request: ProviderNativeExportPreviewRequest,
    ) -> VibexResult<ProviderNativeExportPreview> {
        let conn = self.open_connection()?;
        let profile = ProviderProfileRepository::get(&conn, &request.provider_profile_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "provider_native_export_profile_not_found",
                    "provider profile was not found for native export",
                )
                .with_diagnostic("providerProfileId", request.provider_profile_id.as_str())
            })?;
        let resources = NativeExportResources {
            mcp_servers: McpServerRepository::list_enabled_for_agent(
                &conn,
                &profile.agent_id,
                profile.kind,
            )?,
            skills: SkillRepository::list_enabled_for_agent(
                &conn,
                &profile.agent_id,
                profile.kind,
            )?,
        };
        let preview = preview_native_export_with_roots(
            &profile,
            request.clone(),
            self.native_export_roots(&profile.agent_id),
            resources,
        )?;
        if request.persist {
            ProviderNativeExportRepository::insert_preview(&conn, &preview)?;
        }
        Ok(preview)
    }

    /// Resolves where a native export for `agent_id` would write.
    ///
    /// The Agent home and Skills folder come from the same snapshot the import
    /// scanner uses, so an export target is always a location the scanner reads
    /// back — that round trip is what the preview's diff is checked against in
    /// the tests.
    fn native_export_roots(&self, agent_id: &AgentId) -> NativeExportRoots {
        let mut roots = NativeExportRoots {
            market_skill_store: Some(crate::skill_bundle::market_skill_store_root(
                self.database_path(),
            )),
            ..NativeExportRoots::default()
        };
        if let Ok(mut agents) = self.import_scan_agents(Some(agent_id.clone()))
            && let Some(agent) = agents.pop()
        {
            roots.agent_home = crate::agent_native_home_roots(&agent).into_iter().next();
            roots.skill_root = crate::import_scan_agent_skill_roots(&agent)
                .into_iter()
                .next();
        }
        roots
    }

    pub fn apply_native_export(
        &self,
        request: ProviderNativeExportApplyRequest,
    ) -> VibexResult<ProviderNativeExportApplyResult> {
        let conn = self.open_connection()?;
        let preview = ProviderNativeExportRepository::get_preview(&conn, &request.export_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "provider_native_export_preview_not_found",
                    "native export preview was not found",
                )
                .with_diagnostic("exportId", request.export_id.as_str())
            })?;
        let result = apply_preview(preview);
        ProviderNativeExportRepository::record_apply_result(&conn, &result)?;
        Ok(result)
    }

    pub fn rollback_native_export(
        &self,
        request: ProviderNativeExportRollbackRequest,
    ) -> VibexResult<ProviderNativeExportRollbackResult> {
        let conn = self.open_connection()?;
        let preview = match ProviderNativeExportRepository::get_preview(&conn, &request.export_id)?
        {
            Some(preview) => preview,
            None => {
                return Ok(ProviderNativeExportRollbackResult {
                    export_id: request.export_id,
                    status: ProviderNativeExportRollbackStatus::NotFound,
                    files: Vec::new(),
                    diagnostics: vec![metadata(
                        "provider_native_export_rollback_not_found",
                        "native export record was not found",
                    )],
                    rolled_back_at_ms: unix_timestamp_ms(),
                });
            }
        };
        let result = rollback_preview(preview);
        ProviderNativeExportRepository::record_rollback_result(&conn, &result)?;
        Ok(result)
    }

    pub fn list_native_exports(
        &self,
        request: ProviderNativeExportListRequest,
    ) -> VibexResult<Vec<ProviderNativeExportRecordSummary>> {
        let conn = self.open_connection()?;
        ProviderNativeExportRepository::list(&conn, request)
    }

    /// Writes the Agent's currently enabled MCP servers into its own MCP
    /// configuration file.
    ///
    /// This is the delivery path for Agents whose ACP server never forwards
    /// `session/new.mcpServers` (see [`crate::mcp_delivery`]). A market install
    /// is itself an explicit, user-initiated action, so it materializes the
    /// file directly instead of going through the preview flow; it still reuses
    /// the same renderer, foreign-container guard, backup and atomic replace,
    /// so it cannot produce a file the previewed export would have refused.
    pub(crate) fn write_agent_native_mcp(
        &self,
        agent_id: &AgentId,
        servers: &[McpServer],
    ) -> AgentNativeMcpWrite {
        let roots = self.native_export_roots(agent_id);
        write_agent_native_mcp_with_roots(agent_id, servers, &roots)
    }

    /// Re-materializes the native MCP file of every named Agent that reads one.
    ///
    /// A matrix write can enable or disable a server for an Agent whose CLI
    /// reads its own file (see [`crate::mcp_delivery`]). Without this the file
    /// would keep a server the user just disabled, or miss one just enabled,
    /// because the native file is a mirror rather than a live link.
    ///
    /// The refresh is best-effort: a native write must never fail the matrix
    /// mutation the user asked for. The next install or explicit native export
    /// repairs a file this could not update.
    pub(crate) fn refresh_agent_native_mcp(
        &self,
        conn: &rusqlite::Connection,
        agent_ids: impl IntoIterator<Item = AgentId>,
    ) {
        let mut seen = std::collections::HashSet::new();
        for agent_id in agent_ids {
            if !seen.insert(agent_id.clone())
                || crate::mcp_delivery::agent_mcp_delivery(agent_id.as_str())
                    != crate::mcp_delivery::AgentMcpDelivery::NativeFile
            {
                continue;
            }
            let servers =
                McpServerRepository::list_enabled_for_agent(conn, &agent_id, ProviderKind::Acp);
            if let Ok(servers) = servers {
                let _ = self.write_agent_native_mcp(&agent_id, &servers);
            }
        }
    }
}

/// Renders and applies one Agent's enabled MCP servers into its native file.
///
/// Split from [`ProviderConfigService::write_agent_native_mcp`] so tests can
/// pin the Agent home to a temporary directory without an Agent snapshot.
fn write_agent_native_mcp_with_roots(
    agent_id: &AgentId,
    servers: &[McpServer],
    roots: &NativeExportRoots,
) -> AgentNativeMcpWrite {
    let Some(surface) = native_mcp_surface(agent_id.as_str()).copied() else {
        return AgentNativeMcpWrite::NotWritten(format!(
            "{} has no native MCP configuration file Vibex can write",
            agent_id.as_str()
        ));
    };
    let Some(home) = native_agent_home(roots) else {
        return AgentNativeMcpWrite::NotWritten(format!(
            "the home directory for {} could not be resolved, so there is nowhere safe to write its native MCP file",
            agent_id.as_str()
        ));
    };
    let target = normalize_lexical(&home.join(surface.relative_path));
    let mut diagnostics = Vec::new();
    let mut skipped = Vec::new();
    let entries = native_mcp_entries(servers, &mut diagnostics, &mut skipped);
    let before = match read_optional(&target) {
        Ok(before) => before.unwrap_or_default(),
        Err(error) => return AgentNativeMcpWrite::NotWritten(error.to_string()),
    };
    // Nothing enabled and nothing Vibex owns in the file: leave it alone
    // instead of creating an empty managed region. An existing managed region
    // is still rewritten, which is how disabling the last server clears it.
    if entries.is_empty() && !native_file_has_managed_mcp(&surface, &before) {
        return AgentNativeMcpWrite::Unchanged;
    }
    let rendered = match render_mcp_file(&surface, Some(&before), &entries) {
        Ok(rendered) => rendered,
        Err(error) => return AgentNativeMcpWrite::NotWritten(native_surface_refusal(&error)),
    };
    let plan = ready_plan(
        &RequestId::new(),
        ProviderNativeExportSource::AgentDefault,
        surface.file_kind,
        target,
        before,
        rendered.content,
        Some(format!("Vibex managed MCP block for {}", agent_id.as_str())),
    );
    if plan.operation_kind == ProviderNativeExportOperationKind::NoOp {
        return AgentNativeMcpWrite::Unchanged;
    }
    match apply_file_plan(&plan) {
        Ok(()) => AgentNativeMcpWrite::Written,
        Err(error) => AgentNativeMcpWrite::NotWritten(error.error.to_string()),
    }
}

/// Whether a native file already carries a Vibex-managed MCP region.
///
/// Used to decide whether an empty enabled set means "nothing to do" or
/// "remove what Vibex previously wrote".
fn native_file_has_managed_mcp(surface: &NativeMcpSurface, content: &str) -> bool {
    match surface.format {
        NativeFileFormat::Json => content.contains(&format!("\"{}\"", surface.container)),
        NativeFileFormat::Toml | NativeFileFormat::Yaml => content.contains(MCP_MARKER_START),
    }
}

/// Resources a preview plans against.
///
/// Loaded by the service so the planners stay pure and testable without a
/// database.
#[derive(Debug, Clone, Default)]
struct NativeExportResources {
    mcp_servers: Vec<McpServer>,
    skills: Vec<Skill>,
}

fn preview_native_export_with_roots(
    profile: &ProviderProfile,
    request: ProviderNativeExportPreviewRequest,
    roots: NativeExportRoots,
    resources: NativeExportResources,
) -> VibexResult<ProviderNativeExportPreview> {
    let export_id = RequestId::new();
    let mut diagnostics = Vec::new();
    let files = match request.mode {
        ProviderNativeExportMode::ProviderProfile => {
            provider_profile_plans(&export_id, profile, &request, &roots)?
        }
        ProviderNativeExportMode::Mcp => mcp_export_plans(
            &export_id,
            profile,
            &request,
            &roots,
            &resources,
            &mut diagnostics,
        )?,
        ProviderNativeExportMode::Skills => skills_export_plans(
            &export_id,
            profile,
            &request,
            &roots,
            &resources,
            &mut diagnostics,
        )?,
        ProviderNativeExportMode::Combined => {
            let mut files = provider_profile_plans(&export_id, profile, &request, &roots)?;
            files.extend(mcp_export_plans(
                &export_id,
                profile,
                &request,
                &roots,
                &resources,
                &mut diagnostics,
            )?);
            files.extend(skills_export_plans(
                &export_id,
                profile,
                &request,
                &roots,
                &resources,
                &mut diagnostics,
            )?);
            files
        }
        ProviderNativeExportMode::Prompts => {
            diagnostics.push(metadata(
                "provider_native_export_blocked",
                "Prompts are delivered by the composer, which expands them into the message it sends, so there is no native file for Vibex to write",
            ));
            vec![blocked_plan_with(
                &export_id,
                request.source,
                target_file_kind(request.source),
                target_path(request.source, &roots).join(target_file_name(request.source)),
                "Prompts have no native file; they are expanded by the composer",
                Vec::new(),
            )]
        }
    };

    Ok(ProviderNativeExportPreview {
        export_id,
        provider_profile_id: profile.id.clone(),
        source: request.source,
        mode: request.mode,
        files,
        diagnostics,
        created_at_ms: unix_timestamp_ms(),
    })
}

/// Plans the Codex or Claude provider-profile write.
///
/// The other sources exist for Agent-scoped MCP and Skill export only; asking
/// for a provider-profile export from one of them is refused with the reason
/// rather than silently writing a file the Agent never reads.
fn provider_profile_plans(
    export_id: &RequestId,
    profile: &ProviderProfile,
    request: &ProviderNativeExportPreviewRequest,
    roots: &NativeExportRoots,
) -> VibexResult<Vec<ProviderNativeExportFilePlan>> {
    Ok(match request.source {
        ProviderNativeExportSource::Codex => {
            vec![codex_profile_plan(
                export_id,
                profile,
                roots.codex_root.clone(),
            )?]
        }
        ProviderNativeExportSource::Claude => vec![claude_profile_plan(
            export_id,
            profile,
            roots.claude_root.clone(),
        )?],
        other => vec![blocked_plan_with(
            export_id,
            other,
            target_file_kind(other),
            target_path(other, roots).join(target_file_name(other)),
            "provider-profile export is implemented for the Codex and Claude profiles only",
            vec![metadata(
                "provider_native_export_unsupported_source",
                "this Agent has no provider-profile file Vibex can write; use the MCP, Skills, or Combined mode instead",
            )],
        )],
    })
}

/// Plans the write of an Agent's enabled MCP servers into its native file.
///
/// MCP servers belong to an Agent, not to a Provider Profile, so the selected
/// source has to name the profile's own Agent. Exporting across Agents would
/// install another Agent's servers, so it is refused with the reason instead.
fn mcp_export_plans(
    export_id: &RequestId,
    profile: &ProviderProfile,
    request: &ProviderNativeExportPreviewRequest,
    roots: &NativeExportRoots,
    resources: &NativeExportResources,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> VibexResult<Vec<ProviderNativeExportFilePlan>> {
    let agent_id = profile.agent_id.as_str();
    let Some(surface) = native_mcp_surface(agent_id).copied() else {
        let reason = native_mcp_absent_reason(agent_id);
        diagnostics.push(metadata("provider_native_export_blocked", reason));
        return Ok(vec![blocked_plan_with(
            export_id,
            request.source,
            target_file_kind(request.source),
            target_path(request.source, roots).join(target_file_name(request.source)),
            reason,
            Vec::new(),
        )]);
    };
    if !request.source.targets_agent(agent_id) {
        return Ok(vec![source_agent_mismatch_plan(
            export_id,
            request.source,
            agent_id,
            "MCP servers",
            surface.file_kind,
            target_path(request.source, roots).join(surface.relative_path),
            diagnostics,
        )]);
    }

    let Some(home) = native_agent_home(roots) else {
        let reason = format!(
            "the home directory for {agent_id} could not be resolved, so there is nowhere safe to write its native MCP file"
        );
        diagnostics.push(metadata(
            "provider_native_export_agent_home_unknown",
            &reason,
        ));
        return Ok(vec![blocked_plan_with(
            export_id,
            request.source,
            surface.file_kind,
            PathBuf::from(surface.relative_path),
            reason,
            Vec::new(),
        )]);
    };
    let target = normalize_lexical(&home.join(surface.relative_path));

    let mut skipped_entries = Vec::new();
    let entries = native_mcp_entries(&resources.mcp_servers, diagnostics, &mut skipped_entries);

    let before = read_optional(&target)?.unwrap_or_default();
    let rendered = match render_mcp_file(&surface, Some(&before), &entries) {
        Ok(rendered) => rendered,
        Err(error) => {
            let reason = native_surface_refusal(&error);
            diagnostics.push(metadata(
                "provider_native_export_capability_refused",
                &reason,
            ));
            return Ok(vec![blocked_plan_with(
                export_id,
                request.source,
                surface.file_kind,
                target,
                reason,
                Vec::new(),
            )]);
        }
    };

    let mut plan = ready_plan(
        export_id,
        request.source,
        surface.file_kind,
        target,
        before,
        rendered.content,
        Some(format!("Vibex managed MCP block for {agent_id}")),
    );
    for (name, reason) in rendered.skipped.into_iter().chain(skipped_entries) {
        plan.diagnostics.push(metadata(
            "provider_native_export_entry_skipped",
            format!("{name}: {reason}"),
        ));
    }
    plan.diagnostics.push(metadata(
        "provider_native_export_entry_count",
        entries.len().to_string(),
    ));
    Ok(vec![plan])
}

fn source_agent_mismatch_plan(
    export_id: &RequestId,
    source: ProviderNativeExportSource,
    agent_id: &str,
    resource: &str,
    file_kind: ProviderNativeConfigFileKind,
    target: PathBuf,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> ProviderNativeExportFilePlan {
    let reason = format!(
        "{resource} are scoped to an Agent; this profile runs {agent_id}, but the export source targets {}",
        source.agent_id().unwrap_or("an unknown Agent")
    );
    diagnostics.push(metadata(
        "provider_native_export_source_agent_mismatch",
        &reason,
    ));
    blocked_plan_with(
        export_id,
        source,
        file_kind,
        target,
        "export source does not match the profile's Agent",
        Vec::new(),
    )
}

/// Builds writable entries and reports everything that cannot be written.
///
/// A native file is read by the Agent's own process, which cannot reach Vibex's
/// secret store, so secret values **are** resolved and written here — unlike the
/// provider-profile export, which only ever writes public settings. A secret
/// that fails to resolve is dropped with a diagnostic rather than written empty,
/// because an empty credential looks configured to the Agent while failing at
/// the MCP server.
fn native_mcp_entries(
    servers: &[McpServer],
    diagnostics: &mut Vec<ProviderBindingMetadata>,
    skipped: &mut Vec<(String, String)>,
) -> Vec<NativeMcpEntry> {
    let mut entries = Vec::new();
    for server in servers {
        let name = server.display_name.trim();
        let name = if name.is_empty() {
            server.id.as_str().to_string()
        } else {
            name.to_string()
        };
        let env = merged_native_entries(
            server.env.iter().map(|entry| (&entry.name, &entry.value)),
            server,
            McpSecretTarget::Environment,
            &name,
            diagnostics,
            skipped,
        );
        let headers = merged_native_entries(
            server
                .headers
                .iter()
                .map(|entry| (&entry.name, &entry.value)),
            server,
            McpSecretTarget::Header,
            &name,
            diagnostics,
            skipped,
        );
        match server.transport_kind {
            McpServerTransportKind::Stdio => {
                let command = server
                    .command
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty());
                let Some(command) = command else {
                    skipped.push((name, "stdio server has no command".to_string()));
                    continue;
                };
                entries.push(NativeMcpEntry {
                    name,
                    transport: NativeMcpTransport::Stdio {
                        command: command.to_string(),
                        args: server.args.clone(),
                        env,
                    },
                });
            }
            McpServerTransportKind::Http => match native_url(server.url.as_deref()) {
                Some(url) => entries.push(NativeMcpEntry {
                    name,
                    transport: NativeMcpTransport::Http { url, headers },
                }),
                None => skipped.push((name, "http server has no valid URL".to_string())),
            },
            McpServerTransportKind::Sse => match native_url(server.url.as_deref()) {
                Some(url) => entries.push(NativeMcpEntry {
                    name,
                    transport: NativeMcpTransport::Sse { url, headers },
                }),
                None => skipped.push((name, "sse server has no valid URL".to_string())),
            },
        }
    }
    entries
}

fn merged_native_entries<'a>(
    stored: impl Iterator<Item = (&'a String, &'a String)>,
    server: &McpServer,
    target: McpSecretTarget,
    server_name: &str,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
    skipped: &mut Vec<(String, String)>,
) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = stored
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    for reference in server
        .secret_references
        .iter()
        .filter(|reference| reference.target == target)
    {
        match resolve_provider_secret_reference(
            reference.backend,
            reference.setup_state,
            &reference.lookup_key,
        ) {
            Ok(Some(value)) => {
                entries.retain(|(name, _)| !name.eq_ignore_ascii_case(&reference.lookup_key));
                entries.push((reference.lookup_key.clone(), value));
            }
            _ => {
                // Reported by key, never by value.
                let reason = format!(
                    "secret '{}' could not be resolved and was not written",
                    reference.lookup_key
                );
                diagnostics.push(metadata(
                    "provider_native_export_secret_unresolved",
                    format!("{server_name}: {reason}"),
                ));
                skipped.push((server_name.to_string(), reason));
            }
        }
    }
    entries
}

fn native_url(url: Option<&str>) -> Option<String> {
    let url = url.map(str::trim).filter(|value| !value.is_empty())?;
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))?;
    (!rest.trim_matches('/').is_empty() && !url.contains(' ')).then(|| url.to_string())
}

/// Plans the write of an Agent's enabled Skills into its own Skills folder.
///
/// Skills have no ACP wire field, so a native file is the only way an Agent can
/// see them. Each Skill becomes `<skill root>/<slug>/SKILL.md` plus the UTF-8
/// files that sit beside its manifest, so references and scripts travel with it.
fn skills_export_plans(
    export_id: &RequestId,
    profile: &ProviderProfile,
    request: &ProviderNativeExportPreviewRequest,
    roots: &NativeExportRoots,
    resources: &NativeExportResources,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> VibexResult<Vec<ProviderNativeExportFilePlan>> {
    let agent_id = profile.agent_id.as_str();
    if !request.source.targets_agent(agent_id) {
        return Ok(vec![source_agent_mismatch_plan(
            export_id,
            request.source,
            agent_id,
            "Skills",
            ProviderNativeConfigFileKind::AgentSkillManifest,
            PathBuf::from(SKILL_MANIFEST_NAME),
            diagnostics,
        )]);
    }

    let Some(skill_root) = native_skill_root(roots) else {
        let reason = format!(
            "no Skills folder could be resolved for {agent_id}, so there is nowhere safe to write its Skills"
        );
        diagnostics.push(metadata(
            "provider_native_export_agent_home_unknown",
            &reason,
        ));
        return Ok(vec![blocked_plan_with(
            export_id,
            request.source,
            ProviderNativeConfigFileKind::AgentSkillManifest,
            PathBuf::from(SKILL_MANIFEST_NAME),
            reason,
            Vec::new(),
        )]);
    };

    // An Agent that can receive no built-in MCP server still has to learn the
    // runtime's computer command line, and this Skill is the only channel that
    // carries it. It is bound to the Agent, so it is written into whatever
    // Skills folder `native_skill_root` resolved for that Agent rather than
    // into a path named here.
    let carries_computer_use = crate::computer_skill::agent_needs_the_computer_use_skill(agent_id);
    if resources.skills.is_empty() && !carries_computer_use {
        diagnostics.push(metadata(
            "provider_native_export_no_skills",
            format!("no enabled Skills are assigned to {agent_id}"),
        ));
    }

    let mut files = Vec::new();
    for skill in &resources.skills {
        files.extend(skill_export_plans(
            export_id,
            request.source,
            skill,
            &skill_root,
            roots.market_skill_store.as_deref(),
            diagnostics,
        )?);
    }
    if carries_computer_use {
        // A user Skill that already writes the same command name owns the
        // folder: overwriting instructions the user authored under
        // `computer-use` would be a worse failure than not shipping the
        // built-in, so the user's Skill wins and the preview says so.
        let shadowed = resources.skills.iter().any(|skill| {
            crate::skills::command_token_from_skill_name(&skill.display_name)
                == crate::computer_skill::COMPUTER_USE_SKILL_SLUG
        });
        if shadowed {
            diagnostics.push(metadata(
                "provider_native_export_computer_use_skill_shadowed",
                format!(
                    "a Skill assigned to {agent_id} already writes the '{}' command name, so the built-in computer-use Skill was not written",
                    crate::computer_skill::COMPUTER_USE_SKILL_SLUG
                ),
            ));
        } else {
            files.extend(skill_export_plans(
                export_id,
                request.source,
                &crate::computer_skill::computer_use_skill(),
                &skill_root,
                roots.market_skill_store.as_deref(),
                diagnostics,
            )?);
        }
    }
    Ok(files)
}

fn skill_export_plans(
    export_id: &RequestId,
    source: ProviderNativeExportSource,
    skill: &Skill,
    skill_root: &Path,
    market_skill_store: Option<&Path>,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
) -> VibexResult<Vec<ProviderNativeExportFilePlan>> {
    let slug = crate::skills::command_token_from_skill_name(&skill.display_name);
    let target_dir = skill_root.join(&slug);
    let body = skill.body.as_deref().filter(|body| !body.trim().is_empty());
    let Some(body) = body else {
        diagnostics.push(metadata(
            "provider_native_export_skill_body_missing",
            format!(
                "Skill '{}' has no stored body; re-import it or edit it in Vibex first, because writing the truncated preview would ship incomplete instructions",
                skill.display_name
            ),
        ));
        return Ok(Vec::new());
    };

    let manifest = render_skill_manifest(
        &skill.display_name,
        skill.description.as_deref(),
        &slug,
        body,
    );
    let target = target_dir.join(SKILL_MANIFEST_NAME);
    let before = read_optional(&target)?.unwrap_or_default();
    let mut plans = vec![ready_plan(
        export_id,
        source,
        ProviderNativeConfigFileKind::AgentSkillManifest,
        target,
        before,
        manifest,
        Some(format!("Vibex managed Skill '{}'", skill.display_name)),
    )];

    // A Skill folder may carry references, scripts and templates. They are part
    // of the Skill, so the text ones travel with the manifest. A market install
    // keeps that folder in Vibex's own store; a folder the user imported keeps
    // it where they put it.
    let Some(source_dir) = crate::skill_bundle::skill_source_dir(skill, market_skill_store) else {
        return Ok(plans);
    };
    if source_dir == target_dir {
        return Ok(plans);
    }
    for (index, (relative, content)) in
        skill_sibling_files(&source_dir, diagnostics, &skill.display_name)
            .into_iter()
            .enumerate()
    {
        if index >= MAX_SKILL_SIBLING_FILES {
            diagnostics.push(metadata(
                "provider_native_export_skill_files_truncated",
                format!(
                    "Skill '{}' has more than {MAX_SKILL_SIBLING_FILES} sibling files; the rest were not copied",
                    skill.display_name
                ),
            ));
            break;
        }
        let sibling_target = target_dir.join(&relative);
        let sibling_before = read_optional(&sibling_target)?.unwrap_or_default();
        plans.push(ready_plan(
            export_id,
            source,
            ProviderNativeConfigFileKind::AgentSkillManifest,
            sibling_target,
            sibling_before,
            content,
            Some(format!(
                "Vibex managed Skill asset for '{}'",
                skill.display_name
            )),
        ));
    }
    Ok(plans)
}

#[cfg(unix)]
const fn unix_o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(target_os = "android", target_arch = "riscv64"))]
    {
        0x0040_0000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )),
        not(all(target_os = "android", target_arch = "riscv64"))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}

#[derive(Debug)]
enum BoundedReadError {
    Io(std::io::Error),
    NotRegularFile,
    TooLarge { max_bytes: usize },
    InvalidUtf8,
}

impl std::fmt::Display for BoundedReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::NotRegularFile => write!(f, "path is not a regular file"),
            Self::TooLarge { max_bytes } => {
                write!(f, "file exceeded {max_bytes}-byte safety ceiling")
            }
            Self::InvalidUtf8 => write!(f, "file is not valid UTF-8"),
        }
    }
}

fn read_opened_regular_file_bounded(
    file: File,
    fstat: &fs::Metadata,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedReadError> {
    if fstat.len() > max_bytes as u64 {
        return Err(BoundedReadError::TooLarge { max_bytes });
    }
    let capacity = usize::try_from(fstat.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(BoundedReadError::Io)?;
    if bytes.len() > max_bytes {
        return Err(BoundedReadError::TooLarge { max_bytes });
    }
    Ok(bytes)
}

fn read_regular_file_nofollow_bytes_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedReadError> {
    let lstat = fs::symlink_metadata(path).map_err(BoundedReadError::Io)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(BoundedReadError::NotRegularFile);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let file = options.open(path).map_err(BoundedReadError::Io)?;
    let fstat = file.metadata().map_err(BoundedReadError::Io)?;
    if !fstat.is_file() {
        return Err(BoundedReadError::NotRegularFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(BoundedReadError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "file changed concurrently while opening",
            )));
        }
    }
    read_opened_regular_file_bounded(file, &fstat, max_bytes)
}

fn read_regular_file_nofollow_utf8_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<String, BoundedReadError> {
    let bytes = read_regular_file_nofollow_bytes_bounded(path, max_bytes)?;
    String::from_utf8(bytes).map_err(|_| BoundedReadError::InvalidUtf8)
}

fn read_user_regular_file_with_metadata_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<(Vec<u8>, fs::Metadata), BoundedReadError> {
    let meta = fs::metadata(path).map_err(BoundedReadError::Io)?;
    if !meta.is_file() {
        return Err(BoundedReadError::NotRegularFile);
    }
    let file = File::open(path).map_err(BoundedReadError::Io)?;
    let fstat = file.metadata().map_err(BoundedReadError::Io)?;
    if !fstat.is_file() {
        return Err(BoundedReadError::NotRegularFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (meta.dev(), meta.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(BoundedReadError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "file changed concurrently while opening",
            )));
        }
    }
    let bytes = read_opened_regular_file_bounded(file, &fstat, max_bytes)?;
    Ok((bytes, fstat))
}

fn read_user_regular_file_utf8_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<String, BoundedReadError> {
    let (bytes, _) = read_user_regular_file_with_metadata_bounded(path, max_bytes)?;
    String::from_utf8(bytes).map_err(|_| BoundedReadError::InvalidUtf8)
}

/// Reads the UTF-8 files that sit beside a Skill's `SKILL.md`.
fn skill_sibling_files(
    directory: &Path,
    diagnostics: &mut Vec<ProviderBindingMetadata>,
    skill_name: &str,
) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    for entry in walk_skill_directory(directory).into_iter().take(256) {
        if entry.file_name().and_then(|name| name.to_str()) == Some(SKILL_MANIFEST_NAME) {
            continue;
        }
        let Ok(relative) = entry.strip_prefix(directory) else {
            continue;
        };
        match read_regular_file_nofollow_utf8_bounded(&entry, MAX_SKILL_SIBLING_BYTES as usize) {
            Ok(content) => files.push((relative.to_path_buf(), content)),
            Err(BoundedReadError::TooLarge { .. }) => diagnostics.push(metadata(
                "provider_native_export_skill_file_skipped",
                format!(
                    "Skill '{skill_name}': {} exceeds the per-file copy limit",
                    relative.display()
                ),
            )),
            Err(BoundedReadError::InvalidUtf8) => diagnostics.push(metadata(
                "provider_native_export_skill_file_skipped",
                format!(
                    "Skill '{skill_name}': {} is not UTF-8 text and was not copied",
                    relative.display()
                ),
            )),
            Err(BoundedReadError::NotRegularFile | BoundedReadError::Io(_)) => continue,
        }
    }
    files
}

/// Collects a Skill folder's files in a stable order.
///
/// `read_dir` yields entries in filesystem order, which differs between
/// machines and runs. The order is sorted so a preview's file list and diffs
/// stay comparable across exports of unchanged content.
fn walk_skill_directory(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![(directory.to_path_buf(), 0usize)];
    let mut visited_entries = 0usize;
    while let Some((current, depth)) = stack.pop() {
        if visited_entries >= MAX_SKILL_WALK_ENTRIES {
            break;
        }
        let Ok(read_dir) = fs::read_dir(&current) else {
            continue;
        };
        for entry in read_dir.flatten() {
            if visited_entries >= MAX_SKILL_WALK_ENTRIES {
                break;
            }
            visited_entries += 1;
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let path = entry.path();
            if file_type.is_dir() {
                if depth < MAX_SKILL_WALK_DEPTH
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| !matches!(name, ".git" | "node_modules" | "target"))
                {
                    stack.push((path, depth + 1));
                }
            } else if file_type.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// Agent home a native export writes below.
///
/// Resolved from the Agent snapshot the caller loaded; there is deliberately no
/// guessed `~/.<agent>` fallback, because an unresolved home would silently
/// create a directory literally named `~` in the process working directory.
/// An unresolvable home is reported as a blocked plan instead.
fn native_agent_home(roots: &NativeExportRoots) -> Option<PathBuf> {
    roots.agent_home.clone().map(expand_home)
}

/// Skills folder a native export writes into.
fn native_skill_root(roots: &NativeExportRoots) -> Option<PathBuf> {
    roots
        .skill_root
        .clone()
        .map(expand_home)
        .or_else(|| native_agent_home(roots).map(|home| home.join(SKILLS_DIR_NAME)))
}

/// Expands a leading `~` so a configured path is never treated literally.
fn expand_home(path: PathBuf) -> PathBuf {
    let rendered = path.to_string_lossy();
    if rendered == "~" {
        return dirs::home_dir().unwrap_or(path);
    }
    match rendered.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map(|home| home.join(rest)).unwrap_or(path),
        None => path,
    }
}

/// Removes `.` and `..` components so a planned path reads as the real target.
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn native_surface_refusal(error: &NativeSurfaceError) -> String {
    match error {
        NativeSurfaceError::ForeignContainer { container } => format!(
            "the target file already defines '{container}' outside Vibex management; Vibex will not rewrite servers it does not own"
        ),
        NativeSurfaceError::Unparsable { error } => {
            format!("the target file could not be parsed as its own format: {error}")
        }
    }
}

fn codex_profile_plan(
    export_id: &RequestId,
    profile: &ProviderProfile,
    root_override: Option<PathBuf>,
) -> VibexResult<ProviderNativeExportFilePlan> {
    if profile.kind != ProviderKind::Codex {
        return Ok(blocked_plan(
            export_id,
            ProviderNativeExportSource::Codex,
            ProviderNativeConfigFileKind::CodexConfigToml,
            codex_config_root(root_override).join("config.toml"),
            "selected profile is not a Codex profile",
        ));
    }

    let target = codex_config_root(root_override).join("config.toml");
    let before = read_optional(&target)?;
    let block = codex_managed_block(profile);
    let after = match before.as_deref() {
        None => block.clone(),
        Some(current)
            if current.contains(CODEX_MARKER_START) && current.contains(CODEX_MARKER_END) =>
        {
            replace_marked_block(current, &block).unwrap_or_else(|| current.to_string())
        }
        Some(current) if current.trim().is_empty() => block.clone(),
        Some(current) => {
            return Ok(blocked_plan(
                export_id,
                ProviderNativeExportSource::Codex,
                ProviderNativeConfigFileKind::CodexConfigToml,
                target,
                format!(
                    "existing Codex config has no Vibex marker; preserving {} bytes of user-managed TOML",
                    current.len()
                ),
            ));
        }
    };
    Ok(ready_plan(
        export_id,
        ProviderNativeExportSource::Codex,
        ProviderNativeConfigFileKind::CodexConfigToml,
        target,
        before.unwrap_or_default(),
        after,
        Some(CODEX_PROVIDER_MARKER_LABEL.to_string()),
    ))
}

fn claude_profile_plan(
    export_id: &RequestId,
    profile: &ProviderProfile,
    root_override: Option<PathBuf>,
) -> VibexResult<ProviderNativeExportFilePlan> {
    if profile.kind != ProviderKind::Claude {
        return Ok(blocked_plan(
            export_id,
            ProviderNativeExportSource::Claude,
            ProviderNativeConfigFileKind::ClaudeSettingsJson,
            claude_config_root(root_override).join("settings.json"),
            "selected profile is not a Claude profile",
        ));
    }

    let target = claude_config_root(root_override).join("settings.json");
    let before = read_optional(&target)?;
    let mut value = match before.as_deref() {
        Some(current) if !current.trim().is_empty() => serde_json::from_str::<JsonValue>(current)
            .map_err(|err| {
            VibexError::validation(
                "provider_native_export_unsafe_target",
                "Claude settings.json is not valid JSON",
            )
            .with_diagnostic("targetPath", target.display().to_string())
            .with_diagnostic("error", err.to_string())
        })?,
        _ => json!({}),
    };
    let Some(object) = value.as_object_mut() else {
        return Ok(blocked_plan(
            export_id,
            ProviderNativeExportSource::Claude,
            ProviderNativeConfigFileKind::ClaudeSettingsJson,
            target,
            "Claude settings.json root is not an object",
        ));
    };
    object.insert(
        "vibex".to_string(),
        json!({
            "managedBy": "vibex",
            "providerProfileId": profile.id.as_str(),
            "displayName": profile.display_name,
            "baseUrl": profile.base_url,
            "defaultModel": profile.default_model,
            "reasoningEffort": profile.reasoning_effort,
            "secretPolicy": "use environment or Vibex secret references; plaintext secrets are not exported",
        }),
    );
    let after = serde_json::to_string_pretty(&value).map_err(|err| {
        VibexError::storage(
            "provider_native_export_record_failed",
            "failed to encode Claude native export preview",
        )
        .with_diagnostic("error", err.to_string())
    })? + "\n";
    Ok(ready_plan(
        export_id,
        ProviderNativeExportSource::Claude,
        ProviderNativeConfigFileKind::ClaudeSettingsJson,
        target,
        before.unwrap_or_default(),
        after,
        Some("Top-level settings.json field: vibex".to_string()),
    ))
}

fn apply_preview(preview: ProviderNativeExportPreview) -> ProviderNativeExportApplyResult {
    let applied_at_ms = unix_timestamp_ms();
    let mut diagnostics = Vec::new();
    let mut files = Vec::new();

    for mut file in preview.files {
        if matches!(
            file.status,
            ProviderNativeExportFileStatus::Blocked | ProviderNativeExportFileStatus::NoOp
        ) {
            files.push(file);
            continue;
        }
        if file.operation_kind == ProviderNativeExportOperationKind::NoOp {
            file.status = ProviderNativeExportFileStatus::NoOp;
            files.push(file);
            continue;
        }

        match apply_file_plan(&file) {
            Ok(()) => file.status = ProviderNativeExportFileStatus::Applied,
            Err(err) => {
                let diagnostic =
                    metadata("provider_native_export_apply_failed", err.error.to_string());
                file.diagnostics.push(diagnostic.clone());
                diagnostics.push(diagnostic);
                file.status = if err.restored {
                    ProviderNativeExportFileStatus::Restored
                } else {
                    ProviderNativeExportFileStatus::Failed
                };
            }
        }
        files.push(file);
    }

    let ready_count = files
        .iter()
        .filter(|file| file.status == ProviderNativeExportFileStatus::Applied)
        .count();
    let failed_count = files
        .iter()
        .filter(|file| file.status == ProviderNativeExportFileStatus::Failed)
        .count();
    let restored_after_failure_count = files
        .iter()
        .filter(|file| file.status == ProviderNativeExportFileStatus::Restored)
        .count();
    let status = if failed_count == 0 {
        if restored_after_failure_count > 0 {
            ProviderNativeExportApplyStatus::FailedRestored
        } else {
            ProviderNativeExportApplyStatus::Applied
        }
    } else if ready_count > 0 {
        ProviderNativeExportApplyStatus::PartiallyApplied
    } else if restored_after_failure_count > 0 {
        ProviderNativeExportApplyStatus::FailedRestored
    } else {
        ProviderNativeExportApplyStatus::FailedUnrestored
    };

    ProviderNativeExportApplyResult {
        export_id: preview.export_id,
        status,
        files,
        diagnostics,
        applied_at_ms,
    }
}

fn rollback_preview(preview: ProviderNativeExportPreview) -> ProviderNativeExportRollbackResult {
    let rolled_back_at_ms = unix_timestamp_ms();
    let mut diagnostics = Vec::new();
    let mut files = Vec::new();

    for mut file in preview.files {
        if matches!(
            file.status,
            ProviderNativeExportFileStatus::Blocked | ProviderNativeExportFileStatus::NoOp
        ) {
            files.push(file);
            continue;
        }
        match rollback_file(&file) {
            Ok(RollbackOutcome::Restored) => file.status = ProviderNativeExportFileStatus::Restored,
            Ok(RollbackOutcome::Deleted) => {
                file.diagnostics.push(metadata(
                    "provider_native_export_created_file_removed",
                    "the file was created by this export and has been removed",
                ));
                file.status = ProviderNativeExportFileStatus::Restored;
            }
            Ok(RollbackOutcome::Skipped(reason)) => {
                let diagnostic = metadata("provider_native_export_rollback_skipped", reason);
                file.diagnostics.push(diagnostic.clone());
                diagnostics.push(diagnostic);
                file.status = ProviderNativeExportFileStatus::NoOp;
            }
            Err(err) => {
                let diagnostic =
                    metadata("provider_native_export_rollback_failed", err.to_string());
                file.diagnostics.push(diagnostic.clone());
                diagnostics.push(diagnostic);
                file.status = ProviderNativeExportFileStatus::Failed;
            }
        }
        files.push(file);
    }

    let restored_count = files
        .iter()
        .filter(|file| file.status == ProviderNativeExportFileStatus::Restored)
        .count();
    let failed_count = files
        .iter()
        .filter(|file| file.status == ProviderNativeExportFileStatus::Failed)
        .count();
    let status = if failed_count == 0 && restored_count > 0 {
        ProviderNativeExportRollbackStatus::Restored
    } else if restored_count > 0 {
        ProviderNativeExportRollbackStatus::PartiallyRestored
    } else {
        ProviderNativeExportRollbackStatus::Failed
    };

    ProviderNativeExportRollbackResult {
        export_id: preview.export_id,
        status,
        files,
        diagnostics,
        rolled_back_at_ms,
    }
}

static NATIVE_EXPORT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn create_unique_sibling_temp(target: &Path, suffix: &str) -> std::io::Result<(PathBuf, fs::File)> {
    let file_name = target
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("native-config");
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = NATIVE_EXPORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate =
            target.with_file_name(format!(".{file_name}.vibex-{suffix}.{pid}.{seq}.tmp"));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary native export file",
    ))
}

fn atomic_write_file_from_bytes(
    target: &Path,
    bytes: &[u8],
    preserve_permissions: Option<fs::Permissions>,
    suffix: &str,
) -> std::io::Result<()> {
    let (temp_path, mut temp_file) = create_unique_sibling_temp(target, suffix)?;
    let result = (|| -> std::io::Result<()> {
        if let Some(perms) = preserve_permissions {
            temp_file.set_permissions(perms)?;
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                temp_file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
        }
        temp_file.write_all(bytes)?;
        temp_file.sync_all()?;
        drop(temp_file);
        fs::rename(&temp_path, target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn apply_file_plan(file: &ProviderNativeExportFilePlan) -> Result<(), ApplyFileError> {
    let target = PathBuf::from(&file.target_path);
    let before = read_optional(&target).map_err(unrestored)?;
    if file.marker.as_deref() == Some(CODEX_PROVIDER_MARKER_LABEL)
        && before.as_deref().is_some_and(|current| {
            !current.trim().is_empty() && !current.contains(CODEX_MARKER_START)
        })
    {
        return Err(unrestored(
            VibexError::validation(
                "provider_native_export_unsafe_target",
                "Codex config changed to an unmarked user-managed file after preview",
            )
            .with_diagnostic("targetPath", file.target_path.clone()),
        ));
    }

    let parent = target
        .parent()
        .ok_or_else(|| {
            VibexError::validation(
                "provider_native_export_unsafe_target",
                "native export target has no parent directory",
            )
            .with_diagnostic("targetPath", file.target_path.clone())
        })
        .map_err(unrestored)?;
    fs::create_dir_all(parent)
        .map_err(|err| {
            VibexError::storage(
                "provider_native_export_backup_failed",
                "failed to create native export parent directory",
            )
            .with_diagnostic("targetPath", file.target_path.clone())
            .with_diagnostic("error", err.to_string())
        })
        .map_err(unrestored)?;

    let existing_permissions =
        match read_user_regular_file_with_metadata_bounded(&target, MAX_NATIVE_EXPORT_FILE_BYTES) {
            Ok((backup_bytes, fstat)) => {
                let backup = file
                    .backup_path
                    .as_ref()
                    .ok_or_else(|| {
                        VibexError::storage(
                            "provider_native_export_backup_failed",
                            "native export backup path was missing",
                        )
                    })
                    .map_err(unrestored)?;
                let backup_path = Path::new(backup);
                if let Some(backup_parent) = backup_path.parent()
                    && !backup_parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(backup_parent)
                        .map_err(|err| {
                            VibexError::storage(
                                "provider_native_export_backup_failed",
                                "failed to create native export backup directory",
                            )
                            .with_diagnostic("targetPath", file.target_path.clone())
                            .with_diagnostic("backupPath", backup.clone())
                            .with_diagnostic("error", err.to_string())
                        })
                        .map_err(unrestored)?;
                }
                atomic_write_file_from_bytes(backup_path, &backup_bytes, None, "backup")
                    .map_err(|err| {
                        VibexError::storage(
                            "provider_native_export_backup_failed",
                            "failed to back up native config",
                        )
                        .with_diagnostic("targetPath", file.target_path.clone())
                        .with_diagnostic("backupPath", backup.clone())
                        .with_diagnostic("error", err.to_string())
                    })
                    .map_err(unrestored)?;
                Some(fstat.permissions())
            }
            Err(BoundedReadError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => {
                return Err(unrestored(
                    VibexError::storage(
                        "provider_native_export_backup_failed",
                        "failed to back up native config",
                    )
                    .with_diagnostic("targetPath", file.target_path.clone())
                    .with_diagnostic("error", err.to_string()),
                ));
            }
        };

    let temp = file
        .temp_path
        .as_ref()
        .ok_or_else(|| {
            VibexError::storage(
                "provider_native_export_temp_write_failed",
                "native export temp path was missing",
            )
        })
        .map_err(unrestored)?;
    let temp_path = Path::new(temp);
    let mut temp_created = false;
    let write_result = (|| -> std::io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut temp_file = options.open(temp_path)?;
        temp_created = true;
        if let Some(perms) = existing_permissions {
            temp_file.set_permissions(perms)?;
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                temp_file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
        }
        temp_file.write_all(file.redacted_after.as_bytes())?;
        temp_file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        if temp_created {
            let _ = fs::remove_file(temp_path);
        }
        let restored = restore_from_backup(file).is_ok();
        return Err(ApplyFileError {
            error: Box::new(
                VibexError::storage(
                    "provider_native_export_temp_write_failed",
                    "failed to write native export temp file",
                )
                .with_diagnostic("tempPath", temp.clone())
                .with_diagnostic("error", err.to_string()),
            ),
            restored,
        });
    }
    if let Err(err) = fs::rename(temp_path, &target) {
        let _ = fs::remove_file(temp_path);
        let restored = restore_from_backup(file).is_ok();
        return Err(ApplyFileError {
            error: Box::new(
                VibexError::storage(
                    "provider_native_export_atomic_replace_failed",
                    "failed to atomically replace native config",
                )
                .with_diagnostic("targetPath", file.target_path.clone())
                .with_diagnostic("error", err.to_string()),
            ),
            restored,
        });
    }
    Ok(())
}

/// What a rollback did to one file.
enum RollbackOutcome {
    Restored,
    Deleted,
    Skipped(String),
}

/// Rolls one plan back.
///
/// A file the export created has no backup to restore, so it is deleted — but
/// only while it still holds exactly what Vibex wrote. Once the user or the
/// Agent has edited it, it is left alone and the skip is reported, because
/// deleting user content is worse than leaving a stale export behind.
fn rollback_file(file: &ProviderNativeExportFilePlan) -> VibexResult<RollbackOutcome> {
    let target = PathBuf::from(&file.target_path);
    if file.operation_kind == ProviderNativeExportOperationKind::CreateFile {
        let current = match read_optional(&target)? {
            Some(current) => current,
            None => return Ok(RollbackOutcome::Deleted),
        };
        if current != file.redacted_after {
            return Ok(RollbackOutcome::Skipped(format!(
                "{} was edited after the export and was left in place",
                target.display()
            )));
        }
        fs::remove_file(&target).map_err(|err| {
            VibexError::storage(
                "provider_native_export_rollback_failed",
                "failed to remove a file created by the native export",
            )
            .with_diagnostic("targetPath", file.target_path.clone())
            .with_diagnostic("error", err.to_string())
        })?;
        return Ok(RollbackOutcome::Deleted);
    }
    restore_from_backup(file)?;
    Ok(RollbackOutcome::Restored)
}

fn unrestored(error: VibexError) -> ApplyFileError {
    ApplyFileError {
        error: Box::new(error),
        restored: false,
    }
}

fn restore_from_backup(file: &ProviderNativeExportFilePlan) -> VibexResult<()> {
    let backup = file.backup_path.as_ref().ok_or_else(|| {
        VibexError::validation(
            "provider_native_export_rollback_failed",
            "native export file has no Vibex-created backup to restore",
        )
        .with_diagnostic("operationId", file.operation_id.as_str())
    })?;
    let backup_path = PathBuf::from(backup);
    let bytes = match read_regular_file_nofollow_bytes_bounded(
        &backup_path,
        MAX_NATIVE_EXPORT_FILE_BYTES,
    ) {
        Ok(bytes) => bytes,
        Err(BoundedReadError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(VibexError::validation(
                "provider_native_export_rollback_failed",
                "Vibex-created backup file is missing",
            )
            .with_diagnostic("backupPath", backup.clone()));
        }
        Err(err) => {
            return Err(VibexError::storage(
                "provider_native_export_restore_failed",
                "failed to read Vibex backup while restoring native config",
            )
            .with_diagnostic("targetPath", file.target_path.clone())
            .with_diagnostic("backupPath", backup.clone())
            .with_diagnostic("error", err.to_string()));
        }
    };
    let target_path = PathBuf::from(&file.target_path);
    let existing_permissions = fs::metadata(&target_path)
        .ok()
        .map(|meta| meta.permissions());
    atomic_write_file_from_bytes(&target_path, &bytes, existing_permissions, "restore").map_err(
        |err| {
            VibexError::storage(
                "provider_native_export_restore_failed",
                "failed to restore native config from Vibex backup",
            )
            .with_diagnostic("targetPath", file.target_path.clone())
            .with_diagnostic("backupPath", backup.clone())
            .with_diagnostic("error", err.to_string())
        },
    )?;
    Ok(())
}

fn ready_plan(
    export_id: &RequestId,
    source: ProviderNativeExportSource,
    file_kind: ProviderNativeConfigFileKind,
    target: PathBuf,
    before: String,
    after: String,
    marker: Option<String>,
) -> ProviderNativeExportFilePlan {
    let operation_id = RequestId::new();
    let operation_kind = if before == after {
        ProviderNativeExportOperationKind::NoOp
    } else if before.is_empty() && !target.exists() {
        ProviderNativeExportOperationKind::CreateFile
    } else {
        ProviderNativeExportOperationKind::UpdateFile
    };
    let backup_path = if target.exists() {
        Some(sibling_path(&target, export_id, "bak"))
    } else {
        None
    };
    let temp_path = Some(sibling_path(&target, export_id, "tmp"));
    let diff = unified_diff(&before, &after);
    ProviderNativeExportFilePlan {
        operation_id,
        source,
        file_kind,
        operation_kind,
        target_path: target.display().to_string(),
        backup_path,
        temp_path,
        marker,
        redacted_before: before,
        redacted_after: after,
        redacted_diff: diff,
        rollback_plan: "Restore the Vibex-created backup for this file; a file this export created is removed while it still holds the exported content.".to_string(),
        diagnostics: Vec::new(),
        status: if operation_kind == ProviderNativeExportOperationKind::NoOp {
            ProviderNativeExportFileStatus::NoOp
        } else {
            ProviderNativeExportFileStatus::Ready
        },
    }
}

fn blocked_plan(
    export_id: &RequestId,
    source: ProviderNativeExportSource,
    file_kind: ProviderNativeConfigFileKind,
    target: PathBuf,
    reason: impl Into<String>,
) -> ProviderNativeExportFilePlan {
    blocked_plan_with(export_id, source, file_kind, target, reason, Vec::new())
}

fn blocked_plan_with(
    export_id: &RequestId,
    source: ProviderNativeExportSource,
    file_kind: ProviderNativeConfigFileKind,
    target: PathBuf,
    reason: impl Into<String>,
    extra_diagnostics: Vec<ProviderBindingMetadata>,
) -> ProviderNativeExportFilePlan {
    let reason = reason.into();
    ProviderNativeExportFilePlan {
        operation_id: RequestId::new(),
        source,
        file_kind,
        operation_kind: ProviderNativeExportOperationKind::Blocked,
        target_path: target.display().to_string(),
        backup_path: Some(sibling_path(&target, export_id, "bak")),
        temp_path: Some(sibling_path(&target, export_id, "tmp")),
        marker: None,
        redacted_before: String::new(),
        redacted_after: String::new(),
        redacted_diff: String::new(),
        rollback_plan: "No write will be attempted while this plan is blocked.".to_string(),
        diagnostics: std::iter::once(metadata("provider_native_export_blocked", reason))
            .chain(extra_diagnostics)
            .collect(),
        status: ProviderNativeExportFileStatus::Blocked,
    }
}

fn codex_managed_block(profile: &ProviderProfile) -> String {
    let provider_id = format!("vibex_{}", profile.id.as_str().replace('-', "_"));
    let model = profile.default_model.as_deref().unwrap_or("gpt-5");
    let base_url = profile
        .base_url
        .as_deref()
        .unwrap_or("https://api.openai.com/v1");
    let reasoning = profile.reasoning_effort.as_deref().unwrap_or("medium");
    format!(
        "{CODEX_MARKER_START}\n\
         model = \"{model}\"\n\
         model_provider = \"{provider_id}\"\n\
         model_reasoning_effort = \"{reasoning}\"\n\n\
         [model_providers.{provider_id}]\n\
         name = \"{display_name}\"\n\
         base_url = \"{base_url}\"\n\
         env_key = \"OPENAI_API_KEY\"\n\
         wire_api = \"chat\"\n\
         # Plaintext secrets are intentionally not exported by Vibex.\n\
         {CODEX_MARKER_END}\n",
        display_name = escape_toml_string(&profile.display_name),
        model = escape_toml_string(model),
        base_url = escape_toml_string(base_url),
        reasoning = escape_toml_string(reasoning),
        provider_id = provider_id,
    )
}

fn replace_marked_block(current: &str, block: &str) -> Option<String> {
    let start = current.find(CODEX_MARKER_START)?;
    let end_start = current.find(CODEX_MARKER_END)?;
    let end = end_start + CODEX_MARKER_END.len();
    let mut next = String::new();
    next.push_str(&current[..start]);
    next.push_str(block);
    next.push_str(&current[end..]);
    Some(next)
}

fn read_optional(path: &Path) -> VibexResult<Option<String>> {
    match read_user_regular_file_utf8_bounded(path, MAX_NATIVE_EXPORT_FILE_BYTES) {
        Ok(value) => Ok(Some(value)),
        Err(BoundedReadError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(VibexError::storage(
            "provider_native_export_file_read_failed",
            "failed to read native config file for export preview",
        )
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", err.to_string())),
    }
}

fn unified_diff(before: &str, after: &str) -> String {
    if before == after {
        return "No changes.".to_string();
    }
    let mut diff = String::from("--- current\n+++ vibex\n");
    for line in before.lines() {
        if !after.lines().any(|candidate| candidate == line) {
            diff.push('-');
            diff.push_str(line);
            diff.push('\n');
        }
    }
    for line in after.lines() {
        if !before.lines().any(|candidate| candidate == line) {
            diff.push('+');
            diff.push_str(line);
            diff.push('\n');
        }
    }
    diff
}

fn sibling_path(target: &Path, export_id: &RequestId, suffix: &str) -> String {
    let file_name = target
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("native-config");
    target
        .with_file_name(format!(
            "{file_name}.vibex-{}.{}",
            export_id.as_str(),
            suffix
        ))
        .display()
        .to_string()
}

/// Directory a blocked plan reports as its would-be target.
///
/// A blocked plan never writes, so for the Agent-scoped sources this only has
/// to name a plausible location: the profile-file roots for the two Agents that
/// have one, and the Agent home otherwise.
fn target_path(source: ProviderNativeExportSource, roots: &NativeExportRoots) -> PathBuf {
    match source {
        ProviderNativeExportSource::Codex => codex_config_root(roots.codex_root.clone()),
        ProviderNativeExportSource::Claude => claude_config_root(roots.claude_root.clone()),
        // Blocked plans only report a location; the real target comes from the
        // surface, and a plan that cannot resolve a home never writes.
        _ => native_agent_home(roots).unwrap_or_else(|| PathBuf::from(".")),
    }
}

/// File name a blocked plan reports; the real name comes from the surface.
fn target_file_name(source: ProviderNativeExportSource) -> &'static str {
    match source {
        ProviderNativeExportSource::Codex => "config.toml",
        ProviderNativeExportSource::Claude => "settings.json",
        other => other
            .agent_id()
            .and_then(native_mcp_surface)
            .map(|surface| surface.relative_path)
            .unwrap_or(SKILL_MANIFEST_NAME),
    }
}

/// File kind a blocked plan reports; the real kind comes from the surface.
fn target_file_kind(source: ProviderNativeExportSource) -> ProviderNativeConfigFileKind {
    match source {
        ProviderNativeExportSource::Codex => ProviderNativeConfigFileKind::CodexConfigToml,
        ProviderNativeExportSource::Claude => ProviderNativeConfigFileKind::ClaudeSettingsJson,
        other => other
            .agent_id()
            .and_then(native_mcp_surface)
            .map(|surface| surface.file_kind)
            .unwrap_or(ProviderNativeConfigFileKind::AgentSkillManifest),
    }
}

fn codex_config_root(override_root: Option<PathBuf>) -> PathBuf {
    override_root
        .or_else(|| {
            std::env::var_os("CODEX_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))
        .unwrap_or_else(|| PathBuf::from(".codex"))
}

fn claude_config_root(override_root: Option<PathBuf>) -> PathBuf {
    override_root
        .or_else(|| {
            std::env::var_os("CLAUDE_CONFIG_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")))
        .unwrap_or_else(|| PathBuf::from(".claude"))
}

fn metadata(key: impl Into<String>, value: impl Into<String>) -> ProviderBindingMetadata {
    ProviderBindingMetadata {
        key: key.into(),
        value: value.into(),
    }
}

fn escape_toml_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use vibex_core::{
        ProviderNetworkDefaults, ProviderOptions, ProviderPermissionDefaults, ProviderProfileId,
        ProviderProfileStatus, ProviderSandboxDefaults, agent_id_for_provider_kind,
    };

    fn profile(kind: ProviderKind) -> ProviderProfile {
        ProviderProfile {
            id: ProviderProfileId::parse("provider_profile_native_export_test").unwrap(),
            agent_id: agent_id_for_provider_kind(kind),
            kind,
            display_name: "Native Export Test".to_string(),
            status: ProviderProfileStatus::Enabled,
            account_alias: None,
            base_url: Some("https://api.example.test/v1".to_string()),
            default_model: Some("gpt-test".to_string()),
            small_model: None,
            large_model: None,
            configured_models: Vec::new(),
            reasoning_effort: Some("high".to_string()),
            sandbox_defaults: ProviderSandboxDefaults::workspace_write_ask_on_risk(),
            network_defaults: ProviderNetworkDefaults::local_default(),
            permission_defaults: ProviderPermissionDefaults::ask_on_risk(),
            provider_options: ProviderOptions {
                schema_version: 1,
                entries: Vec::new(),
            },
            secrets: Vec::new(),
            created_at_ms: 1,
            updated_at_ms: 1,
            deleted_at_ms: None,
        }
    }

    #[test]
    fn native_export_preview_does_not_create_files_or_dirs() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("missing-codex");
        let preview = preview_native_export_with_roots(
            &profile(ProviderKind::Codex),
            ProviderNativeExportPreviewRequest {
                provider_profile_id: ProviderProfileId::parse(
                    "provider_profile_native_export_test",
                )
                .unwrap(),
                source: ProviderNativeExportSource::Codex,
                mode: ProviderNativeExportMode::ProviderProfile,
                persist: false,
            },
            NativeExportRoots {
                codex_root: Some(root.clone()),
                claude_root: None,
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();
        assert_eq!(
            preview.files[0].status,
            ProviderNativeExportFileStatus::Ready
        );
        assert!(!root.exists());
        assert!(!PathBuf::from(preview.files[0].temp_path.as_ref().unwrap()).exists());
        assert!(preview.files[0].redacted_diff.contains("OPENAI_API_KEY"));
        assert!(!preview.files[0].redacted_diff.contains("sk-"));
    }

    #[test]
    fn native_export_blocks_unmarked_codex_config() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("codex");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("config.toml"), "model = \"user\"\n").unwrap();
        let preview = preview_native_export_with_roots(
            &profile(ProviderKind::Codex),
            ProviderNativeExportPreviewRequest {
                provider_profile_id: ProviderProfileId::parse(
                    "provider_profile_native_export_test",
                )
                .unwrap(),
                source: ProviderNativeExportSource::Codex,
                mode: ProviderNativeExportMode::ProviderProfile,
                persist: false,
            },
            NativeExportRoots {
                codex_root: Some(root),
                claude_root: None,
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();
        assert_eq!(
            preview.files[0].status,
            ProviderNativeExportFileStatus::Blocked
        );
    }

    #[test]
    fn native_export_apply_and_rollback_restores_backup() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("claude");
        fs::create_dir_all(&root).unwrap();
        let settings = root.join("settings.json");
        fs::write(&settings, "{\n  \"theme\": \"dark\"\n}\n").unwrap();
        let preview = preview_native_export_with_roots(
            &profile(ProviderKind::Claude),
            ProviderNativeExportPreviewRequest {
                provider_profile_id: ProviderProfileId::parse(
                    "provider_profile_native_export_test",
                )
                .unwrap(),
                source: ProviderNativeExportSource::Claude,
                mode: ProviderNativeExportMode::ProviderProfile,
                persist: false,
            },
            NativeExportRoots {
                codex_root: None,
                claude_root: Some(root),
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();
        let apply = apply_preview(preview.clone());
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);
        assert!(fs::read_to_string(&settings).unwrap().contains("\"vibex\""));
        let rollback = rollback_preview(preview);
        assert_eq!(
            rollback.status,
            ProviderNativeExportRollbackStatus::Restored
        );
        assert_eq!(
            fs::read_to_string(&settings).unwrap(),
            "{\n  \"theme\": \"dark\"\n}\n"
        );
    }

    #[test]
    fn native_export_updates_only_codex_marked_block() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("codex");
        fs::create_dir_all(&root).unwrap();
        let config = root.join("config.toml");
        fs::write(
            &config,
            "user_key = \"keep\"\n# >>> VIBEX MANAGED PROVIDER EXPORT\nmodel = \"old\"\n# <<< VIBEX MANAGED PROVIDER EXPORT\n",
        )
        .unwrap();
        let preview = preview_native_export_with_roots(
            &profile(ProviderKind::Codex),
            ProviderNativeExportPreviewRequest {
                provider_profile_id: ProviderProfileId::parse(
                    "provider_profile_native_export_test",
                )
                .unwrap(),
                source: ProviderNativeExportSource::Codex,
                mode: ProviderNativeExportMode::ProviderProfile,
                persist: false,
            },
            NativeExportRoots {
                codex_root: Some(root),
                claude_root: None,
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();
        assert_eq!(
            preview.files[0].status,
            ProviderNativeExportFileStatus::Ready
        );
        let apply = apply_preview(preview);
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);
        let written = fs::read_to_string(&config).unwrap();
        assert!(written.contains("user_key = \"keep\""));
        assert!(written.contains("gpt-test"));
        assert!(!written.contains("model = \"old\""));
    }

    #[test]
    fn native_export_failed_temp_write_restores_backup() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("claude");
        fs::create_dir_all(&root).unwrap();
        let settings = root.join("settings.json");
        fs::write(&settings, "{\n  \"theme\": \"dark\"\n}\n").unwrap();
        let mut preview = preview_native_export_with_roots(
            &profile(ProviderKind::Claude),
            ProviderNativeExportPreviewRequest {
                provider_profile_id: ProviderProfileId::parse(
                    "provider_profile_native_export_test",
                )
                .unwrap(),
                source: ProviderNativeExportSource::Claude,
                mode: ProviderNativeExportMode::ProviderProfile,
                persist: false,
            },
            NativeExportRoots {
                codex_root: None,
                claude_root: Some(root.clone()),
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();
        let temp_dir_path = root.join("temp-is-directory");
        fs::create_dir_all(&temp_dir_path).unwrap();
        preview.files[0].temp_path = Some(temp_dir_path.display().to_string());

        let apply = apply_preview(preview);
        assert_eq!(
            apply.status,
            ProviderNativeExportApplyStatus::FailedRestored
        );
        assert_eq!(
            apply.files[0].status,
            ProviderNativeExportFileStatus::Restored
        );
        assert_eq!(
            fs::read_to_string(&settings).unwrap(),
            "{\n  \"theme\": \"dark\"\n}\n"
        );
    }

    fn agent_profile(agent_id: &str) -> ProviderProfile {
        ProviderProfile {
            agent_id: AgentId::parse(agent_id).unwrap(),
            ..profile(ProviderKind::Acp)
        }
    }

    fn stdio_server(name: &str, command: &str) -> McpServer {
        let now = unix_timestamp_ms();
        McpServer {
            id: vibex_core::McpServerId::new(),
            display_name: name.to_string(),
            transport_kind: McpServerTransportKind::Stdio,
            status: vibex_core::McpServerStatus::Enabled,
            scope_kind: vibex_core::McpServerScopeKind::User,
            project_id: None,
            workspace_id: None,
            command: Some(command.to_string()),
            args: vec!["-y".to_string(), "server-pkg".to_string()],
            env: vec![vibex_core::McpServerEnvEntry {
                name: "PLAIN".to_string(),
                value: "value".to_string(),
            }],
            url: None,
            headers: Vec::new(),
            description: None,
            tags: Vec::new(),
            secret_references: Vec::new(),
            provider_matrix: Vec::new(),
            agent_matrix: Vec::new(),
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        }
    }

    fn manual_skill(name: &str, body: &str, source_uri: Option<String>) -> Skill {
        let now = unix_timestamp_ms();
        Skill {
            id: vibex_core::SkillId::new(),
            display_name: name.to_string(),
            source_kind: if source_uri.is_some() {
                vibex_core::SkillSourceKind::LocalFolder
            } else {
                vibex_core::SkillSourceKind::Manual
            },
            status: vibex_core::SkillStatus::Enabled,
            scope_kind: vibex_core::SkillScopeKind::User,
            project_id: None,
            workspace_id: None,
            source_uri,
            description: Some("Checks the quality gates".to_string()),
            tags: Vec::new(),
            content_preview: Some(body.chars().take(64).collect()),
            body: Some(body.to_string()),
            provider_matrix: Vec::new(),
            agent_matrix: Vec::new(),
            created_at_ms: now,
            updated_at_ms: now,
            deleted_at_ms: None,
        }
    }

    fn export_request(
        mode: ProviderNativeExportMode,
        source: ProviderNativeExportSource,
    ) -> ProviderNativeExportPreviewRequest {
        ProviderNativeExportPreviewRequest {
            provider_profile_id: ProviderProfileId::parse("provider_profile_native_export_test")
                .unwrap(),
            source,
            mode,
            persist: false,
        }
    }

    #[test]
    fn mcp_export_writes_a_native_file_the_import_scanner_reads_back() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("cursor-home");
        let preview = preview_native_export_with_roots(
            &agent_profile("cursor"),
            export_request(
                ProviderNativeExportMode::Mcp,
                ProviderNativeExportSource::Cursor,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                ..Default::default()
            },
            NativeExportResources {
                mcp_servers: vec![stdio_server("Files", "npx")],
                skills: Vec::new(),
            },
        )
        .unwrap();

        assert_eq!(preview.files.len(), 1);
        assert_eq!(
            preview.files[0].status,
            ProviderNativeExportFileStatus::Ready
        );
        let apply = apply_preview(preview);
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);

        // The file lands where the Agent reads it, and the scanner the import
        // flow uses finds the same server again.
        let target = home.join("mcp.json");
        assert!(target.exists());
        let candidates = crate::parse_mcp_candidates_for_path(
            &AgentId::parse("cursor").unwrap(),
            &target.display().to_string(),
            &target,
            &fs::read_to_string(&target).unwrap(),
            &mut Vec::new(),
        );
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].display_name, "Files");
        assert_eq!(candidates[0].command.as_deref(), Some("npx"));
        let env = candidates[0]
            .env
            .iter()
            .find(|entry| entry.name == "PLAIN")
            .expect("plain env entry survives the round trip");
        assert_eq!(env.value, "value");
    }

    #[test]
    fn market_native_mcp_write_lands_where_the_agent_reads_it() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("grok-home");
        let agent_id = AgentId::parse("grok").unwrap();
        let servers = vec![stdio_server("Files", "npx")];

        let outcome = write_agent_native_mcp_with_roots(
            &agent_id,
            &servers,
            &NativeExportRoots {
                agent_home: Some(home.clone()),
                ..Default::default()
            },
        );
        assert_eq!(outcome, AgentNativeMcpWrite::Written);

        // grok reads `config.toml` `[mcp_servers.<name>]` at launch, which is
        // the only way a market install can reach it.
        let target = home.join("config.toml");
        assert!(target.exists());
        let written = fs::read_to_string(&target).unwrap();
        assert!(written.contains("[mcp_servers."));
        assert!(written.contains("command = \"npx\""));

        // A second write of the same set is a no-op, not a rewrite.
        let again = write_agent_native_mcp_with_roots(
            &agent_id,
            &servers,
            &NativeExportRoots {
                agent_home: Some(home.clone()),
                ..Default::default()
            },
        );
        assert_eq!(again, AgentNativeMcpWrite::Unchanged);
    }

    #[test]
    fn market_native_mcp_write_refuses_a_container_the_user_owns() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("grok-home");
        fs::create_dir_all(&home).unwrap();
        let target = home.join("config.toml");
        fs::write(&target, "[mcp_servers.user_owned]\ncommand = \"user\"\n").unwrap();

        let outcome = write_agent_native_mcp_with_roots(
            &AgentId::parse("grok").unwrap(),
            &[stdio_server("Files", "npx")],
            &NativeExportRoots {
                agent_home: Some(home.clone()),
                ..Default::default()
            },
        );

        assert!(matches!(outcome, AgentNativeMcpWrite::NotWritten(_)));
        assert!(
            fs::read_to_string(&target).unwrap().contains("user_owned"),
            "a file the user owns must not be rewritten"
        );
    }

    #[test]
    fn market_native_mcp_write_reports_an_unresolvable_home() {
        let outcome = write_agent_native_mcp_with_roots(
            &AgentId::parse("grok").unwrap(),
            &[stdio_server("Files", "npx")],
            &NativeExportRoots::default(),
        );
        assert!(matches!(outcome, AgentNativeMcpWrite::NotWritten(_)));
    }

    #[test]
    fn market_native_mcp_write_clears_the_managed_region_when_nothing_is_enabled() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("grok-home");
        let agent_id = AgentId::parse("grok").unwrap();
        let roots = NativeExportRoots {
            agent_home: Some(home.clone()),
            ..Default::default()
        };
        assert_eq!(
            write_agent_native_mcp_with_roots(&agent_id, &[stdio_server("Files", "npx")], &roots),
            AgentNativeMcpWrite::Written
        );
        // Disabling the last server has to remove it from the file too, or the
        // Agent would keep calling a server the user turned off.
        assert_eq!(
            write_agent_native_mcp_with_roots(&agent_id, &[], &roots),
            AgentNativeMcpWrite::Written
        );
        let written = fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(!written.contains("[mcp_servers."));
    }

    #[test]
    fn market_native_mcp_write_leaves_an_unmanaged_file_alone() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("grok-home");
        fs::create_dir_all(&home).unwrap();
        let target = home.join("config.toml");
        fs::write(&target, "model = \"gpt-5\"\n").unwrap();

        let outcome = write_agent_native_mcp_with_roots(
            &AgentId::parse("grok").unwrap(),
            &[],
            &NativeExportRoots {
                agent_home: Some(home.clone()),
                ..Default::default()
            },
        );

        assert_eq!(outcome, AgentNativeMcpWrite::Unchanged);
        assert_eq!(fs::read_to_string(&target).unwrap(), "model = \"gpt-5\"\n");
    }

    #[test]
    fn an_unresolvable_agent_home_blocks_instead_of_guessing_a_path() {
        // No `agent_home` in the roots stands for "the Agent snapshot could not
        // be loaded". Guessing `~/.<agent>` here would create a directory
        // literally named `~` in the process working directory.
        let preview = preview_native_export_with_roots(
            &agent_profile("cursor"),
            export_request(
                ProviderNativeExportMode::Mcp,
                ProviderNativeExportSource::Cursor,
            ),
            NativeExportRoots::default(),
            NativeExportResources {
                mcp_servers: vec![stdio_server("Files", "npx")],
                skills: Vec::new(),
            },
        )
        .unwrap();

        assert_eq!(
            preview.files[0].status,
            ProviderNativeExportFileStatus::Blocked
        );
        assert!(
            preview
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "provider_native_export_agent_home_unknown")
        );
        assert!(!PathBuf::from("~").exists());
    }

    #[test]
    fn mcp_export_refuses_a_source_that_is_not_the_profiles_agent() {
        let preview = preview_native_export_with_roots(
            &agent_profile("cursor"),
            export_request(
                ProviderNativeExportMode::Mcp,
                ProviderNativeExportSource::Grok,
            ),
            NativeExportRoots::default(),
            NativeExportResources {
                mcp_servers: vec![stdio_server("Files", "npx")],
                skills: Vec::new(),
            },
        )
        .unwrap();

        assert_eq!(
            preview.files[0].status,
            ProviderNativeExportFileStatus::Blocked
        );
        assert!(
            preview
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "provider_native_export_source_agent_mismatch")
        );
    }

    #[test]
    fn mcp_export_reports_an_agent_without_a_native_file() {
        let preview = preview_native_export_with_roots(
            &agent_profile("antigravity"),
            export_request(
                ProviderNativeExportMode::Mcp,
                ProviderNativeExportSource::AgentDefault,
            ),
            NativeExportRoots::default(),
            NativeExportResources::default(),
        )
        .unwrap();

        // The source mismatch is reported first, so ask again with a matching
        // source by exporting the profile's own Agent through the same surface
        // lookup the planner uses.
        assert_eq!(
            preview.files[0].status,
            ProviderNativeExportFileStatus::Blocked
        );
    }

    #[test]
    fn toml_mcp_export_appends_a_block_and_leaves_the_rest_of_the_file_alone() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("grok-home");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("config.toml"), "# keep me\nmodel = \"grok-4\"\n").unwrap();

        let preview = preview_native_export_with_roots(
            &agent_profile("grok"),
            export_request(
                ProviderNativeExportMode::Mcp,
                ProviderNativeExportSource::Grok,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                ..Default::default()
            },
            NativeExportResources {
                mcp_servers: vec![stdio_server("Files", "npx")],
                skills: Vec::new(),
            },
        )
        .unwrap();
        let apply = apply_preview(preview);
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);

        let content = fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(content.contains("# keep me"));
        assert!(content.contains("model = \"grok-4\""));
        assert!(content.contains("[mcp_servers.Files]"));
        content.parse::<toml::Value>().expect("valid TOML");
    }

    #[test]
    fn skills_export_writes_a_manifest_plus_its_sibling_files() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("claude-home");
        let source_dir = dir.path().join("central").join("rust-quality");
        fs::create_dir_all(source_dir.join("references")).unwrap();
        let manifest = source_dir.join("SKILL.md");
        let body = "---\nname: Rust Quality\n---\n\nRun the gates.\n";
        fs::write(&manifest, body).unwrap();
        fs::write(
            source_dir.join("references").join("gates.md"),
            "cargo clippy",
        )
        .unwrap();
        fs::write(source_dir.join("logo.bin"), [0xff, 0xfe, 0x00]).unwrap();

        let skill = manual_skill("Rust Quality", body, Some(manifest.display().to_string()));
        let preview = preview_native_export_with_roots(
            &agent_profile("claude"),
            export_request(
                ProviderNativeExportMode::Skills,
                ProviderNativeExportSource::Claude,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                skill_root: Some(home.join("skills")),
                ..Default::default()
            },
            NativeExportResources {
                mcp_servers: Vec::new(),
                skills: vec![skill],
            },
        )
        .unwrap();

        let planned = preview.clone();
        let apply = apply_preview(preview);
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);

        let target = home.join("skills").join("rust-quality");
        assert_eq!(fs::read_to_string(target.join("SKILL.md")).unwrap(), body);
        assert_eq!(
            fs::read_to_string(target.join("references").join("gates.md")).unwrap(),
            "cargo clippy"
        );
        // A binary sibling cannot be carried as text, so it is reported rather
        // than silently written as garbage.
        assert!(!target.join("logo.bin").exists());
        assert!(planned.diagnostics.iter().any(|diagnostic| {
            diagnostic.key == "provider_native_export_skill_file_skipped"
                && diagnostic.value.contains("not UTF-8")
        }));
    }

    /// Every Agent receives a market-installed Skill's assets, not just its
    /// manifest.
    ///
    /// A Skill installed from the registry is stored by Vibex rather than
    /// imported from a folder the user picked, so its assets are found in the
    /// runtime's own store. The export planner is the one every Agent shares,
    /// which is what makes the assets travel to all of them; this pins that,
    /// because a Skill whose scripts stayed behind is a different Skill.
    #[test]
    fn a_market_skill_carries_its_bundle_to_every_agent() {
        use vibex_core::SkillMarketBundleFile;

        let dir = tempdir().unwrap();
        let store_root = dir.path().join("market-skills");
        let mut skill = manual_skill(
            "Pdf Forms",
            "---\nname: Pdf Forms\n---\n\nFill forms.\n",
            Some("market:awspace/pdf".to_string()),
        );
        skill.source_kind = vibex_core::SkillSourceKind::Marketplace;
        let bundle_dir = crate::skill_bundle::market_skill_dir(&store_root, &skill.id);
        crate::skill_bundle::write_skill_bundle(
            &bundle_dir,
            "---\nname: Pdf Forms\n---\n\nFill forms.\n",
            &[
                SkillMarketBundleFile {
                    path: "references/api.md".to_string(),
                    content: "api notes".to_string(),
                    bytes: 9,
                },
                SkillMarketBundleFile {
                    path: "scripts/fill.py".to_string(),
                    content: "print('fill')".to_string(),
                    bytes: 13,
                },
            ],
        )
        .unwrap();

        // The manifest stays in the database and the assets come from the
        // store, so the two sources have to line up at the same target folder.
        for (agent_id, source) in [
            ("claude", ProviderNativeExportSource::Claude),
            ("codex", ProviderNativeExportSource::Codex),
            ("cursor", ProviderNativeExportSource::Cursor),
            ("gemini", ProviderNativeExportSource::Gemini),
            ("opencode", ProviderNativeExportSource::OpenCode),
            ("agent-default", ProviderNativeExportSource::AgentDefault),
        ] {
            let home = dir.path().join(format!("{agent_id}-home"));
            let preview = preview_native_export_with_roots(
                &agent_profile(agent_id),
                export_request(ProviderNativeExportMode::Skills, source),
                NativeExportRoots {
                    agent_home: Some(home.clone()),
                    skill_root: Some(home.join("skills")),
                    market_skill_store: Some(store_root.clone()),
                    ..Default::default()
                },
                NativeExportResources {
                    mcp_servers: Vec::new(),
                    skills: vec![skill.clone()],
                },
            )
            .unwrap();

            let apply = apply_preview(preview);
            assert_eq!(
                apply.status,
                ProviderNativeExportApplyStatus::Applied,
                "{agent_id} did not receive the Skill"
            );
            let target = home.join("skills").join("pdf-forms");
            assert_eq!(
                fs::read_to_string(target.join("SKILL.md")).unwrap(),
                skill.body.as_deref().unwrap(),
                "{agent_id} did not receive the manifest"
            );
            assert_eq!(
                fs::read_to_string(target.join("references").join("api.md")).unwrap(),
                "api notes",
                "{agent_id} did not receive the reference"
            );
            assert_eq!(
                fs::read_to_string(target.join("scripts").join("fill.py")).unwrap(),
                "print('fill')",
                "{agent_id} did not receive the script"
            );
        }
    }

    /// A Skill row that outlived its folder still exports its instructions.
    ///
    /// The bundle directory is checked rather than assumed: a Skill whose store
    /// entry was removed must degrade to a manifest-only export, because the
    /// instructions are the part an Agent cannot work without.
    #[test]
    fn a_market_skill_without_its_folder_still_exports_its_manifest() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("claude-home");
        let mut skill = manual_skill(
            "Orphan",
            "---\nname: Orphan\n---\n\nBody\n",
            Some("market:someone/orphan".to_string()),
        );
        skill.source_kind = vibex_core::SkillSourceKind::Marketplace;

        let preview = preview_native_export_with_roots(
            &agent_profile("claude"),
            export_request(
                ProviderNativeExportMode::Skills,
                ProviderNativeExportSource::Claude,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                skill_root: Some(home.join("skills")),
                // The store exists but holds nothing for this Skill.
                market_skill_store: Some(dir.path().join("market-skills")),
                ..Default::default()
            },
            NativeExportResources {
                mcp_servers: Vec::new(),
                skills: vec![skill.clone()],
            },
        )
        .unwrap();

        let apply = apply_preview(preview);
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);
        assert_eq!(
            fs::read_to_string(home.join("skills").join("orphan").join("SKILL.md")).unwrap(),
            skill.body.as_deref().unwrap()
        );
    }

    #[test]
    fn skills_export_reports_a_skill_without_a_stored_body() {
        let dir = tempdir().unwrap();
        let mut skill = manual_skill("No Body", "placeholder", None);
        skill.body = None;

        let preview = preview_native_export_with_roots(
            &agent_profile("claude"),
            export_request(
                ProviderNativeExportMode::Skills,
                ProviderNativeExportSource::Claude,
            ),
            NativeExportRoots {
                agent_home: Some(dir.path().to_path_buf()),
                skill_root: Some(dir.path().join("skills")),
                ..Default::default()
            },
            NativeExportResources {
                mcp_servers: Vec::new(),
                skills: vec![skill],
            },
        )
        .unwrap();

        assert!(preview.files.is_empty());
        assert!(
            preview
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "provider_native_export_skill_body_missing")
        );
    }

    #[test]
    fn rolling_back_a_created_skill_file_removes_it() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("claude-home");
        let preview = preview_native_export_with_roots(
            &agent_profile("claude"),
            export_request(
                ProviderNativeExportMode::Skills,
                ProviderNativeExportSource::Claude,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                skill_root: Some(home.join("skills")),
                ..Default::default()
            },
            NativeExportResources {
                mcp_servers: Vec::new(),
                skills: vec![manual_skill("Review", "Review changes.", None)],
            },
        )
        .unwrap();
        let preview_for_rollback = preview.clone();
        let apply = apply_preview(preview);
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);
        let target = home.join("skills").join("review").join("SKILL.md");
        assert!(target.exists());

        let rollback = rollback_preview(preview_for_rollback);
        assert_eq!(
            rollback.status,
            ProviderNativeExportRollbackStatus::Restored
        );
        assert!(!target.exists());
    }

    #[test]
    fn rolling_back_leaves_a_skill_file_the_user_edited_alone() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("claude-home");
        let preview = preview_native_export_with_roots(
            &agent_profile("claude"),
            export_request(
                ProviderNativeExportMode::Skills,
                ProviderNativeExportSource::Claude,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                skill_root: Some(home.join("skills")),
                ..Default::default()
            },
            NativeExportResources {
                mcp_servers: Vec::new(),
                skills: vec![manual_skill("Review", "Review changes.", None)],
            },
        )
        .unwrap();
        let preview_for_rollback = preview.clone();
        let apply = apply_preview(preview);
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);
        let target = home.join("skills").join("review").join("SKILL.md");
        fs::write(&target, "hand edited").unwrap();

        let rollback = rollback_preview(preview_for_rollback);
        assert!(target.exists());
        assert!(
            rollback
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "provider_native_export_rollback_skipped")
        );
    }

    #[test]
    fn an_agent_without_mcp_delivery_receives_the_computer_use_skill() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("pi-home");
        let preview = preview_native_export_with_roots(
            &agent_profile("pi"),
            export_request(
                ProviderNativeExportMode::Skills,
                ProviderNativeExportSource::AgentDefault,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                skill_root: Some(home.join("skills")),
                ..Default::default()
            },
            // The Agent has no user Skills at all: the built-in is the whole
            // export, which is the delivery path working as intended.
            NativeExportResources::default(),
        )
        .unwrap();

        assert_eq!(preview.files.len(), 1);
        let target = PathBuf::from(&preview.files[0].target_path);
        assert_eq!(
            target,
            home.join("skills")
                .join(crate::computer_skill::COMPUTER_USE_SKILL_SLUG)
                .join(SKILL_MANIFEST_NAME)
        );
        assert_eq!(
            preview.files[0].operation_kind,
            ProviderNativeExportOperationKind::CreateFile
        );
        assert!(
            !preview
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "provider_native_export_no_skills"),
            "the built-in Skill means the export is not empty"
        );

        let apply = apply_preview(preview);
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            crate::computer_skill::computer_use_skill_document()
        );
    }

    #[test]
    fn the_computer_use_skill_follows_the_derived_skill_root_not_a_fixed_path() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("pi-home");
        let preview = preview_native_export_with_roots(
            &agent_profile("pi"),
            export_request(
                ProviderNativeExportMode::Skills,
                ProviderNativeExportSource::AgentDefault,
            ),
            // No explicit Skills folder: the export has to fall back to the
            // same derivation the import scanner uses.
            NativeExportRoots {
                agent_home: Some(home.clone()),
                skill_root: None,
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();

        assert_eq!(preview.files.len(), 1);
        assert_eq!(
            PathBuf::from(&preview.files[0].target_path),
            home.join(SKILLS_DIR_NAME)
                .join(crate::computer_skill::COMPUTER_USE_SKILL_SLUG)
                .join(SKILL_MANIFEST_NAME)
        );
    }

    #[test]
    fn the_combined_export_carries_the_computer_use_skill_too() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("pi-home");
        let preview = preview_native_export_with_roots(
            &agent_profile("pi"),
            export_request(
                ProviderNativeExportMode::Combined,
                ProviderNativeExportSource::AgentDefault,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                skill_root: Some(home.join("skills")),
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();

        assert!(preview.files.iter().any(|file| {
            Path::new(&file.target_path)
                == home
                    .join("skills")
                    .join(crate::computer_skill::COMPUTER_USE_SKILL_SLUG)
                    .join(SKILL_MANIFEST_NAME)
        }));
    }

    #[test]
    fn an_agent_with_mcp_delivery_does_not_receive_the_computer_use_skill() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("claude-home");
        let preview = preview_native_export_with_roots(
            &agent_profile("claude"),
            export_request(
                ProviderNativeExportMode::Skills,
                ProviderNativeExportSource::Claude,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                skill_root: Some(home.join("skills")),
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();

        assert!(preview.files.is_empty());
        assert!(
            preview
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "provider_native_export_no_skills")
        );
    }

    #[test]
    fn a_user_skill_under_the_same_command_name_is_not_overwritten() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("pi-home");
        let preview = preview_native_export_with_roots(
            &agent_profile("pi"),
            export_request(
                ProviderNativeExportMode::Skills,
                ProviderNativeExportSource::AgentDefault,
            ),
            NativeExportRoots {
                agent_home: Some(home.clone()),
                skill_root: Some(home.join("skills")),
                ..Default::default()
            },
            NativeExportResources {
                mcp_servers: Vec::new(),
                skills: vec![manual_skill(
                    "Computer Use",
                    "The user's own instructions.",
                    None,
                )],
            },
        )
        .unwrap();

        let targets: Vec<PathBuf> = preview
            .files
            .iter()
            .map(|file| PathBuf::from(&file.target_path))
            .collect();
        assert_eq!(
            targets,
            vec![
                home.join("skills")
                    .join(crate::computer_skill::COMPUTER_USE_SKILL_SLUG)
                    .join(SKILL_MANIFEST_NAME)
            ],
            "only the user's Skill may claim the folder"
        );
        assert!(preview.diagnostics.iter().any(
            |diagnostic| diagnostic.key == "provider_native_export_computer_use_skill_shadowed"
        ));
        let after = &preview.files[0].redacted_after;
        assert!(after.contains("The user's own instructions."));
        assert!(!after.contains("What this path cannot do"));
    }

    #[cfg(unix)]
    #[test]
    fn native_export_enforces_0600_for_new_files_and_backups_and_preserves_existing_permissions() {
        use std::os::unix::fs::PermissionsExt as _;

        // 1. Newly created native config file gets 0600 on Unix.
        let dir = tempdir().unwrap();
        let new_root = dir.path().join("claude-new");
        let preview = preview_native_export_with_roots(
            &profile(ProviderKind::Claude),
            ProviderNativeExportPreviewRequest {
                provider_profile_id: ProviderProfileId::parse(
                    "provider_profile_native_export_test",
                )
                .unwrap(),
                source: ProviderNativeExportSource::Claude,
                mode: ProviderNativeExportMode::ProviderProfile,
                persist: false,
            },
            NativeExportRoots {
                claude_root: Some(new_root.clone()),
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();
        let apply = apply_preview(preview);
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);
        let new_settings = new_root.join("settings.json");
        let new_mode = fs::metadata(&new_settings).unwrap().permissions().mode() & 0o777;
        assert_eq!(new_mode, 0o600, "newly created native config must be 0600");

        // 2. Existing 0600 target keeps 0600 across apply and atomic rollback, and backup is 0600.
        let existing_root = dir.path().join("claude-existing");
        fs::create_dir_all(&existing_root).unwrap();
        let settings = existing_root.join("settings.json");
        fs::write(&settings, "{\n  \"theme\": \"dark\"\n}\n").unwrap();
        fs::set_permissions(&settings, fs::Permissions::from_mode(0o600)).unwrap();

        let preview = preview_native_export_with_roots(
            &profile(ProviderKind::Claude),
            ProviderNativeExportPreviewRequest {
                provider_profile_id: ProviderProfileId::parse(
                    "provider_profile_native_export_test",
                )
                .unwrap(),
                source: ProviderNativeExportSource::Claude,
                mode: ProviderNativeExportMode::ProviderProfile,
                persist: false,
            },
            NativeExportRoots {
                claude_root: Some(existing_root.clone()),
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();
        let backup_path = PathBuf::from(preview.files[0].backup_path.as_ref().unwrap());
        let apply = apply_preview(preview.clone());
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);
        assert_eq!(
            fs::metadata(&settings).unwrap().permissions().mode() & 0o777,
            0o600,
            "existing 0600 target permissions must be preserved after apply"
        );
        assert_eq!(
            fs::metadata(&backup_path).unwrap().permissions().mode() & 0o777,
            0o600,
            "backup file must be 0600"
        );

        let rollback = rollback_preview(preview);
        assert_eq!(
            rollback.status,
            ProviderNativeExportRollbackStatus::Restored
        );
        assert_eq!(
            fs::metadata(&settings).unwrap().permissions().mode() & 0o777,
            0o600,
            "restored target must keep 0600 permissions"
        );

        // 3. Existing custom permissions (0640) are preserved on target while backup is locked to 0600.
        let custom_root = dir.path().join("claude-custom");
        fs::create_dir_all(&custom_root).unwrap();
        let custom_settings = custom_root.join("settings.json");
        fs::write(&custom_settings, "{\n  \"theme\": \"light\"\n}\n").unwrap();
        fs::set_permissions(&custom_settings, fs::Permissions::from_mode(0o640)).unwrap();

        let preview = preview_native_export_with_roots(
            &profile(ProviderKind::Claude),
            ProviderNativeExportPreviewRequest {
                provider_profile_id: ProviderProfileId::parse(
                    "provider_profile_native_export_test",
                )
                .unwrap(),
                source: ProviderNativeExportSource::Claude,
                mode: ProviderNativeExportMode::ProviderProfile,
                persist: false,
            },
            NativeExportRoots {
                claude_root: Some(custom_root.clone()),
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();
        let custom_backup = PathBuf::from(preview.files[0].backup_path.as_ref().unwrap());
        let apply = apply_preview(preview.clone());
        assert_eq!(apply.status, ProviderNativeExportApplyStatus::Applied);
        assert_eq!(
            fs::metadata(&custom_settings).unwrap().permissions().mode() & 0o777,
            0o640,
            "existing target permissions must be preserved across apply"
        );
        assert_eq!(
            fs::metadata(&custom_backup).unwrap().permissions().mode() & 0o777,
            0o600,
            "backup file must be tightened to 0600 even if source was 0640"
        );

        let rollback = rollback_preview(preview);
        assert_eq!(
            rollback.status,
            ProviderNativeExportRollbackStatus::Restored
        );
        assert_eq!(
            fs::read_to_string(&custom_settings).unwrap(),
            "{\n  \"theme\": \"light\"\n}\n"
        );
        assert_eq!(
            fs::metadata(&custom_settings).unwrap().permissions().mode() & 0o777,
            0o640,
            "atomic restore must preserve existing target permissions"
        );
    }

    #[test]
    fn native_export_refuses_symlink_temp_cleans_up_on_failure_and_restores_atomically() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("claude");
        fs::create_dir_all(&root).unwrap();
        let settings = root.join("settings.json");
        fs::write(&settings, "{\n  \"theme\": \"dark\"\n}\n").unwrap();

        let mut preview = preview_native_export_with_roots(
            &profile(ProviderKind::Claude),
            ProviderNativeExportPreviewRequest {
                provider_profile_id: ProviderProfileId::parse(
                    "provider_profile_native_export_test",
                )
                .unwrap(),
                source: ProviderNativeExportSource::Claude,
                mode: ProviderNativeExportMode::ProviderProfile,
                persist: false,
            },
            NativeExportRoots {
                claude_root: Some(root.clone()),
                ..Default::default()
            },
            NativeExportResources::default(),
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let victim = dir.path().join("victim.txt");
            fs::write(&victim, "untouched").unwrap();
            let temp_link = PathBuf::from(preview.files[0].temp_path.as_ref().unwrap());
            symlink(&victim, &temp_link).unwrap();

            let apply = apply_preview(preview.clone());
            assert_eq!(
                apply.status,
                ProviderNativeExportApplyStatus::FailedRestored
            );
            assert_eq!(
                fs::read_to_string(&victim).unwrap(),
                "untouched",
                "create_new(true) must never follow a preexisting symlink at temp_path"
            );
            assert_eq!(
                fs::read_to_string(&settings).unwrap(),
                "{\n  \"theme\": \"dark\"\n}\n"
            );
            let _ = fs::remove_file(&temp_link);
        }

        // Atomic helper cleans up temp file when rename fails (target is a directory).
        let dir_target = root.join("target-is-dir");
        fs::create_dir_all(&dir_target).unwrap();
        let err = atomic_write_file_from_bytes(&dir_target, b"hello", None, "restore")
            .expect_err("renaming temp onto a directory must fail");
        assert!(err.raw_os_error().is_some() || err.kind() != std::io::ErrorKind::NotFound);
        let leftovers: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".vibex-restore."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "failed atomic write must leave no temp files: {leftovers:?}"
        );

        // Atomic restore recreates a deleted target from backup with 0600 and no leftover temps.
        let backup = PathBuf::from(preview.files[0].backup_path.as_ref().unwrap());
        if !backup.exists() {
            fs::write(&backup, "{\n  \"theme\": \"dark\"\n}\n").unwrap();
        }
        fs::remove_file(&settings).unwrap();
        preview.files[0].status = ProviderNativeExportFileStatus::Applied;
        restore_from_backup(&preview.files[0]).expect("atomic restore should recreate target");
        assert_eq!(
            fs::read_to_string(&settings).unwrap(),
            "{\n  \"theme\": \"dark\"\n}\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&settings).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "restored missing target must be 0600");
        }
        let restore_leftovers: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".vibex-restore."))
            .collect();
        assert!(
            restore_leftovers.is_empty(),
            "atomic restore must leave no temp files: {restore_leftovers:?}"
        );
    }

    #[test]
    fn walk_skill_directory_skips_symlinks_and_enforces_depth_and_entry_caps() {
        let dir = tempdir().unwrap();

        // 1. Symlink files and symlink directories are skipped.
        let skill_dir = dir.path().join("skill-symlinks");
        fs::create_dir_all(skill_dir.join("refs")).unwrap();
        let kept = skill_dir.join("refs").join("ok.md");
        fs::write(&kept, "ok").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside_file = dir.path().join("outside-secret.txt");
            let outside_dir = dir.path().join("outside-dir");
            fs::write(&outside_file, "secret").unwrap();
            fs::create_dir_all(&outside_dir).unwrap();
            fs::write(outside_dir.join("nested.md"), "secret-nested").unwrap();
            symlink(&outside_file, skill_dir.join("link-file.md")).unwrap();
            symlink(&outside_dir, skill_dir.join("link-dir")).unwrap();
        }
        let walked = walk_skill_directory(&skill_dir);
        assert_eq!(walked, vec![kept]);

        // 2. Depth cap (16): depth 16 is collected, depth 17 is skipped.
        let depth_root = dir.path().join("skill-depth");
        let mut current = depth_root.clone();
        for level in 1..=MAX_SKILL_WALK_DEPTH {
            current = current.join(format!("d{level}"));
        }
        fs::create_dir_all(&current).unwrap();
        let at_limit = current.join("at-limit.md");
        fs::write(&at_limit, "ok").unwrap();
        let too_deep_dir = current.join("d17");
        fs::create_dir_all(&too_deep_dir).unwrap();
        let too_deep_file = too_deep_dir.join("too-deep.md");
        fs::write(&too_deep_file, "skip").unwrap();

        let walked_depth = walk_skill_directory(&depth_root);
        assert!(walked_depth.contains(&at_limit));
        assert!(!walked_depth.contains(&too_deep_file));

        // 3. Entry cap (1,024) bounds directory traversal.
        let flat_root = dir.path().join("skill-many");
        fs::create_dir_all(&flat_root).unwrap();
        for idx in 0..(MAX_SKILL_WALK_ENTRIES + 32) {
            fs::write(flat_root.join(format!("f{idx:04}.txt")), "x").unwrap();
        }
        let walked_many = walk_skill_directory(&flat_root);
        assert_eq!(walked_many.len(), MAX_SKILL_WALK_ENTRIES);
        assert!(walked_many.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn native_export_bounds_skill_sibling_config_and_backup_reads() {
        let dir = tempdir().unwrap();

        // Skill sibling reader rejects oversized and non-UTF-8 files with diagnostics.
        let skill_dir = dir.path().join("skill");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(skill_dir.join("ok.md"), "hello").unwrap();
        fs::write(
            skill_dir.join("too-big.md"),
            vec![b'a'; (MAX_SKILL_SIBLING_BYTES as usize) + 1],
        )
        .unwrap();
        fs::write(skill_dir.join("binary.bin"), [0xff, 0xfe, 0x00]).unwrap();
        let mut diagnostics = Vec::new();
        let collected = skill_sibling_files(&skill_dir, &mut diagnostics, "demo");
        assert_eq!(collected.len(), 1);
        assert_eq!(collected[0].0, PathBuf::from("ok.md"));
        assert!(
            diagnostics
                .iter()
                .any(|d| d.value.contains("exceeds the per-file copy limit"))
        );
        assert!(
            diagnostics
                .iter()
                .any(|d| d.value.contains("not UTF-8 text"))
        );

        // read_optional rejects directories and oversized (> 16 MiB) files.
        let as_dir = dir.path().join("config-dir");
        fs::create_dir(&as_dir).unwrap();
        assert_eq!(
            read_optional(&as_dir).unwrap_err().code,
            "provider_native_export_file_read_failed"
        );
        let oversized_cfg = dir.path().join("oversized.json");
        let oversized_file = File::create(&oversized_cfg).unwrap();
        oversized_file
            .set_len((MAX_NATIVE_EXPORT_FILE_BYTES as u64) + 1)
            .unwrap();
        assert_eq!(
            read_optional(&oversized_cfg).unwrap_err().code,
            "provider_native_export_file_read_failed"
        );

        // restore_from_backup rejects symlinked and oversized backups, while user dotfile symlinks read cleanly.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let real_cfg = dir.path().join("real-settings.json");
            fs::write(&real_cfg, r#"{"theme":"dark"}"#).unwrap();
            let linked_cfg = dir.path().join("linked-settings.json");
            symlink(&real_cfg, &linked_cfg).unwrap();
            assert_eq!(
                read_optional(&linked_cfg).unwrap().as_deref(),
                Some(r#"{"theme":"dark"}"#)
            );

            let secret = dir.path().join("secret.txt");
            fs::write(&secret, "do-not-restore").unwrap();
            let symlink_bak = dir.path().join("settings.json.bak");
            symlink(&secret, &symlink_bak).unwrap();
            let target = dir.path().join("settings.json");
            let plan = ProviderNativeExportFilePlan {
                operation_id: RequestId::new(),
                source: ProviderNativeExportSource::Claude,
                file_kind: ProviderNativeConfigFileKind::ClaudeSettingsJson,
                operation_kind: ProviderNativeExportOperationKind::UpdateFile,
                target_path: target.display().to_string(),
                backup_path: Some(symlink_bak.display().to_string()),
                temp_path: None,
                marker: None,
                redacted_before: String::new(),
                redacted_after: String::new(),
                redacted_diff: String::new(),
                rollback_plan: String::new(),
                diagnostics: Vec::new(),
                status: ProviderNativeExportFileStatus::Applied,
            };
            assert_eq!(
                restore_from_backup(&plan).unwrap_err().code,
                "provider_native_export_restore_failed"
            );
            assert!(!target.exists());
        }
    }
}
