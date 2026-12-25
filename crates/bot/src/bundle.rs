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

use crate::home_fs::{
    BotHomeFs, is_reserved_memory_topic, sanitize_filename_component, sha256_hex,
};
use crate::redaction::redact_secrets;

pub const BOT_BUNDLE_FORMAT_VERSION: u32 = 1;
pub const BOT_BUNDLE_MAX_ARCHIVE_BYTES: usize = 4 * 1024 * 1024;
pub const BOT_BUNDLE_MAX_ENTRIES: usize = 64;
pub const BOT_BUNDLE_MAX_ENTRY_BYTES: u64 = 512 * 1024;
pub const BOT_BUNDLE_MAX_TOTAL_UNCOMPRESSED_BYTES: u64 = 4 * 1024 * 1024;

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
        for dir in [&paths.memory_topics_dir, &paths.memory_dir] {
            if !dir.exists() {
                continue;
            }
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if !file_name.ends_with(".md")
                        || file_name.eq_ignore_ascii_case("MEMORY.md")
                        || file_name.eq_ignore_ascii_case("archive.md")
                    {
                        continue;
                    }
                    let topic_key = format!("memory/topics/{file_name}");
                    if memory_files.contains_key(&topic_key) {
                        continue;
                    }
                    if let Ok(raw) = std::fs::read_to_string(&path) {
                        let res = redact_secrets(&raw);
                        total_redactions += res.redaction_count;
                        memory_files.insert(topic_key, res.sanitized);
                    }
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
    let trimmed = archive_base64.trim();
    if trimmed.len() > BOT_BUNDLE_MAX_ARCHIVE_BYTES.saturating_mul(2) {
        return Err(VibexError::validation(
            "bot_bundle_too_large",
            format!(
                "bot bundle exceeds maximum encoded archive size ({} bytes)",
                BOT_BUNDLE_MAX_ARCHIVE_BYTES
            ),
        ));
    }
    let raw_bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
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
    if archive_bytes.len() > BOT_BUNDLE_MAX_ARCHIVE_BYTES {
        return Err(VibexError::validation(
            "bot_bundle_too_large",
            format!(
                "bot bundle exceeds maximum compressed size of {} bytes",
                BOT_BUNDLE_MAX_ARCHIVE_BYTES
            ),
        ));
    }
    let decoder = GzDecoder::new(Cursor::new(archive_bytes));
    let mut archive = tar::Archive::new(decoder);

    let mut manifest: Option<BotBundleManifest> = None;
    let mut soul: Option<String> = None;
    let mut global_memory: Option<String> = None;
    let mut topic_memories: BTreeMap<String, String> = BTreeMap::new();
    let mut entry_count = 0usize;
    let mut total_uncompressed_bytes = 0u64;

    let entries = archive.entries().map_err(|err| {
        VibexError::validation(
            "bot_bundle_corrupt_archive",
            format!("failed to read tar.gz entries: {err}"),
        )
    })?;

    for entry_res in entries {
        entry_count += 1;
        if entry_count > BOT_BUNDLE_MAX_ENTRIES {
            return Err(VibexError::validation(
                "bot_bundle_too_many_entries",
                format!("bot bundle exceeds maximum entry count ({BOT_BUNDLE_MAX_ENTRIES})"),
            ));
        }
        let entry = entry_res.map_err(|err| {
            VibexError::validation(
                "bot_bundle_corrupt_entry",
                format!("corrupt archive entry: {err}"),
            )
        })?;
        let entry_type = entry.header().entry_type();
        if !entry_type.is_dir() && !entry_type.is_file() {
            return Err(VibexError::validation(
                "bot_bundle_unsupported_entry_type",
                "bot bundle may only contain regular files",
            ));
        }
        let path = entry.path().map_err(|err| {
            VibexError::validation(
                "bot_bundle_invalid_path",
                format!("invalid entry path: {err}"),
            )
        })?;
        let mut rel = path.to_string_lossy().replace('\\', "/");
        if rel.starts_with('/') || rel.contains('\0') || rel.split('/').any(|seg| seg == "..") {
            return Err(VibexError::validation(
                "bot_bundle_path_traversal",
                format!("unsafe archive path `{rel}` rejected"),
            ));
        }
        while let Some(stripped) = rel.strip_prefix("./") {
            rel = stripped.to_string();
        }
        if entry_type.is_dir() {
            continue;
        }
        if rel.is_empty() || rel == "." || rel.ends_with('/') {
            return Err(VibexError::validation(
                "bot_bundle_invalid_path",
                format!("invalid archive path `{}`", path.display()),
            ));
        }

        let declared_size = entry.size();
        if declared_size > BOT_BUNDLE_MAX_ENTRY_BYTES {
            return Err(VibexError::validation(
                "bot_bundle_entry_too_large",
                format!(
                    "archive entry `{rel}` exceeds maximum size of {BOT_BUNDLE_MAX_ENTRY_BYTES} bytes"
                ),
            ));
        }
        let mut raw_buf = Vec::with_capacity(declared_size.min(64 * 1024) as usize);
        entry
            .take(BOT_BUNDLE_MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut raw_buf)
            .map_err(|err| {
                VibexError::validation(
                    "bot_bundle_unreadable_entry",
                    format!("failed to read `{rel}`: {err}"),
                )
            })?;
        if raw_buf.len() as u64 > BOT_BUNDLE_MAX_ENTRY_BYTES {
            return Err(VibexError::validation(
                "bot_bundle_entry_too_large",
                format!(
                    "archive entry `{rel}` exceeds maximum size of {BOT_BUNDLE_MAX_ENTRY_BYTES} bytes"
                ),
            ));
        }
        total_uncompressed_bytes = total_uncompressed_bytes.saturating_add(raw_buf.len() as u64);
        if total_uncompressed_bytes > BOT_BUNDLE_MAX_TOTAL_UNCOMPRESSED_BYTES {
            return Err(VibexError::validation(
                "bot_bundle_uncompressed_too_large",
                format!(
                    "bot bundle exceeds maximum uncompressed size of {BOT_BUNDLE_MAX_TOTAL_UNCOMPRESSED_BYTES} bytes"
                ),
            ));
        }

        let content = String::from_utf8(raw_buf).map_err(|err| {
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
                let raw_slug = topic_file.trim_end_matches(".md");
                if raw_slug.is_empty() || raw_slug.contains('/') {
                    continue;
                }
                if is_reserved_memory_topic(raw_slug) {
                    return Err(VibexError::validation(
                        "bot_bundle_reserved_topic_name",
                        format!("topic archive entry `{other}` uses a reserved memory filename"),
                    ));
                }
                let safe_slug = sanitize_filename_component(raw_slug);
                topic_memories.insert(safe_slug, redact_secrets(&content).sanitized);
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
            peer_link_preset: vibex_core::BotPeerLinkPreset::Off,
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

    fn build_custom_archive(
        build: impl FnOnce(&mut tar::Builder<flate2::write::GzEncoder<Vec<u8>>>),
    ) -> String {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(encoder);
        build(&mut tar);
        let gz = tar.into_inner().unwrap();
        let bytes = gz.finish().unwrap();
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn bundle_import_rejects_symlinks_reserved_topics_and_oversized_entries() {
        // 1. Symlink entry must be rejected
        let symlink_b64 = build_custom_archive(|tar| {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            tar.append_link(&mut header, "memory/topics/link.md", "/etc/passwd")
                .unwrap();
        });
        let err = import_bot_bundle_from_base64(&symlink_b64).expect_err("reject symlink");
        assert_eq!(err.code, "bot_bundle_unsupported_entry_type");

        // 2. Reserved topic filename (`memory/topics/MEMORY.md`) must be rejected
        let reserved_b64 = build_custom_archive(|tar| {
            append_bytes(tar, "memory/topics/MEMORY.md", b"# spoofed").unwrap();
        });
        let err = import_bot_bundle_from_base64(&reserved_b64).expect_err("reject reserved topic");
        assert_eq!(err.code, "bot_bundle_reserved_topic_name");

        // 3. Entry exceeding BOT_BUNDLE_MAX_ENTRY_BYTES must be rejected
        let huge_b64 = build_custom_archive(|tar| {
            let payload = vec![b'A'; (BOT_BUNDLE_MAX_ENTRY_BYTES as usize) + 128];
            append_bytes(tar, "SOUL.md", &payload).unwrap();
        });
        let err = import_bot_bundle_from_base64(&huge_b64).expect_err("reject oversized entry");
        assert_eq!(err.code, "bot_bundle_entry_too_large");
    }

    fn append_raw_entry<W: std::io::Write>(
        builder: &mut tar::Builder<W>,
        raw_path: &str,
        entry_type: tar::EntryType,
        bytes: &[u8],
    ) {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(entry_type);
        header.set_size(bytes.len() as u64);
        header.set_mode(if entry_type.is_dir() { 0o700 } else { 0o600 });
        let name_field = &mut header.as_gnu_mut().expect("gnu header").name;
        let path_bytes = raw_path.as_bytes();
        assert!(path_bytes.len() < name_field.len());
        name_field[..path_bytes.len()].copy_from_slice(path_bytes);
        name_field[path_bytes.len()..].fill(0);
        header.set_cksum();
        builder
            .append(&header, Cursor::new(bytes))
            .expect("append raw tar entry");
    }

    #[test]
    fn bundle_import_accepts_dot_slash_prefixed_tar_entries_and_rejects_empty_file_paths() {
        let soul = "# Soul\nCheck CI before merging.\n";
        let manifest = BotBundleManifest {
            format_version: BOT_BUNDLE_FORMAT_VERSION,
            exported_at_ms: 1_750_000_000_000,
            name: "Dot Slash Bot".to_string(),
            slug: "dot-slash-bot".to_string(),
            description: "Packaged with tar -czf bundle.vibexbot .".to_string(),
            template_id: Some(BotTemplateId::EngineeringPartner),
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::Concise,
            autonomy_preset: BotAutonomyPreset::StandardEngineering,
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            includes_memory: true,
            soul_sha256: sha256_hex(soul.as_bytes()),
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();

        let dot_slash_b64 = build_custom_archive(|tar| {
            append_raw_entry(tar, ".", tar::EntryType::Directory, b"");
            append_raw_entry(tar, "./", tar::EntryType::Directory, b"");
            append_raw_entry(tar, "./memory/", tar::EntryType::Directory, b"");
            append_raw_entry(tar, "./memory/topics/", tar::EntryType::Directory, b"");
            append_raw_entry(
                tar,
                "./manifest.json",
                tar::EntryType::Regular,
                &manifest_bytes,
            );
            append_raw_entry(tar, "./SOUL.md", tar::EntryType::Regular, soul.as_bytes());
            append_raw_entry(
                tar,
                "./memory/MEMORY.md",
                tar::EntryType::Regular,
                b"# Memory\n- Always run tests\n",
            );
            append_raw_entry(
                tar,
                "./memory/topics/ci.md",
                tar::EntryType::Regular,
                b"# CI\n- Cargo check passes\n",
            );
            append_raw_entry(
                tar,
                "././memory/topics/ops.md",
                tar::EntryType::Regular,
                b"# Ops\n- Roll forward\n",
            );
        });

        let imported = import_bot_bundle_from_base64(&dot_slash_b64)
            .expect("dot-slash tar entries must import cleanly");
        assert_eq!(imported.manifest.name, "Dot Slash Bot");
        assert_eq!(imported.soul, soul);
        assert_eq!(
            imported.global_memory.as_deref(),
            Some("# Memory\n- Always run tests\n")
        );
        assert_eq!(
            imported.topic_memories.get("ci").map(String::as_str),
            Some("# CI\n- Cargo check passes\n")
        );
        assert_eq!(
            imported.topic_memories.get("ops").map(String::as_str),
            Some("# Ops\n- Roll forward\n")
        );

        // Regular file with empty normalized path (`./` or `.`) must be rejected.
        let empty_file_b64 = build_custom_archive(|tar| {
            append_raw_entry(tar, "./", tar::EntryType::Regular, b"bogus");
        });
        let err =
            import_bot_bundle_from_base64(&empty_file_b64).expect_err("reject empty file path");
        assert_eq!(err.code, "bot_bundle_invalid_path");

        let dot_file_b64 = build_custom_archive(|tar| {
            append_raw_entry(tar, ".", tar::EntryType::Regular, b"bogus");
        });
        let err = import_bot_bundle_from_base64(&dot_file_b64).expect_err("reject dot file path");
        assert_eq!(err.code, "bot_bundle_invalid_path");

        // `./../escape.md` must still be rejected as path traversal.
        let traversal_b64 = build_custom_archive(|tar| {
            append_raw_entry(tar, "./../escape.md", tar::EntryType::Regular, b"nope");
        });
        let err =
            import_bot_bundle_from_base64(&traversal_b64).expect_err("reject dot-slash traversal");
        assert_eq!(err.code, "bot_bundle_path_traversal");
    }
}
