//! Portable `.vibex-bot.tar.gz` migration bundle exporter & importer (`P2-T10`).
//!
//! Designed for migrating a Bot cleanly from a local Desktop machine onto a
//! self-hosted `apps/server` instance (or sharing a Bot definition):
//! - Scrubs API keys, tokens, and PEM blocks from `SOUL.md` and optional memory
//!   files via `redact_secrets` before packaging;
//! - Never exports host-local IDs (`allowed_project_ids`, `home_workspace_id`,
//!   `home_session_id`, `accepted_offers`, auth contexts);
//! - Verifies manifest version, SHA-256 checksum, and rejects any path
//!   traversal (`..` or absolute paths) during import.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use base64::Engine as _;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use vibex_core::{
    BotBundleManifest, BotExportBundleResult, BotRecord, VibexError, VibexResult, unix_timestamp_ms,
};

use crate::home_fs::{BotHomeFs, sha256_hex};
use crate::redaction::redact_secrets;

pub const BOT_BUNDLE_FORMAT_VERSION: u32 = 1;

/// Decoded and verified contents extracted from a `.vibex-bot.tar.gz` bundle.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedBotBundle {
    pub manifest: BotBundleManifest,
    pub soul: String,
    pub global_memory: Option<String>,
    pub topic_memories: BTreeMap<String, String>,
}

/// Exports a Bot into a credential-scrubbed `.vibex-bot.tar.gz` archive encoded
/// as base64 inside `BotExportBundleResult`.
pub fn export_bot_bundle(
    bot: &BotRecord,
    home_fs: &BotHomeFs,
    include_memory: bool,
) -> VibexResult<BotExportBundleResult> {
    let mut total_redactions = 0usize;

    let soul_redacted = redact_secrets(&bot.soul);
    total_redactions += soul_redacted.redaction_count;
    let clean_soul = soul_redacted.sanitized;

    let desc_redacted = redact_secrets(&bot.description);
    total_redactions += desc_redacted.redaction_count;

    let paths = home_fs.paths_for_slug(&bot.slug);
    let mut memory_files: BTreeMap<String, String> = BTreeMap::new();
    if include_memory {
        if paths.memory_md_path.exists()
            && let Ok(raw) = std::fs::read_to_string(&paths.memory_md_path)
        {
            let res = redact_secrets(&raw);
            total_redactions += res.redaction_count;
            memory_files.insert("memory/MEMORY.md".to_string(), res.sanitized);
        }
        if paths.memory_dir.exists()
            && let Ok(entries) = std::fs::read_dir(&paths.memory_dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !file_name.ends_with(".md")
                    || file_name == "MEMORY.md"
                    || file_name == "archive.md"
                {
                    continue;
                }
                if let Ok(raw) = std::fs::read_to_string(&path) {
                    let res = redact_secrets(&raw);
                    total_redactions += res.redaction_count;
                    memory_files.insert(format!("memory/topics/{file_name}"), res.sanitized);
                }
            }
        }
    }

    let manifest = BotBundleManifest {
        format_version: BOT_BUNDLE_FORMAT_VERSION,
        exported_at_ms: unix_timestamp_ms(),
        name: bot.name.clone(),
        slug: bot.slug.clone(),
        description: desc_redacted.sanitized,
        template_id: bot.template_id,
        avatar: bot.avatar.clone(),
        reply_style: bot.reply_style,
        autonomy_preset: bot.autonomy_preset,
        memory_config: bot.memory_config.clone(),
        look_around: bot.look_around.clone(),
        includes_memory: include_memory,
        soul_sha256: sha256_hex(clean_soul.as_bytes()),
    };

    let manifest_json = serde_json::to_vec_pretty(&manifest).map_err(|err| {
        VibexError::storage(
            "bot_bundle_manifest_encode_failed",
            format!("failed to encode bundle manifest: {err}"),
        )
    })?;

    let mut gz_buf = Vec::new();
    {
        let encoder = GzEncoder::new(&mut gz_buf, Compression::default());
        let mut tar_builder = tar::Builder::new(encoder);

        append_bytes(&mut tar_builder, "manifest.json", &manifest_json)?;
        append_bytes(&mut tar_builder, "SOUL.md", clean_soul.as_bytes())?;
        for (rel_path, content) in &memory_files {
            append_bytes(&mut tar_builder, rel_path, content.as_bytes())?;
        }

        let encoder = tar_builder.into_inner().map_err(|err| {
            VibexError::storage(
                "bot_bundle_tar_finish_failed",
                format!("failed to finalize tar archive: {err}"),
            )
        })?;
        encoder.finish().map_err(|err| {
            VibexError::storage(
                "bot_bundle_gzip_finish_failed",
                format!("failed to finalize gzip stream: {err}"),
            )
        })?;
    }

    let archive_base64 = base64::engine::general_purpose::STANDARD.encode(&gz_buf);
    let file_name = format!("{}.vibex-bot.tar.gz", bot.slug);

    Ok(BotExportBundleResult {
        file_name,
        manifest,
        archive_base64,
        redacted_secret_count: total_redactions,
    })
}

/// Decodes and validates a `.vibex-bot.tar.gz` base64 archive, applying a
/// second-pass secret scrub on imported text and rejecting path traversal.
pub fn import_bot_bundle_from_base64(archive_base64: &str) -> VibexResult<ImportedBotBundle> {
    let raw_bytes = base64::engine::general_purpose::STANDARD
        .decode(archive_base64.trim())
        .map_err(|err| {
            VibexError::validation(
                "bot_bundle_invalid_base64",
                format!("invalid base64 bot bundle: {err}"),
            )
        })?;
    import_bot_bundle_bytes(&raw_bytes)
}

/// Decodes and validates raw `.vibex-bot.tar.gz` bytes.
pub fn import_bot_bundle_bytes(archive_bytes: &[u8]) -> VibexResult<ImportedBotBundle> {
    let decoder = GzDecoder::new(Cursor::new(archive_bytes));
    let mut archive = tar::Archive::new(decoder);

    let mut manifest: Option<BotBundleManifest> = None;
    let mut soul: Option<String> = None;
    let mut global_memory: Option<String> = None;
    let mut topic_memories: BTreeMap<String, String> = BTreeMap::new();

    let entries = archive.entries().map_err(|err| {
        VibexError::validation(
            "bot_bundle_corrupt_archive",
            format!("failed to read tar.gz entries: {err}"),
        )
    })?;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|err| {
            VibexError::validation(
                "bot_bundle_corrupt_entry",
                format!("corrupt archive entry: {err}"),
            )
        })?;
        let path = entry.path().map_err(|err| {
            VibexError::validation(
                "bot_bundle_invalid_path",
                format!("invalid entry path: {err}"),
            )
        })?;
        let rel = path.to_string_lossy().replace('\\', "/");
        if rel.starts_with('/') || rel.split('/').any(|seg| seg == "..") {
            return Err(VibexError::validation(
                "bot_bundle_path_traversal",
                format!("unsafe archive path `{rel}` rejected"),
            ));
        }

        let mut content = String::new();
        entry.read_to_string(&mut content).map_err(|err| {
            VibexError::validation(
                "bot_bundle_unreadable_entry",
                format!("failed to read `{rel}` as UTF-8: {err}"),
            )
        })?;

        match rel.as_str() {
            "manifest.json" => {
                let parsed: BotBundleManifest = serde_json::from_str(&content).map_err(|err| {
                    VibexError::validation(
                        "bot_bundle_invalid_manifest",
                        format!("invalid manifest.json: {err}"),
                    )
                })?;
                if parsed.format_version != BOT_BUNDLE_FORMAT_VERSION {
                    return Err(VibexError::validation(
                        "bot_bundle_unsupported_version",
                        format!("unsupported bundle version {}", parsed.format_version),
                    ));
                }
                manifest = Some(parsed);
            }
            "SOUL.md" => {
                soul = Some(redact_secrets(&content).sanitized);
            }
            "memory/MEMORY.md" => {
                global_memory = Some(redact_secrets(&content).sanitized);
            }
            other if other.starts_with("memory/topics/") && other.ends_with(".md") => {
                let topic_file = other.trim_start_matches("memory/topics/");
                let slug = topic_file.trim_end_matches(".md").to_string();
                if !slug.is_empty() && !slug.contains('/') {
                    topic_memories.insert(slug, redact_secrets(&content).sanitized);
                }
            }
            _ => {
                // Ignore unknown extra files safely.
            }
        }
    }

    let manifest = manifest.ok_or_else(|| {
        VibexError::validation(
            "bot_bundle_missing_manifest",
            "bundle is missing manifest.json",
        )
    })?;
    let soul = soul.ok_or_else(|| {
        VibexError::validation("bot_bundle_missing_soul", "bundle is missing SOUL.md")
    })?;
    if sha256_hex(soul.as_bytes()) != manifest.soul_sha256 {
        return Err(VibexError::validation(
            "bot_bundle_soul_checksum_mismatch",
            "SOUL.md checksum does not match manifest",
        ));
    }

    Ok(ImportedBotBundle {
        manifest,
        soul,
        global_memory,
        topic_memories,
    })
}

fn append_bytes<W: std::io::Write>(
    builder: &mut tar::Builder<W>,
    rel_path: &str,
    bytes: &[u8],
) -> VibexResult<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o600);
    header.set_cksum();
    builder
        .append_data(&mut header, rel_path, Cursor::new(bytes))
        .map_err(|err| {
            VibexError::storage(
                "bot_bundle_tar_append_failed",
                format!("failed to write `{rel_path}` to archive: {err}"),
            )
        })
}

#[cfg(test)]
mod tests {
    use vibex_core::{
        AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy, BotId,
        BotLookAroundConfig, BotMemoryConfig, BotReplyStyle, BotTemplateId, ProjectId,
        SessionToolSettings, WorkspaceId,
    };

    use super::*;

    #[test]
    fn bundle_round_trip_scrubs_secrets_and_restores_memory() {
        let tmp_root = std::env::temp_dir().join(format!(
            "vibex-bot-bundle-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let home_fs = BotHomeFs::new(tmp_root.clone());
        let paths = home_fs
            .ensure_bot_layout("partner-bot", "Partner Bot", "# Soul")
            .unwrap();
        std::fs::write(
            &paths.memory_md_path,
            "# Memory\n- Prefer cargo test\n- Leak ghp_1234567890abcdefghijklmnopqrstuvwxyz1234\n",
        )
        .unwrap();

        let bot = BotRecord {
            id: BotId::new(),
            slug: "partner-bot".to_string(),
            name: "Partner Bot".to_string(),
            description: "Token sk-proj-abcdefghijklmnopqrstuvwxyz1234567890".to_string(),
            template_id: Some(BotTemplateId::EngineeringPartner),
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::Concise,
            soul: "# Soul\nAlways verify before replying.\nSecret Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc123def456".to_string(),
            soul_sha256: "old".to_string(),
            paused: false,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::StandardEngineering,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::DelegateCodeWork,
            allowed_project_ids: vec![ProjectId::new()],
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: None,
            accepted_offers: vec!["authorize_project:proj_1".to_string()],
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: 1_750_000_000_000,
            updated_at_ms: 1_750_000_000_000,
            archived_at_ms: None,
        };

        let exported = export_bot_bundle(&bot, &home_fs, true).unwrap();
        assert_eq!(exported.file_name, "partner-bot.vibex-bot.tar.gz");
        assert!(exported.redacted_secret_count >= 2);

        let imported = import_bot_bundle_from_base64(&exported.archive_base64).unwrap();
        assert_eq!(imported.manifest.name, "Partner Bot");
        assert!(!imported.soul.contains("eyJhbGciOi"));
        assert!(!imported.manifest.description.contains("sk-proj-"));
        let mem = imported.global_memory.expect("memory included");
        assert!(mem.contains("Prefer cargo test"));
        assert!(!mem.contains("ghp_1234567890"));

        let _ = std::fs::remove_dir_all(&tmp_root);
    }
}
