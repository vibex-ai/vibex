//! Native session state export/import handlers for the remaining user-visible
//! ACP Agents beyond the original four (Claude, Codex, OpenCode, Antigravity):
//! - `deepseek-harness`
//! - `codebuddy-code`
//! - `gemini`
//! - `pi`
//! - `kimi`
//! - `copilot`
//! - `cursor`
//! - `grok`
//! - `hermes`
//! - `devin`
//! - `cline`
//! - `zcode`

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use chrono::Utc;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, params, types::Value as SqlValue, types::ValueRef,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use vibex_config_switch::{ProviderConfigService, workspace_projection_key};
use vibex_core::{
    NativeSessionCloneArtifact, ProviderProfile, VibexError, VibexResult, unix_timestamp_ms,
};

use crate::session_clone::{
    NativeArtifactExport, SQLITE_HEADER_MAGIC, TempFileCleanup, compress_zstd_long,
    decompress_zstd_bounded, expand_leading_tilde, is_safe_native_id, profile_literal_env,
    remap_workspace_path_string, table_exists,
};

pub(crate) const DEEPSEEK_HARNESS_AGENT_ID: &str = "deepseek-harness";
pub(crate) const CODEBUDDY_CODE_AGENT_ID: &str = "codebuddy-code";
pub(crate) const GEMINI_AGENT_ID: &str = "gemini";
pub(crate) const PI_AGENT_ID: &str = "pi";
pub(crate) const KIMI_AGENT_ID: &str = "kimi";
pub(crate) const COPILOT_AGENT_ID: &str = "copilot";
pub(crate) const CURSOR_AGENT_ID: &str = "cursor";
pub(crate) const GROK_AGENT_ID: &str = "grok";
pub(crate) const HERMES_AGENT_ID: &str = "hermes";
pub(crate) const DEVIN_AGENT_ID: &str = "devin";
pub(crate) const CLINE_AGENT_ID: &str = "cline";
pub(crate) const ZCODE_AGENT_ID: &str = "zcode";

const AGENT_PAYLOAD_FORMAT_VERSION: u32 = 1;
const MAX_AGENT_PAYLOAD_DECOMPRESSED_BYTES: usize = 128 * 1024 * 1024;
const MAX_BUNDLE_FILES: usize = 256;
const MAX_BUNDLE_TOTAL_BYTES: usize = 96 * 1024 * 1024;
const MAX_SINGLE_FILE_BYTES: usize = 64 * 1024 * 1024;
const MAX_METADATA_JSON_BYTES: usize = 4 * 1024 * 1024;
const MAX_SESSION_SCAN_ENTRIES: usize = 16_384;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundleFileEntry {
    relative_path: String,
    bytes_base64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
enum SqlCellValue {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(String),
}

impl SqlCellValue {
    fn from_ref(value: ValueRef<'_>) -> Self {
        match value {
            ValueRef::Null => Self::Null,
            ValueRef::Integer(v) => Self::Integer(v),
            ValueRef::Real(v) => Self::Real(v),
            ValueRef::Text(bytes) => Self::Text(String::from_utf8_lossy(bytes).into_owned()),
            ValueRef::Blob(bytes) => {
                Self::Blob(base64::engine::general_purpose::STANDARD.encode(bytes))
            }
        }
    }

    fn to_sql_value(&self) -> VibexResult<SqlValue> {
        Ok(match self {
            Self::Null => SqlValue::Null,
            Self::Integer(v) => SqlValue::Integer(*v),
            Self::Real(v) => SqlValue::Real(*v),
            Self::Text(v) => SqlValue::Text(v.clone()),
            Self::Blob(b64) => SqlValue::Blob(
                base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .map_err(|error| {
                        VibexError::validation(
                            "session_clone_sqlite_blob_invalid",
                            "Invalid base64 SQLite blob in session clone payload",
                        )
                        .with_diagnostic("error", error.to_string())
                    })?,
            ),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SqliteTableDump {
    table: String,
    columns: Vec<String>,
    rows: Vec<Vec<SqlCellValue>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SqliteSessionDump {
    #[serde(default)]
    create_table_ddls: Vec<String>,
    #[serde(default)]
    metadata_tables: Vec<SqliteTableDump>,
    tables: Vec<SqliteTableDump>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "variant", rename_all = "snake_case")]
enum AgentPayloadV1 {
    DeepseekHarness {
        file_name: String,
        jsonl_utf8: String,
    },
    CodebuddyCode {
        jsonl_utf8: String,
    },
    Gemini {
        #[serde(default)]
        is_jsonl: bool,
        content_utf8: String,
    },
    Pi {
        jsonl_utf8: String,
    },
    Kimi {
        source_session_dir: String,
        files: Vec<BundleFileEntry>,
    },
    Copilot {
        files: Vec<BundleFileEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store_dump: Option<SqliteSessionDump>,
    },
    Cursor {
        store_db_base64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_meta_json: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acp_meta_json: Option<String>,
    },
    Grok {
        files: Vec<BundleFileEntry>,
    },
    Hermes {
        db_dump: SqliteSessionDump,
    },
    Devin {
        db_dump: SqliteSessionDump,
    },
    Cline {
        source_session_id: String,
        session_json: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        messages_json: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        db_dump: Option<SqliteSessionDump>,
    },
    Zcode {
        source_zcode_sid: String,
        db_dump: SqliteSessionDump,
    },
    GenericSessionFiles {
        source_session_id: String,
        #[serde(default)]
        is_directory: bool,
        #[serde(default)]
        file_extension: String,
        files: Vec<BundleFileEntry>,
    },
}

struct GenericAgentCloneSpec {
    agent_id: &'static str,
    env_key: &'static str,
    default_relative: &'static [&'static str],
    sessions_subdir: &'static str,
}

const GENERIC_AGENT_CLONE_SPECS: &[GenericAgentCloneSpec] = &[
    GenericAgentCloneSpec {
        agent_id: "qwen-code",
        env_key: "QWEN_HOME",
        default_relative: &[".qwen"],
        sessions_subdir: "tmp",
    },
    GenericAgentCloneSpec {
        agent_id: "kiro",
        env_key: "KIRO_HOME",
        default_relative: &[".kiro"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "factory-droid",
        env_key: "FACTORY_HOME",
        default_relative: &[".factory"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "goose",
        env_key: "GOOSE_HOME",
        default_relative: &[".local", "share", "goose"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "junie",
        env_key: "JUNIE_HOME",
        default_relative: &[".junie"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "amp-acp",
        env_key: "AMP_HOME",
        default_relative: &[".local", "share", "amp"],
        sessions_subdir: "threads",
    },
    GenericAgentCloneSpec {
        agent_id: "auggie",
        env_key: "AUGMENT_HOME",
        default_relative: &[".augment"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "kilo",
        env_key: "KILO_HOME",
        default_relative: &[".local", "share", "kilo"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "mistral-vibe",
        env_key: "VIBE_HOME",
        default_relative: &[".vibe"],
        sessions_subdir: "logs/session",
    },
    GenericAgentCloneSpec {
        agent_id: "qoder",
        env_key: "QODER_CONFIG_DIR",
        default_relative: &[".qoder"],
        sessions_subdir: "projects",
    },
    GenericAgentCloneSpec {
        agent_id: "qoder-cn",
        env_key: "QODERCN_CONFIG_DIR",
        default_relative: &[".qoder-cn"],
        sessions_subdir: "projects",
    },
    GenericAgentCloneSpec {
        agent_id: "codewhale",
        env_key: "CODEWHALE_HOME",
        default_relative: &[".codewhale"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "glm-acp-agent",
        env_key: "GLM_ACP_HOME",
        default_relative: &[".glm-acp"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "poolside",
        env_key: "POOLSIDE_HOME",
        default_relative: &[".poolside"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "stakpak",
        env_key: "STAKPAK_HOME",
        default_relative: &[".stakpak"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "vtcode",
        env_key: "VTCODE_HOME",
        default_relative: &[".vtcode"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "crow-cli",
        env_key: "CROW_HOME",
        default_relative: &[".crow"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "dirac",
        env_key: "DIRAC_HOME",
        default_relative: &[".dirac"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "dimcode",
        env_key: "DIMCODE_HOME",
        default_relative: &[".dimcode"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "deepagents",
        env_key: "DEEPAGENTS_HOME",
        default_relative: &[".deepagents"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "minion-code",
        env_key: "MINION_HOME",
        default_relative: &[".minion"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "nova",
        env_key: "NOVA_HOME",
        default_relative: &[".nova"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "gitlab-duo",
        env_key: "GITLAB_DUO_HOME",
        default_relative: &[".gitlab-duo"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "muse-code",
        env_key: "MUSE_HOME",
        default_relative: &[".muse"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "minimax-code",
        env_key: "MINIMAX_CODE_HOME",
        default_relative: &[".minimax"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "bob",
        env_key: "BOB_HOME",
        default_relative: &[".bob"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "cortex-code",
        env_key: "CORTEX_HOME",
        default_relative: &[".snowflake", "cortex"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "autohand",
        env_key: "AUTOHAND_HOME",
        default_relative: &[".autohand"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "fast-agent",
        env_key: "FAST_AGENT_HOME",
        default_relative: &[".fast-agent"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "sigit",
        env_key: "SIGIT_HOME",
        default_relative: &[".sigit"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "kimchi",
        env_key: "KIMCHI_CODING_AGENT_DIR",
        default_relative: &[".kimchi"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "harn",
        env_key: "HARN_HOME",
        default_relative: &[".harn"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "corust-agent",
        env_key: "CORUST_HOME",
        default_relative: &[".corust"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "trae",
        env_key: "TRAE_HOME",
        default_relative: &[".trae"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "omp",
        env_key: "OMP_CONFIG_DIR",
        default_relative: &[".omp", "agent"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "openhands",
        env_key: "OPENHANDS_HOME",
        default_relative: &[".openhands"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "cagent",
        env_key: "CAGENT_HOME",
        default_relative: &[".cagent"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "blackbox",
        env_key: "BLACKBOX_HOME",
        default_relative: &[".blackbox"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "openclaw",
        env_key: "OPENCLAW_HOME",
        default_relative: &[".openclaw"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "command-code",
        env_key: "COMMAND_CODE_HOME",
        default_relative: &[".command-code"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "autodev",
        env_key: "AUTODEV_HOME",
        default_relative: &[".autodev"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "crush",
        env_key: "CRUSH_HOME",
        default_relative: &[".local", "share", "crush"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "aider",
        env_key: "AIDER_HOME",
        default_relative: &[".aider"],
        sessions_subdir: "sessions",
    },
    GenericAgentCloneSpec {
        agent_id: "jcode",
        env_key: "JCODE_HOME",
        default_relative: &[".jcode"],
        sessions_subdir: "sessions",
    },
];

fn generic_agent_clone_spec(agent_id: &str) -> Option<&'static GenericAgentCloneSpec> {
    GENERIC_AGENT_CLONE_SPECS
        .iter()
        .find(|spec| spec.agent_id == agent_id)
}

/// Resolves candidate private home directories for an Agent that uses a
/// Provider Profile projection env var (such as `GEMINI_HOME`, `DSH_HOME`,
/// `COPILOT_HOME`, `HERMES_HOME`, `KIMI_CODE_HOME`, `PI_CODING_AGENT_DIR`,
/// `CLINE_DATA_DIR`, `GROK_HOME`, or `HOME` for ZCode).
pub(crate) fn private_home_candidates(
    db_path: &Path,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
    env_key: &str,
    default_home_relative: &[&str],
    include_projection_siblings: bool,
) -> Vec<PathBuf> {
    let mut homes = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !homes.contains(&path) {
            homes.push(path);
        }
    };

    if let Some(from_profile) = profile_literal_env(profile, env_key) {
        let expanded = from_profile
            .to_str()
            .and_then(expand_leading_tilde)
            .unwrap_or(from_profile);
        push_unique(expanded);
    }

    if let Some(profile) = profile {
        let workspace_key = workspace_projection_key(workspace_root);
        if let Ok(Some(runtime_plan)) = ProviderConfigService::new(db_path.to_path_buf())
            .legacy_agent_provider_projection_runtime_plan(&profile.id, &workspace_key)
            && let Some((_, projected_value)) = runtime_plan
                .non_secret_env
                .iter()
                .find(|(key, _)| key.as_str() == env_key)
        {
            let projected_path = PathBuf::from(projected_value);
            if include_projection_siblings && let Some(binding_dir) = projected_path.parent() {
                push_unique(projected_path.clone());
                if let Ok(entries) = fs::read_dir(binding_dir) {
                    for entry in entries.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
                        if entry.path().is_dir() {
                            push_unique(entry.path());
                        }
                    }
                }
            } else {
                push_unique(projected_path);
            }
        }
    }

    if env_key != "HOME"
        && let Ok(env_dir) = std::env::var(env_key)
        && let Some(expanded) = expand_leading_tilde(&env_dir)
    {
        push_unique(expanded);
    }

    if let Some(home) = dirs::home_dir() {
        let mut path = home;
        for segment in default_home_relative {
            path = path.join(segment);
        }
        push_unique(path);
    }

    homes
}

pub(crate) fn export_extended_agent_artifact(
    db_path: &Path,
    agent_id: &str,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> NativeArtifactExport {
    if !is_safe_native_id(native_session_id) {
        return NativeArtifactExport::Missing;
    }

    let payload = match agent_id {
        DEEPSEEK_HARNESS_AGENT_ID => {
            export_deepseek_harness(db_path, native_session_id, workspace_root, profile)
        }
        CODEBUDDY_CODE_AGENT_ID => export_codebuddy_code(native_session_id, profile),
        GEMINI_AGENT_ID => export_gemini(db_path, native_session_id, workspace_root, profile),
        PI_AGENT_ID => export_pi(db_path, native_session_id, workspace_root, profile),
        KIMI_AGENT_ID => export_kimi(db_path, native_session_id, workspace_root, profile),
        COPILOT_AGENT_ID => export_copilot(db_path, native_session_id, workspace_root, profile),
        CURSOR_AGENT_ID => export_cursor(db_path, native_session_id, profile),
        GROK_AGENT_ID => export_grok(db_path, native_session_id, workspace_root, profile),
        HERMES_AGENT_ID => export_hermes(db_path, native_session_id, workspace_root, profile),
        DEVIN_AGENT_ID => export_devin(native_session_id, profile),
        CLINE_AGENT_ID => export_cline(db_path, native_session_id, workspace_root, profile),
        ZCODE_AGENT_ID => export_zcode(db_path, native_session_id, workspace_root, profile),
        other => match generic_agent_clone_spec(other) {
            Some(spec) => {
                export_generic_agent(spec, db_path, native_session_id, workspace_root, profile)
            }
            None => ExportOutcome::Missing,
        },
    };

    match payload {
        ExportOutcome::Missing => NativeArtifactExport::Missing,
        ExportOutcome::TooLarge => NativeArtifactExport::OmittedTooLarge,
        ExportOutcome::Payload(payload) => encode_agent_payload(agent_id, &payload),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn import_extended_agent_artifact(
    db_path: &Path,
    expected_agent_id: &str,
    artifact_agent_id: &str,
    format_version: u32,
    payload_zstd_base64: &str,
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<Option<String>> {
    if artifact_agent_id != expected_agent_id {
        return Err(VibexError::validation(
            "session_clone_agent_payload_mismatch",
            "Native session clone payload agent_id does not match the session agent_id",
        ));
    }
    if format_version != AGENT_PAYLOAD_FORMAT_VERSION {
        return Err(VibexError::validation(
            "session_clone_agent_payload_version_unsupported",
            format!("Unsupported native session clone payload version {format_version}"),
        ));
    }
    let payload = decode_agent_payload(payload_zstd_base64)?;
    let target_ws = Path::new(target_workspace_root);

    match (expected_agent_id, payload) {
        (
            DEEPSEEK_HARNESS_AGENT_ID,
            AgentPayloadV1::DeepseekHarness {
                file_name,
                jsonl_utf8,
            },
        ) => import_deepseek_harness(
            db_path,
            &file_name,
            &jsonl_utf8,
            source_workspace_root,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (CODEBUDDY_CODE_AGENT_ID, AgentPayloadV1::CodebuddyCode { jsonl_utf8 }) => {
            import_codebuddy_code(
                &jsonl_utf8,
                source_workspace_root,
                target_workspace_root,
                target_profile,
            )
            .map(Some)
        }
        (
            GEMINI_AGENT_ID,
            AgentPayloadV1::Gemini {
                is_jsonl,
                content_utf8,
            },
        ) => import_gemini(
            db_path,
            is_jsonl,
            &content_utf8,
            source_workspace_root,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (PI_AGENT_ID, AgentPayloadV1::Pi { jsonl_utf8 }) => import_pi(
            db_path,
            &jsonl_utf8,
            source_workspace_root,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (
            KIMI_AGENT_ID,
            AgentPayloadV1::Kimi {
                source_session_dir,
                files,
            },
        ) => import_kimi(
            db_path,
            &source_session_dir,
            &files,
            source_workspace_root,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (COPILOT_AGENT_ID, AgentPayloadV1::Copilot { files, store_dump }) => import_copilot(
            db_path,
            &files,
            store_dump.as_ref(),
            source_workspace_root,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (
            CURSOR_AGENT_ID,
            AgentPayloadV1::Cursor {
                store_db_base64,
                chat_meta_json,
                acp_meta_json,
            },
        ) => import_cursor(
            &store_db_base64,
            chat_meta_json.as_deref(),
            acp_meta_json.as_deref(),
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (GROK_AGENT_ID, AgentPayloadV1::Grok { files }) => import_grok(
            db_path,
            &files,
            source_workspace_root,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (HERMES_AGENT_ID, AgentPayloadV1::Hermes { db_dump }) => import_hermes(
            db_path,
            &db_dump,
            target_ws,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (DEVIN_AGENT_ID, AgentPayloadV1::Devin { db_dump }) => import_devin(
            &db_dump,
            source_workspace_root,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (
            CLINE_AGENT_ID,
            AgentPayloadV1::Cline {
                source_session_id,
                session_json,
                messages_json,
                db_dump,
            },
        ) => import_cline(
            db_path,
            &source_session_id,
            &session_json,
            messages_json.as_deref(),
            db_dump.as_ref(),
            source_workspace_root,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (
            ZCODE_AGENT_ID,
            AgentPayloadV1::Zcode {
                source_zcode_sid,
                db_dump,
            },
        ) => import_zcode(
            db_path,
            &source_zcode_sid,
            &db_dump,
            source_workspace_root,
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (
            other,
            AgentPayloadV1::GenericSessionFiles {
                source_session_id,
                is_directory,
                file_extension,
                files,
            },
        ) => match generic_agent_clone_spec(other) {
            Some(spec) => import_generic_agent(
                spec,
                db_path,
                &source_session_id,
                is_directory,
                &file_extension,
                &files,
                source_workspace_root,
                target_workspace_root,
                target_profile,
            )
            .map(Some),
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

enum ExportOutcome {
    Payload(AgentPayloadV1),
    TooLarge,
    Missing,
}

fn encode_agent_payload(agent_id: &str, payload: &AgentPayloadV1) -> NativeArtifactExport {
    let Ok(raw_json) = serde_json::to_vec(payload) else {
        return NativeArtifactExport::Missing;
    };
    if raw_json.len() > MAX_AGENT_PAYLOAD_DECOMPRESSED_BYTES {
        return NativeArtifactExport::OmittedTooLarge;
    }
    let Some(compressed) = compress_zstd_long(&raw_json) else {
        return NativeArtifactExport::Missing;
    };
    let payload_zstd_base64 = base64::engine::general_purpose::STANDARD.encode(&compressed);
    NativeArtifactExport::Exported(NativeSessionCloneArtifact::AgentNativePayload {
        agent_id: agent_id.to_string(),
        format_version: AGENT_PAYLOAD_FORMAT_VERSION,
        payload_zstd_base64,
    })
}

fn decode_agent_payload(payload_zstd_base64: &str) -> VibexResult<AgentPayloadV1> {
    let compressed = base64::engine::general_purpose::STANDARD
        .decode(payload_zstd_base64.trim())
        .map_err(|error| {
            VibexError::validation(
                "session_clone_agent_payload_base64_invalid",
                "Failed to decode native session clone payload base64",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    let raw_json = decompress_zstd_bounded(&compressed, MAX_AGENT_PAYLOAD_DECOMPRESSED_BYTES)?;
    serde_json::from_slice(&raw_json).map_err(|error| {
        VibexError::validation(
            "session_clone_agent_payload_json_invalid",
            "Failed to parse native session clone payload JSON",
        )
        .with_diagnostic("error", error.to_string())
    })
}

// ---------------------------------------------------------------------------
// Shared utilities (atomic write, file bundles, SQLite dump/load, hashes)
// ---------------------------------------------------------------------------

fn write_file_atomic(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            VibexError::storage(
                "session_clone_native_dir_create_failed",
                format!(
                    "Failed to create native session directory ({}): {error}",
                    parent.display()
                ),
            )
        })?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("session");
    let tmp_path = path.with_file_name(format!(".{file_name}.{}.tmp", Uuid::new_v4().simple()));
    let mut file = fs::File::create(&tmp_path).map_err(|error| {
        VibexError::storage(
            "session_clone_native_write_failed",
            format!("Failed to create temporary native session file: {error}"),
        )
    })?;
    file.write_all(bytes).map_err(|error| {
        let _ = fs::remove_file(&tmp_path);
        VibexError::storage(
            "session_clone_native_write_failed",
            format!("Failed to write native session file: {error}"),
        )
    })?;
    file.flush().map_err(|error| {
        let _ = fs::remove_file(&tmp_path);
        VibexError::storage(
            "session_clone_native_write_failed",
            format!("Failed to flush native session file: {error}"),
        )
    })?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp_path, path).map_err(|error| {
        let _ = fs::remove_file(&tmp_path);
        VibexError::storage(
            "session_clone_native_write_failed",
            format!("Failed to install native session file: {error}"),
        )
    })
}

fn validate_relative_bundle_path(raw: &str) -> VibexResult<PathBuf> {
    if raw.is_empty() || raw.len() > 260 || raw.contains('\0') || raw.contains('\\') {
        return Err(VibexError::validation(
            "session_clone_bundle_path_invalid",
            "Invalid relative file path in native session clone bundle",
        ));
    }
    let path = Path::new(raw);
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            _ => {
                return Err(VibexError::validation(
                    "session_clone_bundle_path_invalid",
                    "Native session clone bundle path must be strictly relative",
                ));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(VibexError::validation(
            "session_clone_bundle_path_invalid",
            "Empty relative file path in native session clone bundle",
        ));
    }
    Ok(clean)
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
enum BoundedFileReadError {
    TooLarge,
    Io,
}

fn is_non_symlink_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
}

fn is_non_symlink_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_file())
}

fn read_regular_file_nofollow_bytes_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedFileReadError> {
    let lstat = fs::symlink_metadata(path).map_err(|_| BoundedFileReadError::Io)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(BoundedFileReadError::Io);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let file: File = options.open(path).map_err(|_| BoundedFileReadError::Io)?;
    let fstat = file.metadata().map_err(|_| BoundedFileReadError::Io)?;
    if !fstat.file_type().is_file() {
        return Err(BoundedFileReadError::Io);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(BoundedFileReadError::Io);
        }
    }
    if fstat.len() > max_bytes as u64 {
        return Err(BoundedFileReadError::TooLarge);
    }
    let capacity = usize::try_from(fstat.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| BoundedFileReadError::Io)?;
    if bytes.len() > max_bytes {
        return Err(BoundedFileReadError::TooLarge);
    }
    Ok(bytes)
}

fn read_regular_file_nofollow_utf8_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<String, BoundedFileReadError> {
    let bytes = read_regular_file_nofollow_bytes_bounded(path, max_bytes)?;
    String::from_utf8(bytes).map_err(|_| BoundedFileReadError::Io)
}

fn collect_session_directory_files(
    dir: &Path,
    skip_dirs: &[&str],
) -> Result<Vec<BundleFileEntry>, bool> {
    if !is_non_symlink_dir(dir) {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    let mut total_bytes = 0usize;
    let mut scanned_entries = 0usize;
    let mut stack = vec![(dir.to_path_buf(), 0usize)];

    while let Some((current, depth)) = stack.pop() {
        if depth > 6 || scanned_entries >= MAX_SESSION_SCAN_ENTRIES {
            continue;
        }
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            if scanned_entries >= MAX_SESSION_SCAN_ENTRIES {
                break;
            }
            scanned_entries += 1;
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if meta.is_dir() {
                if skip_dirs.contains(&name) {
                    continue;
                }
                stack.push((path, depth + 1));
            } else if meta.is_file() {
                if name.ends_with(".lock")
                    || name.ends_with("-wal")
                    || name.ends_with("-shm")
                    || name.ends_with(".tmp")
                {
                    continue;
                }
                if files.len() >= MAX_BUNDLE_FILES {
                    return Err(true);
                }
                let Ok(rel) = path.strip_prefix(dir) else {
                    continue;
                };
                let rel_str = rel
                    .components()
                    .filter_map(|c| c.as_os_str().to_str())
                    .collect::<Vec<_>>()
                    .join("/");
                if validate_relative_bundle_path(&rel_str).is_err() {
                    continue;
                }
                let remaining = MAX_BUNDLE_TOTAL_BYTES.saturating_sub(total_bytes);
                let file_limit = MAX_SINGLE_FILE_BYTES.min(remaining);
                let bytes = match read_regular_file_nofollow_bytes_bounded(&path, file_limit) {
                    Ok(bytes) => bytes,
                    Err(BoundedFileReadError::TooLarge) => return Err(true),
                    Err(BoundedFileReadError::Io) => continue,
                };
                total_bytes += bytes.len();
                files.push(BundleFileEntry {
                    relative_path: rel_str,
                    bytes_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                });
            }
        }
    }

    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(files)
}

fn decode_bundle_file(entry: &BundleFileEntry) -> VibexResult<(PathBuf, Vec<u8>)> {
    let rel = validate_relative_bundle_path(&entry.relative_path)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(entry.bytes_base64.trim())
        .map_err(|error| {
            VibexError::validation(
                "session_clone_bundle_file_invalid",
                "Invalid base64 file content in native session clone bundle",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    if bytes.len() > MAX_SINGLE_FILE_BYTES {
        return Err(VibexError::validation(
            "session_clone_bundle_file_too_large",
            "Native session clone file exceeds maximum size",
        ));
    }
    Ok((rel, bytes))
}

fn open_sqlite_read_connection(db_path: &Path) -> Option<Connection> {
    let try_open = |flags: OpenFlags| -> Option<Connection> {
        let conn = Connection::open_with_flags(db_path, flags).ok()?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
        conn.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |_| Ok(()))
            .optional()
            .ok()?;
        Some(conn)
    };
    try_open(OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .or_else(|| try_open(OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX))
}

fn sqlite_table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info(\"{table}\")")) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn sqlite_export_table_rows(
    conn: &Connection,
    table: &str,
    where_clause: &str,
    bind_param: Option<&str>,
) -> Option<SqliteTableDump> {
    if !table_exists(conn, table) {
        return None;
    }
    let columns = sqlite_table_columns(conn, table);
    if columns.is_empty() {
        return None;
    }
    let col_list = columns
        .iter()
        .map(|col| format!("\"{col}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = if where_clause.is_empty() {
        format!("SELECT {col_list} FROM \"{table}\"")
    } else {
        format!("SELECT {col_list} FROM \"{table}\" WHERE {where_clause}")
    };
    let mut stmt = conn.prepare(&sql).ok()?;
    let col_count = columns.len();
    let row_mapper = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Vec<SqlCellValue>> {
        let mut cells = Vec::with_capacity(col_count);
        for idx in 0..col_count {
            cells.push(SqlCellValue::from_ref(row.get_ref(idx)?));
        }
        Ok(cells)
    };
    let rows: Vec<Vec<SqlCellValue>> = match bind_param {
        Some(param) => stmt
            .query_map(params![param], row_mapper)
            .ok()?
            .flatten()
            .collect(),
        None => stmt.query_map([], row_mapper).ok()?.flatten().collect(),
    };
    Some(SqliteTableDump {
        table: table.to_string(),
        columns,
        rows,
    })
}

fn sqlite_export_table_ddls(conn: &Connection, table_names: &[&str]) -> Vec<String> {
    let mut ddls = Vec::new();
    for table in table_names {
        if let Ok(Some(sql)) = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
                params![table],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map(|opt| opt.flatten())
        {
            let trimmed = sql.trim();
            if !trimmed.is_empty() && !trimmed.to_ascii_uppercase().contains("VIRTUAL TABLE") {
                let normalized = if trimmed
                    .to_ascii_uppercase()
                    .starts_with("CREATE TABLE IF NOT EXISTS")
                {
                    trimmed.to_string()
                } else if let Some(rest) = trimmed.strip_prefix("CREATE TABLE ") {
                    format!("CREATE TABLE IF NOT EXISTS {rest}")
                } else {
                    trimmed.to_string()
                };
                ddls.push(normalized);
            }
        }
    }
    ddls
}

fn sqlite_bootstrap_if_needed(conn: &Connection, dump: &SqliteSessionDump) -> VibexResult<()> {
    let has_any_target_table = dump.tables.iter().any(|tbl| table_exists(conn, &tbl.table));
    if has_any_target_table {
        return Ok(());
    }
    for ddl in &dump.create_table_ddls {
        let upper = ddl.trim().to_ascii_uppercase();
        if !upper.starts_with("CREATE TABLE") || upper.contains("VIRTUAL TABLE") {
            continue;
        }
        conn.execute_batch(ddl).map_err(|error| {
            VibexError::storage(
                "session_clone_sqlite_bootstrap_failed",
                format!("Failed to bootstrap target SQLite table: {error}"),
            )
        })?;
    }
    for meta_table in &dump.metadata_tables {
        sqlite_insert_table_rows(conn, meta_table, &HashSet::new(), true)?;
    }
    Ok(())
}

fn sqlite_insert_table_rows(
    conn: &Connection,
    dump: &SqliteTableDump,
    skip_columns: &HashSet<&str>,
    or_ignore: bool,
) -> VibexResult<()> {
    if dump.rows.is_empty() || !table_exists(conn, &dump.table) {
        return Ok(());
    }
    let target_cols: HashSet<String> = sqlite_table_columns(conn, &dump.table)
        .into_iter()
        .collect();
    let active_indices: Vec<(usize, &str)> = dump
        .columns
        .iter()
        .enumerate()
        .filter(|(_, col)| {
            !skip_columns.contains(col.as_str()) && target_cols.contains(col.as_str())
        })
        .map(|(idx, col)| (idx, col.as_str()))
        .collect();
    if active_indices.is_empty() {
        return Ok(());
    }

    let col_list = active_indices
        .iter()
        .map(|(_, col)| format!("\"{col}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let placeholders = (1..=active_indices.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let verb = if or_ignore {
        "INSERT OR IGNORE INTO"
    } else {
        "INSERT INTO"
    };
    let sql = format!(
        "{verb} \"{}\" ({col_list}) VALUES ({placeholders})",
        dump.table
    );
    let mut stmt = conn.prepare(&sql).map_err(|error| {
        VibexError::storage(
            "session_clone_sqlite_prepare_failed",
            format!(
                "Failed to prepare SQLite insert for {}: {error}",
                dump.table
            ),
        )
    })?;

    for row in &dump.rows {
        let mut values = Vec::with_capacity(active_indices.len());
        for (idx, _) in &active_indices {
            let cell = row.get(*idx).unwrap_or(&SqlCellValue::Null);
            values.push(cell.to_sql_value()?);
        }
        stmt.execute(rusqlite::params_from_iter(values.iter()))
            .map_err(|error| {
                VibexError::storage(
                    "session_clone_sqlite_insert_failed",
                    format!("Failed to insert row into {}: {error}", dump.table),
                )
            })?;
    }
    Ok(())
}

fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Pure-Rust RFC 1321 MD5 hex digest (used for Cursor's workspace chat folder
/// hash `chats/<md5(cwd)>/`).
fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (idx, word) in m.iter_mut().enumerate() {
            let start = idx * 4;
            *word = u32::from_le_bytes([
                chunk[start],
                chunk[start + 1],
                chunk[start + 2],
                chunk[start + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    let mut hex = String::with_capacity(32);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn percent_encode_cwd(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for byte in raw.as_bytes() {
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(*byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

fn dash_wrapped_cwd_slug(workspace_root: &str) -> String {
    let trimmed = workspace_root.trim().trim_start_matches(['/', '\\']);
    let mut inner = String::with_capacity(trimmed.len().max(1));
    for ch in trimmed.chars() {
        if matches!(ch, '/' | '\\' | ':') {
            inner.push('-');
        } else {
            inner.push(ch);
        }
    }
    if inner.is_empty() {
        "--workspace--".to_string()
    } else {
        format!("--{inner}--")
    }
}

fn path_alnum_dash_slug(workspace_root: &str) -> String {
    let trimmed = workspace_root.trim().trim_start_matches(['/', '\\']);
    let mut slug = String::with_capacity(trimmed.len().max(1));
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            slug.push(ch);
        } else {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "workspace".to_string()
    } else {
        slug
    }
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn decode_hex_bytes(hex: &str) -> Option<Vec<u8>> {
    let trimmed = hex.trim();
    if !trimmed.len().is_multiple_of(2) {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).ok()?;
        out.push(u8::from_str_radix(s, 16).ok()?);
    }
    Some(out)
}

fn rewrite_json_strings_prefix(value: &mut Value, source_prefix: &str, target_prefix: &str) {
    if source_prefix.trim().is_empty() || source_prefix == target_prefix {
        return;
    }
    match value {
        Value::String(text) => {
            if text.contains(source_prefix) {
                let remapped = remap_workspace_path_string(text, source_prefix, target_prefix);
                if remapped != *text {
                    *text = remapped;
                } else {
                    *text = text.replace(source_prefix, target_prefix);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite_json_strings_prefix(item, source_prefix, target_prefix);
            }
        }
        Value::Object(map) => {
            for val in map.values_mut() {
                rewrite_json_strings_prefix(val, source_prefix, target_prefix);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 1. DeepSeek Harness (`DSH_HOME` / `~/.dsh`)
// ---------------------------------------------------------------------------

fn export_deepseek_harness(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    for home in private_home_candidates(
        db_path,
        workspace_root,
        profile,
        "DSH_HOME",
        &[".dsh"],
        true,
    ) {
        let Ok(slug_dirs) = fs::read_dir(home.join("sessions")) else {
            continue;
        };
        for slug_entry in slug_dirs.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
            let session_dir = slug_entry.path().join(native_session_id);
            if !is_non_symlink_dir(&session_dir) {
                continue;
            }
            let Ok(files) = fs::read_dir(&session_dir) else {
                continue;
            };
            let mut candidates: Vec<PathBuf> = files
                .flatten()
                .take(MAX_SESSION_SCAN_ENTRIES)
                .filter(|e| {
                    e.file_type()
                        .is_ok_and(|ft| !ft.is_symlink() && ft.is_file())
                })
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                        name.starts_with("session.")
                            && (name.ends_with(".jsonl.zstd") || name.ends_with(".jsonl"))
                    })
                })
                .collect();
            candidates.sort();
            let Some(session_file) = candidates.pop() else {
                continue;
            };
            let Some(file_name) = session_file
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
            else {
                continue;
            };
            let raw_bytes = match read_regular_file_nofollow_bytes_bounded(
                &session_file,
                MAX_SINGLE_FILE_BYTES,
            ) {
                Ok(bytes) => bytes,
                Err(BoundedFileReadError::TooLarge) => return ExportOutcome::TooLarge,
                Err(BoundedFileReadError::Io) => continue,
            };
            let jsonl_bytes = if file_name.ends_with(".zstd") {
                match decompress_zstd_bounded(&raw_bytes, MAX_SINGLE_FILE_BYTES) {
                    Ok(bytes) => bytes,
                    Err(_) => return ExportOutcome::TooLarge,
                }
            } else {
                raw_bytes
            };
            let Ok(jsonl_utf8) = String::from_utf8(jsonl_bytes) else {
                continue;
            };
            if jsonl_utf8.trim().is_empty() {
                continue;
            }
            return ExportOutcome::Payload(AgentPayloadV1::DeepseekHarness {
                file_name,
                jsonl_utf8,
            });
        }
    }
    ExportOutcome::Missing
}

fn import_deepseek_harness(
    db_path: &Path,
    file_name: &str,
    jsonl_utf8: &str,
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let safe_name = if file_name.starts_with("session.")
        && (file_name.ends_with(".jsonl.zstd") || file_name.ends_with(".jsonl"))
        && !file_name.contains(['/', '\\', '\0'])
    {
        file_name
    } else {
        "session.v3.jsonl.zstd"
    };
    let dsh_home = private_home_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        "DSH_HOME",
        &[".dsh"],
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_dsh_home_unavailable",
            "DeepSeek Harness home directory could not be resolved on target instance",
        )
    })?;

    let new_session_id = Uuid::new_v4().to_string();
    let mut rewritten = String::with_capacity(jsonl_utf8.len() + 256);
    for (idx, line) in jsonl_utf8.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(mut value) = serde_json::from_str::<Value>(trimmed) {
            if idx == 0
                && let Some(obj) = value.as_object_mut()
            {
                if obj.contains_key("id") {
                    obj.insert("id".to_string(), Value::String(new_session_id.clone()));
                }
                obj.insert(
                    "cwd".to_string(),
                    Value::String(target_workspace_root.to_string()),
                );
            } else if let Some(obj) = value.as_object_mut()
                && let Some(cwd) = obj.get("cwd").and_then(Value::as_str)
            {
                obj.insert(
                    "cwd".to_string(),
                    Value::String(remap_workspace_path_string(
                        cwd,
                        source_workspace_root,
                        target_workspace_root,
                    )),
                );
            }
            if let Ok(encoded) = serde_json::to_string(&value) {
                rewritten.push_str(&encoded);
                rewritten.push('\n');
                continue;
            }
        }
        rewritten.push_str(trimmed);
        rewritten.push('\n');
    }

    let target_bytes = if safe_name.ends_with(".zstd") {
        // Use standard default-window zstd so DeepSeek Harness's decoder always reads it cleanly.
        zstd::stream::encode_all(rewritten.as_bytes(), 3).map_err(|error| {
            VibexError::storage(
                "session_clone_dsh_compress_failed",
                format!("Failed to compress DeepSeek Harness session file: {error}"),
            )
        })?
    } else {
        rewritten.into_bytes()
    };

    let target_path = dsh_home
        .join("sessions")
        .join(dash_wrapped_cwd_slug(target_workspace_root))
        .join(&new_session_id)
        .join(safe_name);
    write_file_atomic(&target_path, &target_bytes)?;
    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 2. CodeBuddy Code (`CODEBUDDY_HOME` / `~/.codebuddy`)
// ---------------------------------------------------------------------------

fn codebuddy_home_candidates(profile: Option<&ProviderProfile>) -> Vec<PathBuf> {
    let mut homes = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !homes.contains(&path) {
            homes.push(path);
        }
    };
    if let Some(from_profile) = profile_literal_env(profile, "CODEBUDDY_HOME") {
        let expanded = from_profile
            .to_str()
            .and_then(expand_leading_tilde)
            .unwrap_or(from_profile);
        push_unique(expanded);
    }
    if let Ok(env_dir) = std::env::var("CODEBUDDY_HOME")
        && let Some(expanded) = expand_leading_tilde(&env_dir)
    {
        push_unique(expanded);
    }
    if let Some(home) = dirs::home_dir() {
        push_unique(home.join(".codebuddy"));
    }
    homes
}

fn export_codebuddy_code(
    native_session_id: &str,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    let file_name = format!("{native_session_id}.jsonl");
    for home in codebuddy_home_candidates(profile) {
        let Ok(projects) = fs::read_dir(home.join("projects")) else {
            continue;
        };
        for entry in projects.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
            let candidate = entry.path().join(&file_name);
            let jsonl_utf8 =
                match read_regular_file_nofollow_utf8_bounded(&candidate, MAX_SINGLE_FILE_BYTES) {
                    Ok(text) => text,
                    Err(BoundedFileReadError::TooLarge) => return ExportOutcome::TooLarge,
                    Err(BoundedFileReadError::Io) => continue,
                };
            if !jsonl_utf8.trim().is_empty() {
                return ExportOutcome::Payload(AgentPayloadV1::CodebuddyCode { jsonl_utf8 });
            }
        }
    }
    ExportOutcome::Missing
}

fn import_codebuddy_code(
    jsonl_utf8: &str,
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let home = codebuddy_home_candidates(target_profile)
        .into_iter()
        .next()
        .ok_or_else(|| {
            VibexError::storage(
                "session_clone_codebuddy_home_unavailable",
                "CodeBuddy home directory could not be resolved on target instance",
            )
        })?;
    let new_session_id = Uuid::new_v4().to_string();
    let mut rewritten = String::with_capacity(jsonl_utf8.len() + 256);

    for line in jsonl_utf8.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(mut value) = serde_json::from_str::<Value>(trimmed) {
            if let Some(obj) = value.as_object_mut() {
                if obj.contains_key("sessionId") {
                    obj.insert(
                        "sessionId".to_string(),
                        Value::String(new_session_id.clone()),
                    );
                }
                if let Some(cwd) = obj.get("cwd").and_then(Value::as_str) {
                    obj.insert(
                        "cwd".to_string(),
                        Value::String(remap_workspace_path_string(
                            cwd,
                            source_workspace_root,
                            target_workspace_root,
                        )),
                    );
                }
                if let Some(provider_data) =
                    obj.get_mut("providerData").and_then(Value::as_object_mut)
                    && provider_data.contains_key("conversationId")
                {
                    provider_data.insert(
                        "conversationId".to_string(),
                        Value::String(new_session_id.clone()),
                    );
                }
            }
            if let Ok(encoded) = serde_json::to_string(&value) {
                rewritten.push_str(&encoded);
                rewritten.push('\n');
                continue;
            }
        }
        rewritten.push_str(trimmed);
        rewritten.push('\n');
    }

    let target_path = home
        .join("projects")
        .join(path_alnum_dash_slug(target_workspace_root))
        .join(format!("{new_session_id}.jsonl"));
    write_file_atomic(&target_path, rewritten.as_bytes())?;
    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 3. Gemini CLI (`GEMINI_HOME` / `~/.gemini`)
// ---------------------------------------------------------------------------

fn gemini_project_slug_for_workspace(gemini_home: &Path, workspace_root: &str) -> String {
    let projects_json_path = gemini_home.join("projects.json");
    let mut projects_map =
        read_regular_file_nofollow_utf8_bounded(&projects_json_path, MAX_METADATA_JSON_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|val| val.get("projects").and_then(Value::as_object).cloned())
            .unwrap_or_default();

    if let Some(existing) = projects_map.get(workspace_root).and_then(Value::as_str)
        && !existing.trim().is_empty()
    {
        return existing.trim().to_string();
    }

    let used_slugs: HashSet<String> = projects_map
        .values()
        .filter_map(Value::as_str)
        .map(ToString::to_string)
        .collect();
    let base_name = Path::new(workspace_root)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| {
            let clean: String = s
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect();
            clean.trim_matches('-').to_string()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "workspace".to_string());

    let slug = if !used_slugs.contains(&base_name) {
        base_name
    } else {
        format!("{base_name}-{}", &sha256_hex(workspace_root)[..8])
    };

    projects_map.insert(workspace_root.to_string(), Value::String(slug.clone()));
    let updated = json!({ "projects": projects_map });
    if let Ok(pretty) = serde_json::to_string_pretty(&updated) {
        let _ = write_file_atomic(&projects_json_path, pretty.as_bytes());
    }
    slug
}

fn export_gemini(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    let short_id: String = native_session_id.chars().take(8).collect();
    for home in private_home_candidates(
        db_path,
        workspace_root,
        profile,
        "GEMINI_HOME",
        &[".gemini"],
        true,
    ) {
        let Ok(tmp_entries) = fs::read_dir(home.join("tmp")) else {
            continue;
        };
        for project_dir in tmp_entries.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
            let chats_dir = project_dir.path().join("chats");
            let Ok(chat_entries) = fs::read_dir(&chats_dir) else {
                continue;
            };
            for chat_entry in chat_entries.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
                if !chat_entry
                    .file_type()
                    .is_ok_and(|ft| !ft.is_symlink() && ft.is_file())
                {
                    continue;
                }
                let path = chat_entry.path();
                let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                    continue;
                };
                if ext != "jsonl" && ext != "json" {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !name.contains(&short_id) && !name.contains(native_session_id) {
                    continue;
                }
                let content_utf8 =
                    match read_regular_file_nofollow_utf8_bounded(&path, MAX_SINGLE_FILE_BYTES) {
                        Ok(text) => text,
                        Err(BoundedFileReadError::TooLarge) => return ExportOutcome::TooLarge,
                        Err(BoundedFileReadError::Io) => continue,
                    };
                let is_jsonl = ext == "jsonl";
                let first_obj = if is_jsonl {
                    content_utf8
                        .lines()
                        .next()
                        .and_then(|line| serde_json::from_str::<Value>(line).ok())
                } else {
                    serde_json::from_str::<Value>(&content_utf8).ok()
                };
                let matches_id = first_obj
                    .as_ref()
                    .and_then(|v| v.get("sessionId").and_then(Value::as_str))
                    == Some(native_session_id);
                if matches_id {
                    return ExportOutcome::Payload(AgentPayloadV1::Gemini {
                        is_jsonl,
                        content_utf8,
                    });
                }
            }
        }
    }
    ExportOutcome::Missing
}

fn import_gemini(
    db_path: &Path,
    is_jsonl: bool,
    content_utf8: &str,
    _source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let gemini_home = private_home_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        "GEMINI_HOME",
        &[".gemini"],
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_gemini_home_unavailable",
            "Gemini home directory could not be resolved on target instance",
        )
    })?;

    let new_session_id = Uuid::new_v4().to_string();
    let project_hash = sha256_hex(target_workspace_root);
    let slug = gemini_project_slug_for_workspace(&gemini_home, target_workspace_root);
    let project_tmp_dir = gemini_home.join("tmp").join(&slug);
    write_file_atomic(
        &project_tmp_dir.join(".project_root"),
        target_workspace_root.as_bytes(),
    )?;

    let rewritten = if is_jsonl {
        let mut out = String::with_capacity(content_utf8.len() + 128);
        for (idx, line) in content_utf8.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if idx == 0
                && let Ok(mut value) = serde_json::from_str::<Value>(trimmed)
                && let Some(obj) = value.as_object_mut()
            {
                obj.insert(
                    "sessionId".to_string(),
                    Value::String(new_session_id.clone()),
                );
                obj.insert(
                    "projectHash".to_string(),
                    Value::String(project_hash.clone()),
                );
                if let Ok(encoded) = serde_json::to_string(&value) {
                    out.push_str(&encoded);
                    out.push('\n');
                    continue;
                }
            }
            out.push_str(trimmed);
            out.push('\n');
        }
        out
    } else if let Ok(mut value) = serde_json::from_str::<Value>(content_utf8) {
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                "sessionId".to_string(),
                Value::String(new_session_id.clone()),
            );
            obj.insert("projectHash".to_string(), Value::String(project_hash));
        }
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| content_utf8.to_string())
    } else {
        content_utf8.to_string()
    };

    let ts = Utc::now().format("%Y-%m-%dT%H-%M").to_string();
    let short_new_id: String = new_session_id.chars().take(8).collect();
    let ext = if is_jsonl { "jsonl" } else { "json" };
    let target_path = project_tmp_dir
        .join("chats")
        .join(format!("session-{ts}-{short_new_id}.{ext}"));
    write_file_atomic(&target_path, rewritten.as_bytes())?;
    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 4. Pi (`PI_CODING_AGENT_DIR` / `~/.pi/agent` + `~/.pi/pi-acp/session-map.json`)
// ---------------------------------------------------------------------------

fn pi_acp_session_map_path(profile: Option<&ProviderProfile>) -> Option<PathBuf> {
    if let Some(from_profile) = profile_literal_env(profile, "PI_ACP_SESSION_MAP_PATH") {
        let expanded = from_profile
            .to_str()
            .and_then(expand_leading_tilde)
            .unwrap_or(from_profile);
        return Some(expanded);
    }
    if let Ok(env_path) = std::env::var("PI_ACP_SESSION_MAP_PATH")
        && let Some(expanded) = expand_leading_tilde(&env_path)
    {
        return Some(expanded);
    }
    dirs::home_dir().map(|home| home.join(".pi").join("pi-acp").join("session-map.json"))
}

fn export_pi(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    // 1. Check pi-acp/session-map.json directly first (covers projected and custom homes).
    if let Some(map_path) = pi_acp_session_map_path(profile)
        && let Ok(raw) = read_regular_file_nofollow_utf8_bounded(&map_path, MAX_METADATA_JSON_BYTES)
        && let Ok(parsed) = serde_json::from_str::<Value>(&raw)
        && let Some(file_str) = parsed
            .get("sessions")
            .and_then(|s| s.get(native_session_id))
            .and_then(|entry| entry.get("sessionFile"))
            .and_then(Value::as_str)
    {
        let path = PathBuf::from(file_str);
        match read_regular_file_nofollow_utf8_bounded(&path, MAX_SINGLE_FILE_BYTES) {
            Ok(jsonl_utf8) if !jsonl_utf8.trim().is_empty() => {
                return ExportOutcome::Payload(AgentPayloadV1::Pi { jsonl_utf8 });
            }
            Err(BoundedFileReadError::TooLarge) => return ExportOutcome::TooLarge,
            Ok(_) | Err(BoundedFileReadError::Io) => {}
        }
    }

    // 2. Fallback: scan PI_CODING_AGENT_DIR / projected homes / ~/.pi/agent/sessions.
    let suffix = format!("_{native_session_id}.jsonl");
    for agent_dir in private_home_candidates(
        db_path,
        workspace_root,
        profile,
        "PI_CODING_AGENT_DIR",
        &[".pi", "agent"],
        true,
    ) {
        let Ok(slug_dirs) = fs::read_dir(agent_dir.join("sessions")) else {
            continue;
        };
        for slug_entry in slug_dirs.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
            let Ok(files) = fs::read_dir(slug_entry.path()) else {
                continue;
            };
            for file_entry in files.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
                if !file_entry
                    .file_type()
                    .is_ok_and(|ft| !ft.is_symlink() && ft.is_file())
                {
                    continue;
                }
                let path = file_entry.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.ends_with(&suffix) || name == format!("{native_session_id}.jsonl") {
                    match read_regular_file_nofollow_utf8_bounded(&path, MAX_SINGLE_FILE_BYTES) {
                        Ok(jsonl_utf8) if !jsonl_utf8.trim().is_empty() => {
                            return ExportOutcome::Payload(AgentPayloadV1::Pi { jsonl_utf8 });
                        }
                        Err(BoundedFileReadError::TooLarge) => return ExportOutcome::TooLarge,
                        Ok(_) | Err(BoundedFileReadError::Io) => {}
                    }
                }
            }
        }
    }
    ExportOutcome::Missing
}

fn import_pi(
    db_path: &Path,
    jsonl_utf8: &str,
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let agent_dir = private_home_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        "PI_CODING_AGENT_DIR",
        &[".pi", "agent"],
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_pi_home_unavailable",
            "Pi agent directory could not be resolved on target instance",
        )
    })?;

    let new_session_id = Uuid::new_v4().to_string();
    let mut rewritten = String::with_capacity(jsonl_utf8.len() + 128);
    for (idx, line) in jsonl_utf8.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(mut value) = serde_json::from_str::<Value>(trimmed) {
            if idx == 0
                && let Some(obj) = value.as_object_mut()
            {
                obj.insert("id".to_string(), Value::String(new_session_id.clone()));
                obj.insert(
                    "cwd".to_string(),
                    Value::String(target_workspace_root.to_string()),
                );
            } else if let Some(obj) = value.as_object_mut()
                && let Some(cwd) = obj.get("cwd").and_then(Value::as_str)
            {
                obj.insert(
                    "cwd".to_string(),
                    Value::String(remap_workspace_path_string(
                        cwd,
                        source_workspace_root,
                        target_workspace_root,
                    )),
                );
            }
            if let Ok(encoded) = serde_json::to_string(&value) {
                rewritten.push_str(&encoded);
                rewritten.push('\n');
                continue;
            }
        }
        rewritten.push_str(trimmed);
        rewritten.push('\n');
    }

    let ts = Utc::now().format("%Y-%m-%dT%H-%M-%S-%3fZ").to_string();
    let target_file = agent_dir
        .join("sessions")
        .join(dash_wrapped_cwd_slug(target_workspace_root))
        .join(format!("{ts}_{new_session_id}.jsonl"));
    write_file_atomic(&target_file, rewritten.as_bytes())?;

    if let Some(map_path) = pi_acp_session_map_path(target_profile) {
        let mut root = read_regular_file_nofollow_utf8_bounded(&map_path, MAX_METADATA_JSON_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({ "version": 1, "sessions": {} }));
        if !root.get("sessions").is_some_and(Value::is_object) {
            root["sessions"] = json!({});
        }
        if let Some(sessions_map) = root.get_mut("sessions").and_then(Value::as_object_mut) {
            sessions_map.insert(
                new_session_id.clone(),
                json!({
                    "sessionId": new_session_id,
                    "cwd": target_workspace_root,
                    "sessionFile": target_file.to_string_lossy(),
                }),
            );
        }
        if let Ok(pretty) = serde_json::to_string_pretty(&root) {
            let _ = write_file_atomic(&map_path, pretty.as_bytes());
        }
    }

    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 5. Kimi Code (`KIMI_CODE_HOME` / `~/.kimi-code`)
// ---------------------------------------------------------------------------

fn kimi_workspace_dir_key(workspace_root: &str) -> String {
    let base = Path::new(workspace_root)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| {
            let clean: String = s
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            clean.trim_matches('_').to_string()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "workspace".to_string());
    let hash12 = &sha256_hex(workspace_root)[..12];
    format!("wd_{base}_{hash12}")
}

fn export_kimi(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    let dir_name = if native_session_id.starts_with("session_") {
        native_session_id.to_string()
    } else {
        format!("session_{native_session_id}")
    };
    for home in private_home_candidates(
        db_path,
        workspace_root,
        profile,
        "KIMI_CODE_HOME",
        &[".kimi-code"],
        true,
    ) {
        let Ok(wd_entries) = fs::read_dir(home.join("sessions")) else {
            continue;
        };
        for wd_entry in wd_entries.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
            let session_dir = wd_entry.path().join(&dir_name);
            if !is_non_symlink_dir(&session_dir) {
                continue;
            }
            match collect_session_directory_files(&session_dir, &["logs", "cache"]) {
                Ok(files) if !files.is_empty() => {
                    return ExportOutcome::Payload(AgentPayloadV1::Kimi {
                        source_session_dir: session_dir.to_string_lossy().into_owned(),
                        files,
                    });
                }
                Err(true) => return ExportOutcome::TooLarge,
                _ => continue,
            }
        }
    }
    ExportOutcome::Missing
}

fn import_kimi(
    db_path: &Path,
    source_session_dir: &str,
    files: &[BundleFileEntry],
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let kimi_home = private_home_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        "KIMI_CODE_HOME",
        &[".kimi-code"],
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_kimi_home_unavailable",
            "Kimi home directory could not be resolved on target instance",
        )
    })?;

    let new_session_id = format!("session_{}", Uuid::new_v4());
    let wd_key = kimi_workspace_dir_key(target_workspace_root);
    let target_session_dir = kimi_home
        .join("sessions")
        .join(&wd_key)
        .join(&new_session_id);
    let target_session_dir_str = target_session_dir.to_string_lossy().into_owned();

    // Ensure projects.json registers the target workspace directory.
    let projects_path = kimi_home.join("projects.json");
    let mut projects_doc =
        read_regular_file_nofollow_utf8_bounded(&projects_path, MAX_METADATA_JSON_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({ "schema_version": 2, "projects": {} }));
    if !projects_doc.get("projects").is_some_and(Value::is_object) {
        projects_doc["projects"] = json!({});
    }
    let now_iso = Utc::now().to_rfc3339();
    let project_name = Path::new(target_workspace_root)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace");
    if let Some(map) = projects_doc
        .get_mut("projects")
        .and_then(Value::as_object_mut)
        && !map.contains_key(&wd_key)
    {
        map.insert(
            wd_key.clone(),
            json!({
                "root": target_workspace_root,
                "name": project_name,
                "created_at": now_iso,
                "last_opened_at": now_iso,
                "kind": "implicit",
            }),
        );
    }
    if let Ok(encoded) = serde_json::to_string(&projects_doc) {
        let _ = write_file_atomic(&projects_path, encoded.as_bytes());
    }

    for entry in files {
        let (rel, mut bytes) = decode_bundle_file(entry)?;
        if entry.relative_path == "state.json"
            && let Ok(text) = std::str::from_utf8(&bytes)
            && let Ok(mut state_val) = serde_json::from_str::<Value>(text)
        {
            if let Some(obj) = state_val.as_object_mut() {
                obj.insert("id".to_string(), Value::String(new_session_id.clone()));
                obj.insert(
                    "cwd".to_string(),
                    Value::String(target_workspace_root.to_string()),
                );
            }
            if !source_session_dir.is_empty() {
                rewrite_json_strings_prefix(
                    &mut state_val,
                    source_session_dir,
                    &target_session_dir_str,
                );
            }
            rewrite_json_strings_prefix(
                &mut state_val,
                source_workspace_root,
                target_workspace_root,
            );
            if let Ok(encoded) = serde_json::to_vec(&state_val) {
                bytes = encoded;
            }
        }
        write_file_atomic(&target_session_dir.join(rel), &bytes)?;
    }

    // Append to session_index.jsonl so Kimi's fast session lookup finds it immediately.
    let index_path = kimi_home.join("session_index.jsonl");
    if let Some(parent) = index_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&index_path)
    {
        let line = json!({
            "sessionId": new_session_id,
            "sessionDir": target_session_dir_str,
            "workDir": target_workspace_root,
        });
        let _ = writeln!(file, "{line}");
    }

    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 6. GitHub Copilot CLI (`COPILOT_HOME` / `~/.copilot`)
// ---------------------------------------------------------------------------

fn export_copilot(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    for home in private_home_candidates(
        db_path,
        workspace_root,
        profile,
        "COPILOT_HOME",
        &[".copilot"],
        true,
    ) {
        let session_dir = home.join("session-state").join(native_session_id);
        if !is_non_symlink_dir(&session_dir) {
            continue;
        }
        let files = match collect_session_directory_files(&session_dir, &["logs", "cache"]) {
            Ok(files) if !files.is_empty() => files,
            Err(true) => return ExportOutcome::TooLarge,
            _ => continue,
        };

        let store_dump =
            open_sqlite_read_connection(&home.join("session-store.db")).and_then(|conn| {
                let mut tables = Vec::new();
                if let Some(tbl) =
                    sqlite_export_table_rows(&conn, "sessions", "id = ?1", Some(native_session_id))
                    && !tbl.rows.is_empty()
                {
                    tables.push(tbl);
                } else {
                    return None;
                }
                for child in [
                    "turns",
                    "checkpoints",
                    "session_files",
                    "session_refs",
                    "assistant_usage_events",
                ] {
                    if let Some(tbl) = sqlite_export_table_rows(
                        &conn,
                        child,
                        "session_id = ?1",
                        Some(native_session_id),
                    ) && !tbl.rows.is_empty()
                    {
                        tables.push(tbl);
                    }
                }
                let create_table_ddls = sqlite_export_table_ddls(
                    &conn,
                    &[
                        "schema_version",
                        "sessions",
                        "turns",
                        "checkpoints",
                        "session_files",
                        "session_refs",
                        "assistant_usage_events",
                    ],
                );
                let metadata_tables = sqlite_export_table_rows(&conn, "schema_version", "", None)
                    .into_iter()
                    .collect();
                Some(SqliteSessionDump {
                    create_table_ddls,
                    metadata_tables,
                    tables,
                })
            });

        return ExportOutcome::Payload(AgentPayloadV1::Copilot { files, store_dump });
    }
    ExportOutcome::Missing
}

fn rewrite_copilot_workspace_yaml(
    yaml: &str,
    new_session_id: &str,
    source_workspace_root: &str,
    target_workspace_root: &str,
) -> String {
    let mut out = String::with_capacity(yaml.len() + 64);
    for line in yaml.lines() {
        if line.starts_with("id:") {
            out.push_str(&format!("id: {new_session_id}\n"));
        } else if line.starts_with("cwd:") {
            out.push_str(&format!("cwd: {target_workspace_root}\n"));
        } else if let Some(rest) = line.strip_prefix("git_root:") {
            let remapped = remap_workspace_path_string(
                rest.trim(),
                source_workspace_root,
                target_workspace_root,
            );
            out.push_str(&format!("git_root: {remapped}\n"));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn rewrite_copilot_events_jsonl(
    jsonl: &str,
    new_session_id: &str,
    source_workspace_root: &str,
    target_workspace_root: &str,
) -> String {
    let mut out = String::with_capacity(jsonl.len() + 128);
    for line in jsonl.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(mut value) = serde_json::from_str::<Value>(trimmed) {
            if let Some(data) = value.get_mut("data").and_then(Value::as_object_mut) {
                if data.contains_key("sessionId") {
                    data.insert(
                        "sessionId".to_string(),
                        Value::String(new_session_id.to_string()),
                    );
                }
                if let Some(ctx) = data.get_mut("context").and_then(Value::as_object_mut) {
                    if ctx.contains_key("cwd") {
                        ctx.insert(
                            "cwd".to_string(),
                            Value::String(target_workspace_root.to_string()),
                        );
                    }
                    if let Some(git_root) = ctx.get("gitRoot").and_then(Value::as_str) {
                        ctx.insert(
                            "gitRoot".to_string(),
                            Value::String(remap_workspace_path_string(
                                git_root,
                                source_workspace_root,
                                target_workspace_root,
                            )),
                        );
                    }
                }
            }
            if let Ok(encoded) = serde_json::to_string(&value) {
                out.push_str(&encoded);
                out.push('\n');
                continue;
            }
        }
        out.push_str(trimmed);
        out.push('\n');
    }
    out
}

fn import_copilot(
    db_path: &Path,
    files: &[BundleFileEntry],
    store_dump: Option<&SqliteSessionDump>,
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let copilot_home = private_home_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        "COPILOT_HOME",
        &[".copilot"],
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_copilot_home_unavailable",
            "Copilot home directory could not be resolved on target instance",
        )
    })?;

    let new_session_id = Uuid::new_v4().to_string();
    let target_session_dir = copilot_home.join("session-state").join(&new_session_id);
    for entry in files {
        let (rel, mut bytes) = decode_bundle_file(entry)?;
        if entry.relative_path == "workspace.yaml"
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            bytes = rewrite_copilot_workspace_yaml(
                text,
                &new_session_id,
                source_workspace_root,
                target_workspace_root,
            )
            .into_bytes();
        } else if entry.relative_path == "events.jsonl"
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            bytes = rewrite_copilot_events_jsonl(
                text,
                &new_session_id,
                source_workspace_root,
                target_workspace_root,
            )
            .into_bytes();
        }
        write_file_atomic(&target_session_dir.join(rel), &bytes)?;
    }

    // Best-effort index upsert into session-store.db when it already exists.
    let store_path = copilot_home.join("session-store.db");
    if let Some(dump) = store_dump
        && store_path.is_file()
        && let Ok(mut conn) = Connection::open(&store_path)
    {
        let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
        if let Ok(tx) = conn.transaction() {
            let mut ok = true;
            for table in &dump.tables {
                let mut cloned = table.clone();
                let is_sessions = cloned.table == "sessions";
                rewrite_sqlite_dump_columns(
                    &mut cloned,
                    &[
                        (
                            "id",
                            if is_sessions {
                                Some(new_session_id.as_str())
                            } else {
                                None
                            },
                        ),
                        ("session_id", Some(new_session_id.as_str())),
                        ("cwd", Some(target_workspace_root)),
                    ],
                );
                let mut skip = HashSet::new();
                if !is_sessions {
                    skip.insert("id");
                }
                if sqlite_insert_table_rows(&tx, &cloned, &skip, true).is_err() {
                    ok = false;
                    break;
                }
            }
            if ok {
                let _ = tx.commit();
            }
        }
    }

    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 7. Cursor (`CURSOR_CONFIG_DIR` / `~/.config/cursor`)
// ---------------------------------------------------------------------------

fn cursor_config_candidates(profile: Option<&ProviderProfile>) -> Vec<PathBuf> {
    let mut dirs_vec = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !dirs_vec.contains(&path) {
            dirs_vec.push(path);
        }
    };
    if let Some(from_profile) = profile_literal_env(profile, "CURSOR_CONFIG_DIR") {
        let expanded = from_profile
            .to_str()
            .and_then(expand_leading_tilde)
            .unwrap_or(from_profile);
        push_unique(expanded);
    }
    if let Ok(env_dir) = std::env::var("CURSOR_CONFIG_DIR")
        && let Some(expanded) = expand_leading_tilde(&env_dir)
    {
        push_unique(expanded);
    }
    if let Some(home) = dirs::home_dir() {
        push_unique(home.join(".config").join("cursor"));
    }
    dirs_vec
}

fn export_cursor(
    db_path: &Path,
    native_session_id: &str,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    let scratch_dir = db_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);

    for cursor_dir in cursor_config_candidates(profile) {
        let Ok(hash_dirs) = fs::read_dir(cursor_dir.join("chats")) else {
            continue;
        };
        for hash_entry in hash_dirs.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
            let chat_dir = hash_entry.path().join(native_session_id);
            let store_db_path = chat_dir.join("store.db");
            if !is_non_symlink_file(&store_db_path) {
                continue;
            }
            let Some(src_conn) = open_sqlite_read_connection(&store_db_path) else {
                continue;
            };
            let _ = fs::create_dir_all(&scratch_dir);
            let snap_path =
                scratch_dir.join(format!(".cursor-clone-{}.db", Uuid::new_v4().simple()));
            let _cleanup = TempFileCleanup(snap_path.clone());
            let Some(snap_str) = snap_path.to_str() else {
                continue;
            };
            if src_conn
                .execute("VACUUM INTO ?1", params![snap_str])
                .is_err()
            {
                continue;
            }
            drop(src_conn);

            let raw_db =
                match read_regular_file_nofollow_bytes_bounded(&snap_path, MAX_SINGLE_FILE_BYTES) {
                    Ok(bytes) => bytes,
                    Err(BoundedFileReadError::TooLarge) => return ExportOutcome::TooLarge,
                    Err(BoundedFileReadError::Io) => continue,
                };
            if raw_db.len() < SQLITE_HEADER_MAGIC.len()
                || &raw_db[..SQLITE_HEADER_MAGIC.len()] != SQLITE_HEADER_MAGIC
            {
                continue;
            }
            let chat_meta_json = read_regular_file_nofollow_utf8_bounded(
                &chat_dir.join("meta.json"),
                MAX_METADATA_JSON_BYTES,
            )
            .ok();
            let acp_meta_json = read_regular_file_nofollow_utf8_bounded(
                &cursor_dir
                    .join("acp-sessions")
                    .join(native_session_id)
                    .join("meta.json"),
                MAX_METADATA_JSON_BYTES,
            )
            .ok();

            return ExportOutcome::Payload(AgentPayloadV1::Cursor {
                store_db_base64: base64::engine::general_purpose::STANDARD.encode(&raw_db),
                chat_meta_json,
                acp_meta_json,
            });
        }
    }
    ExportOutcome::Missing
}

fn import_cursor(
    store_db_base64: &str,
    chat_meta_json: Option<&str>,
    acp_meta_json: Option<&str>,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let cursor_dir = cursor_config_candidates(target_profile)
        .into_iter()
        .next()
        .ok_or_else(|| {
            VibexError::storage(
                "session_clone_cursor_home_unavailable",
                "Cursor configuration directory could not be resolved on target instance",
            )
        })?;

    let raw_db = base64::engine::general_purpose::STANDARD
        .decode(store_db_base64.trim())
        .map_err(|error| {
            VibexError::validation(
                "session_clone_cursor_db_invalid",
                "Failed to decode Cursor store.db base64 payload",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    if raw_db.len() < SQLITE_HEADER_MAGIC.len()
        || &raw_db[..SQLITE_HEADER_MAGIC.len()] != SQLITE_HEADER_MAGIC
    {
        return Err(VibexError::validation(
            "session_clone_cursor_db_invalid",
            "Cursor store.db payload is not a valid SQLite database",
        ));
    }

    let new_session_id = Uuid::new_v4().to_string();
    let workspace_hash = md5_hex(target_workspace_root.as_bytes());
    let target_chat_dir = cursor_dir
        .join("chats")
        .join(&workspace_hash)
        .join(&new_session_id);
    let target_db_path = target_chat_dir.join("store.db");
    write_file_atomic(&target_db_path, &raw_db)?;

    // Rewrite hex-encoded `agentId` inside `meta` row key='0'.
    if let Ok(conn) = Connection::open(&target_db_path) {
        let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
        if table_exists(&conn, "meta")
            && let Ok(Some(hex_val)) = conn
                .query_row("SELECT value FROM meta WHERE key = '0'", [], |row| {
                    row.get::<_, String>(0)
                })
                .optional()
            && let Some(decoded_bytes) = decode_hex_bytes(&hex_val)
            && let Ok(mut meta_val) = serde_json::from_slice::<Value>(&decoded_bytes)
            && let Some(obj) = meta_val.as_object_mut()
        {
            obj.insert("agentId".to_string(), Value::String(new_session_id.clone()));
            if let Ok(updated_bytes) = serde_json::to_vec(&meta_val) {
                let updated_hex = encode_hex_lower(&updated_bytes);
                let _ = conn.execute(
                    "UPDATE meta SET value = ?1 WHERE key = '0'",
                    params![updated_hex],
                );
            }
        }
    }

    // Write chats/<hash>/<id>/meta.json
    let now_ms = unix_timestamp_ms();
    let mut chat_meta = chat_meta_json
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| {
            json!({
                "schemaVersion": 1,
                "createdAtMs": now_ms,
                "hasConversation": true,
                "updatedAtMs": now_ms,
            })
        });
    if let Some(obj) = chat_meta.as_object_mut() {
        obj.insert(
            "cwd".to_string(),
            Value::String(target_workspace_root.to_string()),
        );
        obj.insert("updatedAtMs".to_string(), Value::from(now_ms));
    }
    if let Ok(encoded) = serde_json::to_string(&chat_meta) {
        write_file_atomic(&target_chat_dir.join("meta.json"), encoded.as_bytes())?;
    }

    // Write acp-sessions/<id>/meta.json
    let mut acp_meta = acp_meta_json
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({ "schemaVersion": 1 }));
    if let Some(obj) = acp_meta.as_object_mut() {
        obj.insert(
            "cwd".to_string(),
            Value::String(target_workspace_root.to_string()),
        );
    }
    if let Ok(encoded) = serde_json::to_string(&acp_meta) {
        let acp_meta_path = cursor_dir
            .join("acp-sessions")
            .join(&new_session_id)
            .join("meta.json");
        write_file_atomic(&acp_meta_path, encoded.as_bytes())?;
    }

    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 8. Grok (`GROK_HOME` / `~/.grok`)
// ---------------------------------------------------------------------------

fn export_grok(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    for home in private_home_candidates(
        db_path,
        workspace_root,
        profile,
        "GROK_HOME",
        &[".grok"],
        true,
    ) {
        let Ok(cwd_dirs) = fs::read_dir(home.join("sessions")) else {
            continue;
        };
        for cwd_entry in cwd_dirs.flatten().take(MAX_SESSION_SCAN_ENTRIES) {
            let session_dir = cwd_entry.path().join(native_session_id);
            if !is_non_symlink_dir(&session_dir) {
                continue;
            }
            match collect_session_directory_files(&session_dir, &["logs", "cache"]) {
                Ok(files) if !files.is_empty() => {
                    return ExportOutcome::Payload(AgentPayloadV1::Grok { files });
                }
                Err(true) => return ExportOutcome::TooLarge,
                _ => continue,
            }
        }
    }
    ExportOutcome::Missing
}

fn import_grok(
    db_path: &Path,
    files: &[BundleFileEntry],
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let grok_home = private_home_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        "GROK_HOME",
        &[".grok"],
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_grok_home_unavailable",
            "Grok home directory could not be resolved on target instance",
        )
    })?;

    let new_session_id = Uuid::new_v4().to_string();
    let encoded_cwd = percent_encode_cwd(target_workspace_root);
    let target_session_dir = grok_home
        .join("sessions")
        .join(&encoded_cwd)
        .join(&new_session_id);

    for entry in files {
        let (rel, mut bytes) = decode_bundle_file(entry)?;
        if entry.relative_path == "summary.json"
            && let Ok(text) = std::str::from_utf8(&bytes)
            && let Ok(mut summary) = serde_json::from_str::<Value>(text)
        {
            if let Some(info) = summary.get_mut("info").and_then(Value::as_object_mut) {
                info.insert("id".to_string(), Value::String(new_session_id.clone()));
                info.insert(
                    "cwd".to_string(),
                    Value::String(target_workspace_root.to_string()),
                );
            }
            if let Ok(encoded) = serde_json::to_vec_pretty(&summary) {
                bytes = encoded;
            }
        } else if entry.relative_path == "prompt_context.json"
            && let Ok(text) = std::str::from_utf8(&bytes)
            && let Ok(mut ctx) = serde_json::from_str::<Value>(text)
        {
            rewrite_json_strings_prefix(&mut ctx, source_workspace_root, target_workspace_root);
            if let Ok(encoded) = serde_json::to_vec_pretty(&ctx) {
                bytes = encoded;
            }
        }
        write_file_atomic(&target_session_dir.join(rel), &bytes)?;
    }

    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 9. Hermes (`HERMES_HOME` / `~/.hermes/state.db`)
// ---------------------------------------------------------------------------

fn rewrite_sqlite_dump_columns(table: &mut SqliteTableDump, replacements: &[(&str, Option<&str>)]) {
    let col_map: HashMap<&str, usize> = table
        .columns
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), i))
        .collect();
    for row in &mut table.rows {
        for (col_name, new_val) in replacements {
            if let Some(new_val) = new_val
                && let Some(&idx) = col_map.get(col_name)
                && idx < row.len()
            {
                row[idx] = SqlCellValue::Text((*new_val).to_string());
            }
        }
    }
}

fn export_hermes(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    for home in private_home_candidates(
        db_path,
        workspace_root,
        profile,
        "HERMES_HOME",
        &[".hermes"],
        true,
    ) {
        let state_db = home.join("state.db");
        if !state_db.is_file() {
            continue;
        }
        let Some(conn) = open_sqlite_read_connection(&state_db) else {
            continue;
        };
        let Some(sessions_tbl) =
            sqlite_export_table_rows(&conn, "sessions", "id = ?1", Some(native_session_id))
        else {
            continue;
        };
        if sessions_tbl.rows.is_empty() {
            continue;
        }
        let mut tables = vec![sessions_tbl];
        if let Some(messages_tbl) = sqlite_export_table_rows(
            &conn,
            "messages",
            "session_id = ?1 ORDER BY id ASC",
            Some(native_session_id),
        ) {
            tables.push(messages_tbl);
        }
        if let Some(usage_tbl) = sqlite_export_table_rows(
            &conn,
            "session_model_usage",
            "session_id = ?1",
            Some(native_session_id),
        ) && !usage_tbl.rows.is_empty()
        {
            tables.push(usage_tbl);
        }
        let create_table_ddls = sqlite_export_table_ddls(
            &conn,
            &[
                "schema_version",
                "sessions",
                "messages",
                "session_model_usage",
            ],
        );
        let metadata_tables = sqlite_export_table_rows(&conn, "schema_version", "", None)
            .into_iter()
            .collect();
        return ExportOutcome::Payload(AgentPayloadV1::Hermes {
            db_dump: SqliteSessionDump {
                create_table_ddls,
                metadata_tables,
                tables,
            },
        });
    }
    ExportOutcome::Missing
}

fn import_hermes(
    db_path: &Path,
    db_dump: &SqliteSessionDump,
    target_ws: &Path,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let hermes_home = private_home_candidates(
        db_path,
        target_ws,
        target_profile,
        "HERMES_HOME",
        &[".hermes"],
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_hermes_home_unavailable",
            "Hermes home directory could not be resolved on target instance",
        )
    })?;

    fs::create_dir_all(&hermes_home).map_err(|error| {
        VibexError::storage(
            "session_clone_hermes_dir_create_failed",
            format!("Failed to create Hermes home directory: {error}"),
        )
    })?;
    let state_db = hermes_home.join("state.db");
    let mut conn = Connection::open(&state_db).map_err(|error| {
        VibexError::storage(
            "session_clone_hermes_db_open_failed",
            format!("Failed to open Hermes state.db: {error}"),
        )
    })?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    sqlite_bootstrap_if_needed(&conn, db_dump)?;

    let new_session_id = Uuid::new_v4().to_string();
    let tx = conn.transaction().map_err(|error| {
        VibexError::storage(
            "session_clone_hermes_tx_failed",
            format!("Failed to start Hermes transaction: {error}"),
        )
    })?;

    for table in &db_dump.tables {
        let mut cloned = table.clone();
        if cloned.table == "sessions" {
            rewrite_sqlite_dump_columns(
                &mut cloned,
                &[
                    ("id", Some(new_session_id.as_str())),
                    ("cwd", Some(target_workspace_root)),
                ],
            );
            sqlite_insert_table_rows(&tx, &cloned, &HashSet::new(), false)?;
        } else {
            rewrite_sqlite_dump_columns(
                &mut cloned,
                &[("session_id", Some(new_session_id.as_str()))],
            );
            let mut skip = HashSet::new();
            if cloned.table == "messages" {
                skip.insert("id");
            }
            sqlite_insert_table_rows(&tx, &cloned, &skip, true)?;
        }
    }
    tx.commit().map_err(|error| {
        VibexError::storage(
            "session_clone_hermes_commit_failed",
            format!("Failed to commit Hermes cloned session: {error}"),
        )
    })?;
    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 10. Devin CLI (`DEVIN_DATA_DIR` / `~/.local/share/devin/cli/sessions.db`)
// ---------------------------------------------------------------------------

fn devin_cli_dir_candidates(profile: Option<&ProviderProfile>) -> Vec<PathBuf> {
    let mut dirs_vec = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !dirs_vec.contains(&path) {
            dirs_vec.push(path);
        }
    };
    if let Some(from_profile) = profile_literal_env(profile, "DEVIN_DATA_DIR") {
        let expanded = from_profile
            .to_str()
            .and_then(expand_leading_tilde)
            .unwrap_or(from_profile);
        push_unique(expanded);
    }
    if let Ok(env_dir) = std::env::var("DEVIN_DATA_DIR")
        && let Some(expanded) = expand_leading_tilde(&env_dir)
    {
        push_unique(expanded);
    }
    if let Some(home) = dirs::home_dir() {
        push_unique(home.join(".local").join("share").join("devin").join("cli"));
        #[cfg(target_os = "macos")]
        push_unique(
            home.join("Library")
                .join("Application Support")
                .join("devin")
                .join("cli"),
        );
    }
    if let Some(data_dir) = dirs::data_local_dir() {
        push_unique(data_dir.join("devin").join("cli"));
    }
    dirs_vec
}

fn export_devin(native_session_id: &str, profile: Option<&ProviderProfile>) -> ExportOutcome {
    for cli_dir in devin_cli_dir_candidates(profile) {
        let db_file = cli_dir.join("sessions.db");
        if !db_file.is_file() {
            continue;
        }
        let Some(conn) = open_sqlite_read_connection(&db_file) else {
            continue;
        };
        let Some(sessions_tbl) =
            sqlite_export_table_rows(&conn, "sessions", "id = ?1", Some(native_session_id))
        else {
            continue;
        };
        if sessions_tbl.rows.is_empty() {
            continue;
        }
        let mut tables = vec![sessions_tbl];
        for (child, order) in [
            ("message_nodes", "session_id = ?1 ORDER BY row_id ASC"),
            ("tool_call_state", "session_id = ?1"),
            ("subagent_heads", "session_id = ?1"),
            ("session_window_tools", "session_id = ?1"),
        ] {
            if let Some(tbl) =
                sqlite_export_table_rows(&conn, child, order, Some(native_session_id))
                && !tbl.rows.is_empty()
            {
                tables.push(tbl);
            }
        }
        let create_table_ddls = sqlite_export_table_ddls(
            &conn,
            &[
                "refinery_schema_history",
                "sessions",
                "message_nodes",
                "tool_call_state",
                "subagent_heads",
                "session_window_tools",
            ],
        );
        let metadata_tables = sqlite_export_table_rows(&conn, "refinery_schema_history", "", None)
            .into_iter()
            .collect();
        return ExportOutcome::Payload(AgentPayloadV1::Devin {
            db_dump: SqliteSessionDump {
                create_table_ddls,
                metadata_tables,
                tables,
            },
        });
    }
    ExportOutcome::Missing
}

fn import_devin(
    db_dump: &SqliteSessionDump,
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let cli_dir = devin_cli_dir_candidates(target_profile)
        .into_iter()
        .next()
        .ok_or_else(|| {
            VibexError::storage(
                "session_clone_devin_home_unavailable",
                "Devin CLI data directory could not be resolved on target instance",
            )
        })?;
    fs::create_dir_all(&cli_dir).map_err(|error| {
        VibexError::storage(
            "session_clone_devin_dir_create_failed",
            format!("Failed to create Devin CLI data directory: {error}"),
        )
    })?;
    let db_file = cli_dir.join("sessions.db");
    let mut conn = Connection::open(&db_file).map_err(|error| {
        VibexError::storage(
            "session_clone_devin_db_open_failed",
            format!("Failed to open Devin sessions.db: {error}"),
        )
    })?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    sqlite_bootstrap_if_needed(&conn, db_dump)?;

    let new_session_id = Uuid::new_v4().to_string();
    let tx = conn.transaction().map_err(|error| {
        VibexError::storage(
            "session_clone_devin_tx_failed",
            format!("Failed to start Devin transaction: {error}"),
        )
    })?;

    for table in &db_dump.tables {
        let mut cloned = table.clone();
        if cloned.table == "sessions" {
            rewrite_sqlite_dump_columns(
                &mut cloned,
                &[
                    ("id", Some(new_session_id.as_str())),
                    ("working_directory", Some(target_workspace_root)),
                ],
            );
            if let Some(ws_idx) = cloned.columns.iter().position(|c| c == "workspace_dirs") {
                for row in &mut cloned.rows {
                    if let Some(SqlCellValue::Text(raw_dirs)) = row.get_mut(ws_idx)
                        && let Ok(mut parsed) = serde_json::from_str::<Value>(raw_dirs)
                    {
                        rewrite_json_strings_prefix(
                            &mut parsed,
                            source_workspace_root,
                            target_workspace_root,
                        );
                        if let Ok(encoded) = serde_json::to_string(&parsed) {
                            *raw_dirs = encoded;
                        }
                    }
                }
            }
            sqlite_insert_table_rows(&tx, &cloned, &HashSet::new(), false)?;
        } else {
            rewrite_sqlite_dump_columns(
                &mut cloned,
                &[("session_id", Some(new_session_id.as_str()))],
            );
            let mut skip = HashSet::new();
            if cloned.table == "message_nodes" {
                skip.insert("row_id");
            }
            sqlite_insert_table_rows(&tx, &cloned, &skip, true)?;
        }
    }

    tx.commit().map_err(|error| {
        VibexError::storage(
            "session_clone_devin_commit_failed",
            format!("Failed to commit Devin cloned session: {error}"),
        )
    })?;
    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 11. Cline (`CLINE_DATA_DIR` / `~/.cline/data`)
// ---------------------------------------------------------------------------

fn export_cline(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    for data_dir in private_home_candidates(
        db_path,
        workspace_root,
        profile,
        "CLINE_DATA_DIR",
        &[".cline", "data"],
        true,
    ) {
        let session_dir = data_dir.join("sessions").join(native_session_id);
        let session_json_path = session_dir.join(format!("{native_session_id}.json"));
        let session_json = match read_regular_file_nofollow_utf8_bounded(
            &session_json_path,
            MAX_SINGLE_FILE_BYTES,
        ) {
            Ok(text) => text,
            Err(BoundedFileReadError::TooLarge) => return ExportOutcome::TooLarge,
            Err(BoundedFileReadError::Io) => continue,
        };
        let messages_path = session_dir.join(format!("{native_session_id}.messages.json"));
        let messages_json =
            match read_regular_file_nofollow_utf8_bounded(&messages_path, MAX_SINGLE_FILE_BYTES) {
                Ok(text) => Some(text),
                Err(BoundedFileReadError::TooLarge) => return ExportOutcome::TooLarge,
                Err(BoundedFileReadError::Io) => None,
            };

        let db_dump = open_sqlite_read_connection(&data_dir.join("db").join("sessions.db"))
            .and_then(|conn| {
                let tbl = sqlite_export_table_rows(
                    &conn,
                    "sessions",
                    "session_id = ?1",
                    Some(native_session_id),
                )?;
                if tbl.rows.is_empty() {
                    return None;
                }
                let create_table_ddls = sqlite_export_table_ddls(&conn, &["sessions"]);
                Some(SqliteSessionDump {
                    create_table_ddls,
                    metadata_tables: Vec::new(),
                    tables: vec![tbl],
                })
            });

        return ExportOutcome::Payload(AgentPayloadV1::Cline {
            source_session_id: native_session_id.to_string(),
            session_json,
            messages_json,
            db_dump,
        });
    }
    ExportOutcome::Missing
}

#[allow(clippy::too_many_arguments)]
fn import_cline(
    db_path: &Path,
    source_session_id: &str,
    session_json: &str,
    messages_json: Option<&str>,
    db_dump: Option<&SqliteSessionDump>,
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let data_dir = private_home_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        "CLINE_DATA_DIR",
        &[".cline", "data"],
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_cline_home_unavailable",
            "Cline data directory could not be resolved on target instance",
        )
    })?;

    let suffix = if source_session_id.ends_with("_cli") {
        "_cli"
    } else {
        ""
    };
    let rand5: String = Uuid::new_v4()
        .simple()
        .to_string()
        .chars()
        .take(5)
        .collect();
    let new_session_id = format!("{}_{}{suffix}", unix_timestamp_ms(), rand5);
    let target_session_dir = data_dir.join("sessions").join(&new_session_id);
    let target_session_json_path = target_session_dir.join(format!("{new_session_id}.json"));
    let target_messages_path = target_session_dir.join(format!("{new_session_id}.messages.json"));
    let target_messages_path_str = target_messages_path.to_string_lossy().into_owned();

    let rewritten_session_json = if let Ok(mut val) = serde_json::from_str::<Value>(session_json) {
        if let Some(obj) = val.as_object_mut() {
            obj.insert(
                "session_id".to_string(),
                Value::String(new_session_id.clone()),
            );
            obj.insert(
                "cwd".to_string(),
                Value::String(target_workspace_root.to_string()),
            );
            obj.insert(
                "workspace_root".to_string(),
                Value::String(target_workspace_root.to_string()),
            );
            if messages_json.is_some() || obj.contains_key("messages_path") {
                obj.insert(
                    "messages_path".to_string(),
                    Value::String(target_messages_path_str.clone()),
                );
            }
            if let Some(tp) = obj.get("transcript_path").and_then(Value::as_str) {
                obj.insert(
                    "transcript_path".to_string(),
                    Value::String(remap_workspace_path_string(
                        tp,
                        source_workspace_root,
                        target_workspace_root,
                    )),
                );
            }
        }
        serde_json::to_string_pretty(&val).unwrap_or_else(|_| session_json.to_string())
    } else {
        session_json.to_string()
    };

    write_file_atomic(&target_session_json_path, rewritten_session_json.as_bytes())?;
    if let Some(messages_raw) = messages_json {
        write_file_atomic(&target_messages_path, messages_raw.as_bytes())?;
    }

    if let Some(dump) = db_dump {
        let db_file = data_dir.join("db").join("sessions.db");
        if let Some(parent) = db_file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut conn) = Connection::open(&db_file) {
            let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
            if sqlite_bootstrap_if_needed(&conn, dump).is_ok()
                && let Ok(tx) = conn.transaction()
            {
                let mut ok = true;
                for table in &dump.tables {
                    let mut cloned = table.clone();
                    rewrite_sqlite_dump_columns(
                        &mut cloned,
                        &[
                            ("session_id", Some(new_session_id.as_str())),
                            ("cwd", Some(target_workspace_root)),
                            ("workspace_root", Some(target_workspace_root)),
                            (
                                "messages_path",
                                if messages_json.is_some() {
                                    Some(target_messages_path_str.as_str())
                                } else {
                                    None
                                },
                            ),
                        ],
                    );
                    if sqlite_insert_table_rows(&tx, &cloned, &HashSet::new(), true).is_err() {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    let _ = tx.commit();
                }
            }
        }
    }

    Ok(new_session_id)
}

// ---------------------------------------------------------------------------
// 12. ZCode (`HOME` projection / `$HOME/.zcode`)
// ---------------------------------------------------------------------------

fn zcode_root_candidates(
    db_path: &Path,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
    include_projection_siblings: bool,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for home in private_home_candidates(
        db_path,
        workspace_root,
        profile,
        "HOME",
        &[],
        include_projection_siblings,
    ) {
        let candidate = home.join(".zcode");
        if !roots.contains(&candidate) {
            roots.push(candidate);
        }
    }
    roots
}

fn export_zcode(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    for zcode_root in zcode_root_candidates(db_path, workspace_root, profile, true) {
        let db_file = zcode_root.join("cli").join("db").join("db.sqlite");
        if !db_file.is_file() {
            continue;
        }
        // Resolve ACP session UUID -> internal `zcodeSid` (`sess_...`) via
        // `v2/acp-lazy-sessions.json`, falling back to direct `native_session_id`.
        let zcode_sid = read_regular_file_nofollow_utf8_bounded(
            &zcode_root.join("v2").join("acp-lazy-sessions.json"),
            MAX_METADATA_JSON_BYTES,
        )
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|doc| {
            doc.get(native_session_id)
                .and_then(|entry| entry.get("zcodeSid"))
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| native_session_id.to_string());

        let Some(conn) = open_sqlite_read_connection(&db_file) else {
            continue;
        };
        let Some(session_tbl) =
            sqlite_export_table_rows(&conn, "session", "id = ?1", Some(&zcode_sid))
        else {
            continue;
        };
        if session_tbl.rows.is_empty() {
            continue;
        }

        let mut tables = vec![session_tbl];
        for (child, where_sql) in [
            (
                "message",
                "session_id = ?1 ORDER BY time_created ASC, id ASC",
            ),
            ("part", "session_id = ?1 ORDER BY time_created ASC, id ASC"),
            ("todo", "session_id = ?1 ORDER BY position ASC"),
            (
                "session_entry",
                "session_id = ?1 ORDER BY time_created ASC, id ASC",
            ),
        ] {
            if let Some(tbl) = sqlite_export_table_rows(&conn, child, where_sql, Some(&zcode_sid))
                && !tbl.rows.is_empty()
            {
                tables.push(tbl);
            }
        }
        let create_table_ddls = sqlite_export_table_ddls(
            &conn,
            &[
                "schema_migration",
                "session",
                "message",
                "part",
                "todo",
                "session_entry",
            ],
        );
        let metadata_tables = sqlite_export_table_rows(&conn, "schema_migration", "", None)
            .into_iter()
            .collect();

        return ExportOutcome::Payload(AgentPayloadV1::Zcode {
            source_zcode_sid: zcode_sid,
            db_dump: SqliteSessionDump {
                create_table_ddls,
                metadata_tables,
                tables,
            },
        });
    }
    ExportOutcome::Missing
}

fn import_zcode(
    db_path: &Path,
    _source_zcode_sid: &str,
    db_dump: &SqliteSessionDump,
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let zcode_root = zcode_root_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_zcode_home_unavailable",
            "ZCode home directory could not be resolved on target instance",
        )
    })?;

    let db_file = zcode_root.join("cli").join("db").join("db.sqlite");
    if let Some(parent) = db_file.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            VibexError::storage(
                "session_clone_zcode_dir_create_failed",
                format!("Failed to create ZCode database directory: {error}"),
            )
        })?;
    }
    let mut conn = Connection::open(&db_file).map_err(|error| {
        VibexError::storage(
            "session_clone_zcode_db_open_failed",
            format!("Failed to open ZCode db.sqlite: {error}"),
        )
    })?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    sqlite_bootstrap_if_needed(&conn, db_dump)?;

    let new_acp_id = Uuid::new_v4().to_string();
    let new_zcode_sid = format!("sess_{}", Uuid::new_v4());
    let new_project_id = format!("proj_{}", path_alnum_dash_slug(target_workspace_root));

    let mut message_id_map: BTreeMap<String, String> = BTreeMap::new();
    let tx = conn.transaction().map_err(|error| {
        VibexError::storage(
            "session_clone_zcode_tx_failed",
            format!("Failed to start ZCode transaction: {error}"),
        )
    })?;

    for table in &db_dump.tables {
        let mut cloned = table.clone();
        match cloned.table.as_str() {
            "session" => {
                rewrite_sqlite_dump_columns(
                    &mut cloned,
                    &[
                        ("id", Some(new_zcode_sid.as_str())),
                        ("project_id", Some(new_project_id.as_str())),
                        ("directory", Some(target_workspace_root)),
                        ("path", Some(target_workspace_root)),
                    ],
                );
                sqlite_insert_table_rows(&tx, &cloned, &HashSet::new(), false)?;
            }
            "message" => {
                let id_idx = cloned.columns.iter().position(|c| c == "id");
                let sid_idx = cloned.columns.iter().position(|c| c == "session_id");
                let data_idx = cloned.columns.iter().position(|c| c == "data");
                for row in &mut cloned.rows {
                    if let Some(idx) = id_idx
                        && let Some(SqlCellValue::Text(old_id)) = row.get(idx).cloned()
                    {
                        let new_msg_id = format!("msg_{}", Uuid::new_v4().simple());
                        message_id_map.insert(old_id, new_msg_id.clone());
                        row[idx] = SqlCellValue::Text(new_msg_id);
                    }
                    if let Some(idx) = sid_idx
                        && idx < row.len()
                    {
                        row[idx] = SqlCellValue::Text(new_zcode_sid.clone());
                    }
                    if let Some(idx) = data_idx
                        && let Some(SqlCellValue::Text(raw)) = row.get_mut(idx)
                        && let Ok(mut parsed) = serde_json::from_str::<Value>(raw)
                    {
                        rewrite_json_strings_prefix(
                            &mut parsed,
                            source_workspace_root,
                            target_workspace_root,
                        );
                        if let Ok(encoded) = serde_json::to_string(&parsed) {
                            *raw = encoded;
                        }
                    }
                }
                sqlite_insert_table_rows(&tx, &cloned, &HashSet::new(), false)?;
            }
            "part" => {
                let id_idx = cloned.columns.iter().position(|c| c == "id");
                let mid_idx = cloned.columns.iter().position(|c| c == "message_id");
                let sid_idx = cloned.columns.iter().position(|c| c == "session_id");
                for row in &mut cloned.rows {
                    if let Some(idx) = id_idx
                        && idx < row.len()
                    {
                        row[idx] = SqlCellValue::Text(format!("prt_{}", Uuid::new_v4().simple()));
                    }
                    if let Some(idx) = mid_idx
                        && let Some(SqlCellValue::Text(old_mid)) = row.get(idx).cloned()
                        && let Some(mapped) = message_id_map.get(&old_mid)
                    {
                        row[idx] = SqlCellValue::Text(mapped.clone());
                    }
                    if let Some(idx) = sid_idx
                        && idx < row.len()
                    {
                        row[idx] = SqlCellValue::Text(new_zcode_sid.clone());
                    }
                }
                sqlite_insert_table_rows(&tx, &cloned, &HashSet::new(), true)?;
            }
            "session_entry" => {
                let id_idx = cloned.columns.iter().position(|c| c == "id");
                let sid_idx = cloned.columns.iter().position(|c| c == "session_id");
                for row in &mut cloned.rows {
                    if let Some(idx) = id_idx
                        && idx < row.len()
                    {
                        row[idx] = SqlCellValue::Text(format!("ent_{}", Uuid::new_v4().simple()));
                    }
                    if let Some(idx) = sid_idx
                        && idx < row.len()
                    {
                        row[idx] = SqlCellValue::Text(new_zcode_sid.clone());
                    }
                }
                sqlite_insert_table_rows(&tx, &cloned, &HashSet::new(), true)?;
            }
            _ => {
                rewrite_sqlite_dump_columns(
                    &mut cloned,
                    &[("session_id", Some(new_zcode_sid.as_str()))],
                );
                sqlite_insert_table_rows(&tx, &cloned, &HashSet::new(), true)?;
            }
        }
    }

    tx.commit().map_err(|error| {
        VibexError::storage(
            "session_clone_zcode_commit_failed",
            format!("Failed to commit ZCode cloned session: {error}"),
        )
    })?;

    // Register ACP UUID -> zcodeSid mapping in v2/acp-lazy-sessions.json.
    let lazy_path = zcode_root.join("v2").join("acp-lazy-sessions.json");
    let mut lazy_map: Map<String, Value> =
        read_regular_file_nofollow_utf8_bounded(&lazy_path, MAX_METADATA_JSON_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|val| val.as_object().cloned())
            .unwrap_or_default();
    lazy_map.insert(
        new_acp_id.clone(),
        json!({
            "cwd": target_workspace_root,
            "zcodeSid": new_zcode_sid,
            "createdAt": unix_timestamp_ms(),
        }),
    );
    if let Ok(pretty) = serde_json::to_string_pretty(&Value::Object(lazy_map)) {
        write_file_atomic(&lazy_path, pretty.as_bytes())?;
    }

    Ok(new_acp_id)
}

// ---------------------------------------------------------------------------
// 13. Generic local-session bundle handlers for extended ACP catalog Agents
// ---------------------------------------------------------------------------

fn find_generic_session_entry(
    sessions_dir: &Path,
    native_session_id: &str,
) -> Option<(PathBuf, bool)> {
    let direct_dir = sessions_dir.join(native_session_id);
    if is_non_symlink_dir(&direct_dir) {
        return Some((direct_dir, true));
    }
    for ext in ["jsonl", "json"] {
        let direct_file = sessions_dir.join(format!("{native_session_id}.{ext}"));
        if is_non_symlink_file(&direct_file) {
            return Some((direct_file, false));
        }
    }

    let suffix_jsonl = format!("_{native_session_id}.jsonl");
    let suffix_json = format!("_{native_session_id}.json");
    let entries = fs::read_dir(sessions_dir).ok()?;
    let mut scanned = 0usize;
    for entry in entries.flatten() {
        if scanned >= MAX_SESSION_SCAN_ENTRIES {
            break;
        }
        scanned += 1;
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if ft.is_file() && (name.ends_with(&suffix_jsonl) || name.ends_with(&suffix_json)) {
            return Some((path, false));
        }
        if ft.is_dir() {
            let nested_dir = path.join(native_session_id);
            if is_non_symlink_dir(&nested_dir) {
                return Some((nested_dir, true));
            }
            for ext in ["jsonl", "json"] {
                let nested_file = path.join(format!("{native_session_id}.{ext}"));
                if is_non_symlink_file(&nested_file) {
                    return Some((nested_file, false));
                }
            }
            if let Ok(sub_entries) = fs::read_dir(&path) {
                for sub in sub_entries.flatten() {
                    if scanned >= MAX_SESSION_SCAN_ENTRIES {
                        break;
                    }
                    scanned += 1;
                    let Ok(sub_ft) = sub.file_type() else {
                        continue;
                    };
                    if sub_ft.is_symlink() || !sub_ft.is_file() {
                        continue;
                    }
                    let sub_path = sub.path();
                    let Some(sub_name) = sub_path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if sub_name.ends_with(&suffix_jsonl) || sub_name.ends_with(&suffix_json) {
                        return Some((sub_path, false));
                    }
                }
            }
        }
    }
    None
}

fn generic_agent_export_dirs(
    spec: &GenericAgentCloneSpec,
    db_path: &Path,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !dirs.contains(&path) {
            dirs.push(path);
        }
    };

    let primary_homes = private_home_candidates(
        db_path,
        workspace_root,
        profile,
        spec.env_key,
        spec.default_relative,
        true,
    );
    for home in &primary_homes {
        push_unique(home.join(spec.sessions_subdir));
    }

    // Legacy fallback for `qoder` and `qoder-cn` sessions created under older
    // `QODER_HOME` / `QODER_CN_HOME`, `~/.qodercn`, or `sessions/` paths.
    let legacy: Option<(&str, &[&str])> = match spec.agent_id {
        "qoder" => Some(("QODER_HOME", &[".qoder"])),
        "qoder-cn" => Some(("QODER_CN_HOME", &[".qodercn"])),
        _ => None,
    };
    if let Some((legacy_env_key, legacy_default_relative)) = legacy {
        for home in &primary_homes {
            push_unique(home.join("sessions"));
        }
        for home in private_home_candidates(
            db_path,
            workspace_root,
            profile,
            legacy_env_key,
            legacy_default_relative,
            true,
        ) {
            push_unique(home.join("projects"));
            push_unique(home.join("sessions"));
        }
    }

    dirs
}

fn export_generic_agent(
    spec: &GenericAgentCloneSpec,
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> ExportOutcome {
    for sessions_dir in generic_agent_export_dirs(spec, db_path, workspace_root, profile) {
        let Some((entry_path, is_directory)) =
            find_generic_session_entry(&sessions_dir, native_session_id)
        else {
            continue;
        };
        if is_directory {
            match collect_session_directory_files(&entry_path, &["logs", "cache"]) {
                Ok(files) if !files.is_empty() => {
                    return ExportOutcome::Payload(AgentPayloadV1::GenericSessionFiles {
                        source_session_id: native_session_id.to_string(),
                        is_directory: true,
                        file_extension: String::new(),
                        files,
                    });
                }
                Err(true) => return ExportOutcome::TooLarge,
                _ => continue,
            }
        } else {
            let bytes = match read_regular_file_nofollow_bytes_bounded(
                &entry_path,
                MAX_SINGLE_FILE_BYTES,
            ) {
                Ok(bytes) => bytes,
                Err(BoundedFileReadError::TooLarge) => return ExportOutcome::TooLarge,
                Err(BoundedFileReadError::Io) => continue,
            };
            if bytes.is_empty() {
                continue;
            }
            let ext = entry_path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("jsonl")
                .to_string();
            let file_name = entry_path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("session.jsonl")
                .to_string();
            return ExportOutcome::Payload(AgentPayloadV1::GenericSessionFiles {
                source_session_id: native_session_id.to_string(),
                is_directory: false,
                file_extension: ext,
                files: vec![BundleFileEntry {
                    relative_path: file_name,
                    bytes_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                }],
            });
        }
    }
    ExportOutcome::Missing
}

fn rewrite_generic_session_json_value(
    value: &mut Value,
    source_session_id: &str,
    new_session_id: &str,
    source_workspace_root: &str,
    target_workspace_root: &str,
) {
    match value {
        Value::String(text) => {
            if text == source_session_id {
                *text = new_session_id.to_string();
            } else {
                *text =
                    remap_workspace_path_string(text, source_workspace_root, target_workspace_root);
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite_generic_session_json_value(
                    item,
                    source_session_id,
                    new_session_id,
                    source_workspace_root,
                    target_workspace_root,
                );
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if matches!(key.as_str(), "id" | "sessionId" | "session_id")
                    && item.as_str() == Some(source_session_id)
                {
                    *item = Value::String(new_session_id.to_string());
                } else {
                    rewrite_generic_session_json_value(
                        item,
                        source_session_id,
                        new_session_id,
                        source_workspace_root,
                        target_workspace_root,
                    );
                }
            }
        }
        _ => {}
    }
}

fn rewrite_generic_session_bytes(
    relative_path: &str,
    bytes: Vec<u8>,
    source_session_id: &str,
    new_session_id: &str,
    source_workspace_root: &str,
    target_workspace_root: &str,
) -> Vec<u8> {
    let lower = relative_path.to_ascii_lowercase();
    if lower.ends_with(".json")
        && let Ok(text) = std::str::from_utf8(&bytes)
        && let Ok(mut parsed) = serde_json::from_str::<Value>(text)
    {
        rewrite_generic_session_json_value(
            &mut parsed,
            source_session_id,
            new_session_id,
            source_workspace_root,
            target_workspace_root,
        );
        if let Ok(encoded) = serde_json::to_vec_pretty(&parsed) {
            return encoded;
        }
    } else if lower.ends_with(".jsonl")
        && let Ok(text) = std::str::from_utf8(&bytes)
    {
        let mut rewritten = String::with_capacity(text.len() + 128);
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(mut parsed) = serde_json::from_str::<Value>(trimmed) {
                rewrite_generic_session_json_value(
                    &mut parsed,
                    source_session_id,
                    new_session_id,
                    source_workspace_root,
                    target_workspace_root,
                );
                if let Ok(encoded) = serde_json::to_string(&parsed) {
                    rewritten.push_str(&encoded);
                    rewritten.push('\n');
                    continue;
                }
            }
            rewritten.push_str(trimmed);
            rewritten.push('\n');
        }
        return rewritten.into_bytes();
    }
    bytes
}

#[allow(clippy::too_many_arguments)]
fn import_generic_agent(
    spec: &GenericAgentCloneSpec,
    db_path: &Path,
    source_session_id: &str,
    is_directory: bool,
    file_extension: &str,
    files: &[BundleFileEntry],
    source_workspace_root: &str,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let home = private_home_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        spec.env_key,
        spec.default_relative,
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_agent_home_unavailable",
            format!(
                "{} home directory could not be resolved on target instance",
                spec.agent_id
            ),
        )
    })?;

    let new_session_id = Uuid::new_v4().to_string();
    let sessions_dir = home.join(spec.sessions_subdir);

    if is_directory {
        let target_dir = sessions_dir.join(&new_session_id);
        for entry in files {
            let (rel, raw_bytes) = decode_bundle_file(entry)?;
            let rewritten = rewrite_generic_session_bytes(
                &entry.relative_path,
                raw_bytes,
                source_session_id,
                &new_session_id,
                source_workspace_root,
                target_workspace_root,
            );
            write_file_atomic(&target_dir.join(rel), &rewritten)?;
        }
    } else if let Some(entry) = files.first() {
        let (_, raw_bytes) = decode_bundle_file(entry)?;
        let rewritten = rewrite_generic_session_bytes(
            &entry.relative_path,
            raw_bytes,
            source_session_id,
            &new_session_id,
            source_workspace_root,
            target_workspace_root,
        );
        let safe_ext = if file_extension.eq_ignore_ascii_case("json") {
            "json"
        } else {
            "jsonl"
        };
        let target_file = if spec.sessions_subdir == "projects" {
            sessions_dir
                .join(path_alnum_dash_slug(target_workspace_root))
                .join(format!("{new_session_id}.{safe_ext}"))
        } else {
            sessions_dir.join(format!("{new_session_id}.{safe_ext}"))
        };
        write_file_atomic(&target_file, &rewritten)?;
    }

    Ok(new_session_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use vibex_core::{AgentId, ProviderBindingMetadata, ProviderKind, ProviderOptions};

    fn profile_with_envs(agent_id: &str, envs: &[(&str, &Path)]) -> ProviderProfile {
        let env_json: Vec<Value> = envs
            .iter()
            .map(|(k, v)| json!({ "key": k, "value": v.to_string_lossy() }))
            .collect();
        let mut profile = ProviderProfile::local_default(ProviderKind::Acp);
        profile.agent_id = AgentId::parse(agent_id).expect("valid agent id");
        profile.display_name = format!("test-{agent_id}");
        profile.provider_options = ProviderOptions {
            schema_version: 1,
            entries: vec![ProviderBindingMetadata {
                key: "acp_config_json".to_string(),
                value: json!({ "env": env_json }).to_string(),
            }],
        };
        profile
    }

    fn profile_with_env(agent_id: &str, key: &str, value: &Path) -> ProviderProfile {
        profile_with_envs(agent_id, &[(key, value)])
    }

    #[test]
    fn all_user_visible_agents_are_covered_by_native_session_clone() {
        let mut supported: HashSet<&str> = HashSet::from([
            "claude",
            "codex",
            "opencode",
            "antigravity",
            DEEPSEEK_HARNESS_AGENT_ID,
            CODEBUDDY_CODE_AGENT_ID,
            GEMINI_AGENT_ID,
            PI_AGENT_ID,
            KIMI_AGENT_ID,
            COPILOT_AGENT_ID,
            CURSOR_AGENT_ID,
            GROK_AGENT_ID,
            HERMES_AGENT_ID,
            DEVIN_AGENT_ID,
            CLINE_AGENT_ID,
            ZCODE_AGENT_ID,
        ]);
        supported.extend(GENERIC_AGENT_CLONE_SPECS.iter().map(|spec| spec.agent_id));
        for agent_id in vibex_core::USER_VISIBLE_AGENT_IDS {
            assert!(
                supported.contains(agent_id),
                "user-visible agent `{agent_id}` is missing native session clone support"
            );
        }
    }

    #[test]
    fn extended_generic_agents_roundtrip_single_file_and_directory_sessions() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let src_ws = dir.path().join("src-ws");
        let dst_ws = dir.path().join("dst-ws");

        // Single JSONL file roundtrip (OMP / Pi-like session file).
        let omp_src = dir.path().join("src-omp");
        let omp_dst = dir.path().join("dst-omp");
        let omp_sid = Uuid::new_v4().to_string();
        let omp_file = omp_src
            .join("sessions")
            .join(dash_wrapped_cwd_slug(src_ws.to_str().unwrap()))
            .join(format!("2026-12-20_{omp_sid}.jsonl"));
        let jsonl = format!(
            "{}\n{}\n",
            json!({ "id": omp_sid, "cwd": src_ws.to_str().unwrap() }),
            json!({ "role": "user", "content": "hello omp" }),
        );
        write_file_atomic(&omp_file, jsonl.as_bytes()).unwrap();
        let new_omp_id = roundtrip_expect_payload(
            &db_path,
            "omp",
            &omp_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env("omp", "OMP_CONFIG_DIR", &omp_src),
            &profile_with_env("omp", "OMP_CONFIG_DIR", &omp_dst),
        );
        assert_ne!(new_omp_id, omp_sid);
        let restored =
            fs::read_to_string(omp_dst.join("sessions").join(format!("{new_omp_id}.jsonl")))
                .unwrap();
        let first_line: Value = serde_json::from_str(restored.lines().next().unwrap()).unwrap();
        assert_eq!(first_line["id"], new_omp_id);
        assert_eq!(first_line["cwd"], dst_ws.to_str().unwrap());

        // Directory bundle roundtrip (TRAE session directory).
        let trae_src = dir.path().join("src-trae");
        let trae_dst = dir.path().join("dst-trae");
        let trae_sid = Uuid::new_v4().to_string();
        write_file_atomic(
            &trae_src
                .join("sessions")
                .join(&trae_sid)
                .join("session.json"),
            serde_json::to_vec_pretty(&json!({
                "sessionId": trae_sid,
                "cwd": src_ws.to_str().unwrap(),
            }))
            .unwrap()
            .as_slice(),
        )
        .unwrap();
        let new_trae_id = roundtrip_expect_payload(
            &db_path,
            "trae",
            &trae_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env("trae", "TRAE_HOME", &trae_src),
            &profile_with_env("trae", "TRAE_HOME", &trae_dst),
        );
        assert_ne!(new_trae_id, trae_sid);
        let restored_json: Value = serde_json::from_str(
            &fs::read_to_string(
                trae_dst
                    .join("sessions")
                    .join(&new_trae_id)
                    .join("session.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(restored_json["sessionId"], new_trae_id);
        assert_eq!(restored_json["cwd"], dst_ws.to_str().unwrap());
    }

    #[test]
    fn qoder_and_qoder_cn_roundtrip_claude_compatible_projects_layout() {
        let qoder_spec = generic_agent_clone_spec("qoder").expect("qoder spec");
        assert_eq!(qoder_spec.env_key, "QODER_CONFIG_DIR");
        assert_eq!(qoder_spec.default_relative, &[".qoder"]);
        assert_eq!(qoder_spec.sessions_subdir, "projects");

        let qoder_cn_spec = generic_agent_clone_spec("qoder-cn").expect("qoder-cn spec");
        assert_eq!(qoder_cn_spec.env_key, "QODERCN_CONFIG_DIR");
        assert_eq!(qoder_cn_spec.default_relative, &[".qoder-cn"]);
        assert_eq!(qoder_cn_spec.sessions_subdir, "projects");

        let dir = tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let src_ws = dir.path().join("src-ws");
        let dst_ws = dir.path().join("dst-ws");
        let src_slug = path_alnum_dash_slug(src_ws.to_str().unwrap());
        let dst_slug = path_alnum_dash_slug(dst_ws.to_str().unwrap());

        for (agent_id, env_key, legacy_env_key) in [
            ("qoder", "QODER_CONFIG_DIR", "QODER_HOME"),
            ("qoder-cn", "QODERCN_CONFIG_DIR", "QODER_CN_HOME"),
        ] {
            let src_home = dir.path().join(format!("src-{agent_id}"));
            let dst_home = dir.path().join(format!("dst-{agent_id}"));
            let sid = Uuid::new_v4().to_string();
            let src_file = src_home
                .join("projects")
                .join(&src_slug)
                .join(format!("{sid}.jsonl"));
            let jsonl = format!(
                "{}\n{}\n",
                json!({
                    "type": "user",
                    "sessionId": sid,
                    "cwd": src_ws.to_str().unwrap(),
                    "message": { "role": "user", "content": format!("hello {agent_id}") }
                }),
                json!({
                    "type": "assistant",
                    "sessionId": sid,
                    "cwd": src_ws.to_str().unwrap(),
                    "message": { "role": "assistant", "content": "hi" }
                }),
            );
            write_file_atomic(&src_file, jsonl.as_bytes()).unwrap();

            let new_id = roundtrip_expect_payload(
                &db_path,
                agent_id,
                &sid,
                &src_ws,
                &dst_ws,
                &profile_with_env(agent_id, env_key, &src_home),
                &profile_with_env(agent_id, env_key, &dst_home),
            );
            assert_ne!(new_id, sid);

            let dst_file = dst_home
                .join("projects")
                .join(&dst_slug)
                .join(format!("{new_id}.jsonl"));
            assert!(
                dst_file.is_file(),
                "expected {agent_id} import at {}",
                dst_file.display()
            );
            let restored = fs::read_to_string(&dst_file).unwrap();
            let lines: Vec<Value> = restored
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(lines.len(), 2);
            for line in lines {
                assert_eq!(line["sessionId"], new_id);
                assert_eq!(line["cwd"], dst_ws.to_str().unwrap());
            }

            // Legacy fallback: sessions saved under old `QODER_HOME`/`QODER_CN_HOME`
            // `sessions/<sid>.jsonl` still export and import into `projects/<dst-slug>/`.
            let legacy_src_home = dir.path().join(format!("legacy-src-{agent_id}"));
            let legacy_dst_home = dir.path().join(format!("legacy-dst-{agent_id}"));
            let legacy_sid = Uuid::new_v4().to_string();
            let legacy_file = legacy_src_home
                .join("sessions")
                .join(format!("{legacy_sid}.jsonl"));
            let legacy_jsonl = format!(
                "{}\n",
                json!({
                    "type": "user",
                    "sessionId": legacy_sid,
                    "cwd": src_ws.to_str().unwrap(),
                    "message": { "role": "user", "content": "legacy session" }
                })
            );
            write_file_atomic(&legacy_file, legacy_jsonl.as_bytes()).unwrap();

            let migrated_id = roundtrip_expect_payload(
                &db_path,
                agent_id,
                &legacy_sid,
                &src_ws,
                &dst_ws,
                &profile_with_env(agent_id, legacy_env_key, &legacy_src_home),
                &profile_with_env(agent_id, env_key, &legacy_dst_home),
            );
            let migrated_file = legacy_dst_home
                .join("projects")
                .join(&dst_slug)
                .join(format!("{migrated_id}.jsonl"));
            assert!(
                migrated_file.is_file(),
                "expected legacy {agent_id} import at {}",
                migrated_file.display()
            );
            let migrated_line: Value = serde_json::from_str(
                fs::read_to_string(&migrated_file)
                    .unwrap()
                    .lines()
                    .next()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(migrated_line["sessionId"], migrated_id);
            assert_eq!(migrated_line["cwd"], dst_ws.to_str().unwrap());
        }
    }

    fn roundtrip_expect_payload(
        db_path: &Path,
        agent_id: &str,
        source_native_id: &str,
        source_ws: &Path,
        target_ws: &Path,
        source_profile: &ProviderProfile,
        target_profile: &ProviderProfile,
    ) -> String {
        let exported = export_extended_agent_artifact(
            db_path,
            agent_id,
            source_native_id,
            source_ws,
            Some(source_profile),
        );
        let NativeArtifactExport::Exported(NativeSessionCloneArtifact::AgentNativePayload {
            agent_id: art_agent,
            format_version,
            payload_zstd_base64,
        }) = exported
        else {
            panic!("expected exported AgentNativePayload for {agent_id}");
        };
        assert_eq!(art_agent, agent_id);
        assert_eq!(format_version, 1);

        import_extended_agent_artifact(
            db_path,
            agent_id,
            &art_agent,
            format_version,
            &payload_zstd_base64,
            source_ws.to_str().unwrap(),
            target_ws.to_str().unwrap(),
            Some(target_profile),
        )
        .expect("import succeeds")
        .expect("returns new native session id")
    }

    #[test]
    fn hashes_and_slugs_match_agent_conventions() {
        assert_eq!(
            md5_hex(b"/home/dev/workspace/vibex"),
            "ffc243f0e8621df7af0b10df004ba767"
        );
        assert_eq!(
            percent_encode_cwd("/home/dev/workspace/vibex"),
            "%2Fhome%2Fdev%2Fworkspace%2Fvibex"
        );
        assert_eq!(
            dash_wrapped_cwd_slug("/home/dev/code/vibex"),
            "--home-dev-code-vibex--"
        );
        assert_eq!(
            kimi_workspace_dir_key("/home/dev/workspace/vibex"),
            format!(
                "wd_vibex_{}",
                &sha256_hex("/home/dev/workspace/vibex")[..12]
            )
        );
    }

    #[test]
    fn deepseek_harness_roundtrips_zstd_session_and_rewrites_cwd() {
        let dir = tempdir().unwrap();
        let src_home = dir.path().join("src-dsh");
        let dst_home = dir.path().join("dst-dsh");
        let src_ws = dir.path().join("src-ws");
        let dst_ws = dir.path().join("dst-ws");
        let sid = Uuid::new_v4().to_string();

        let src_file = src_home
            .join("sessions")
            .join(dash_wrapped_cwd_slug(src_ws.to_str().unwrap()))
            .join(&sid)
            .join("session.v3.jsonl.zstd");
        let jsonl = format!(
            "{}\n{}\n",
            json!({
                "type": "session",
                "version": 3,
                "id": sid,
                "cwd": src_ws.to_str().unwrap(),
            }),
            json!({
                "type": "message",
                "role": "user",
                "content": "hello",
            }),
        );
        let compressed = zstd::stream::encode_all(jsonl.as_bytes(), 3).unwrap();
        write_file_atomic(&src_file, &compressed).unwrap();

        let new_id = roundtrip_expect_payload(
            &dir.path().join("vibex.db"),
            DEEPSEEK_HARNESS_AGENT_ID,
            &sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(DEEPSEEK_HARNESS_AGENT_ID, "DSH_HOME", &src_home),
            &profile_with_env(DEEPSEEK_HARNESS_AGENT_ID, "DSH_HOME", &dst_home),
        );
        assert_ne!(new_id, sid);
        let dst_file = dst_home
            .join("sessions")
            .join(dash_wrapped_cwd_slug(dst_ws.to_str().unwrap()))
            .join(&new_id)
            .join("session.v3.jsonl.zstd");
        let raw = zstd::stream::decode_all(fs::read(&dst_file).unwrap().as_slice()).unwrap();
        let text = String::from_utf8(raw).unwrap();
        let line0: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(line0["id"], new_id);
        assert_eq!(line0["cwd"], dst_ws.to_str().unwrap());
    }

    #[test]
    fn codebuddy_gemini_and_pi_roundtrip_native_state() {
        let dir = tempdir().unwrap();
        let src_ws = dir.path().join("src-ws");
        let dst_ws = dir.path().join("dst-ws");
        let db_path = dir.path().join("vibex.db");

        // CodeBuddy
        let cb_src = dir.path().join("src-cb");
        let cb_dst = dir.path().join("dst-cb");
        let cb_sid = Uuid::new_v4().to_string();
        write_file_atomic(
            &cb_src
                .join("projects")
                .join("src-slug")
                .join(format!("{cb_sid}.jsonl")),
            format!(
                "{}\n",
                json!({
                    "type": "session-meta",
                    "sessionId": cb_sid,
                    "cwd": src_ws.to_str().unwrap(),
                })
            )
            .as_bytes(),
        )
        .unwrap();
        let new_cb = roundtrip_expect_payload(
            &db_path,
            CODEBUDDY_CODE_AGENT_ID,
            &cb_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(CODEBUDDY_CODE_AGENT_ID, "CODEBUDDY_HOME", &cb_src),
            &profile_with_env(CODEBUDDY_CODE_AGENT_ID, "CODEBUDDY_HOME", &cb_dst),
        );
        let cb_out = fs::read_to_string(
            cb_dst
                .join("projects")
                .join(path_alnum_dash_slug(dst_ws.to_str().unwrap()))
                .join(format!("{new_cb}.jsonl")),
        )
        .unwrap();
        let cb_line0: Value = serde_json::from_str(cb_out.lines().next().unwrap()).unwrap();
        assert_eq!(cb_line0["sessionId"], new_cb);
        assert_eq!(cb_line0["cwd"], dst_ws.to_str().unwrap());

        // Gemini
        let gm_src = dir.path().join("src-gemini");
        let gm_dst = dir.path().join("dst-gemini");
        let gm_sid = Uuid::new_v4().to_string();
        let gm_short: String = gm_sid.chars().take(8).collect();
        write_file_atomic(
            &gm_src
                .join("tmp")
                .join("src-ws")
                .join("chats")
                .join(format!("session-2026-11-30T10-00-{gm_short}.jsonl")),
            format!(
                "{{\"sessionId\":\"{gm_sid}\",\"projectHash\":\"{}\",\"kind\":\"main\"}}\n{{\"id\":\"m1\",\"type\":\"user\",\"content\":\"hi\"}}\n",
                sha256_hex(src_ws.to_str().unwrap())
            )
            .as_bytes(),
        )
        .unwrap();
        let new_gm = roundtrip_expect_payload(
            &db_path,
            GEMINI_AGENT_ID,
            &gm_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(GEMINI_AGENT_ID, "GEMINI_HOME", &gm_src),
            &profile_with_env(GEMINI_AGENT_ID, "GEMINI_HOME", &gm_dst),
        );
        let dst_project_root = fs::read_to_string(gm_dst.join("tmp/dst-ws/.project_root")).unwrap();
        assert_eq!(dst_project_root, dst_ws.to_str().unwrap());
        let chat_files: Vec<PathBuf> = fs::read_dir(gm_dst.join("tmp/dst-ws/chats"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(chat_files.len(), 1);
        let gm_line0: Value = serde_json::from_str(
            fs::read_to_string(&chat_files[0])
                .unwrap()
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(gm_line0["sessionId"], new_gm);
        assert_eq!(
            gm_line0["projectHash"],
            sha256_hex(dst_ws.to_str().unwrap())
        );

        // Pi
        let pi_src = dir.path().join("src-pi");
        let pi_dst = dir.path().join("dst-pi");
        let pi_sid = Uuid::new_v4().to_string();
        write_file_atomic(
            &pi_src
                .join("sessions")
                .join(dash_wrapped_cwd_slug(src_ws.to_str().unwrap()))
                .join(format!("2026-11-30T10-00-00-000Z_{pi_sid}.jsonl")),
            format!(
                "{}\n",
                json!({
                    "type": "session",
                    "version": 3,
                    "id": pi_sid,
                    "cwd": src_ws.to_str().unwrap(),
                })
            )
            .as_bytes(),
        )
        .unwrap();
        let pi_src_map = dir.path().join("src-pi-map.json");
        let pi_dst_map = dir.path().join("dst-pi-map.json");
        let new_pi = roundtrip_expect_payload(
            &db_path,
            PI_AGENT_ID,
            &pi_sid,
            &src_ws,
            &dst_ws,
            &profile_with_envs(
                PI_AGENT_ID,
                &[
                    ("PI_CODING_AGENT_DIR", &pi_src),
                    ("PI_ACP_SESSION_MAP_PATH", &pi_src_map),
                ],
            ),
            &profile_with_envs(
                PI_AGENT_ID,
                &[
                    ("PI_CODING_AGENT_DIR", &pi_dst),
                    ("PI_ACP_SESSION_MAP_PATH", &pi_dst_map),
                ],
            ),
        );
        let pi_files: Vec<PathBuf> = fs::read_dir(
            pi_dst
                .join("sessions")
                .join(dash_wrapped_cwd_slug(dst_ws.to_str().unwrap())),
        )
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
        assert_eq!(pi_files.len(), 1);
        let pi_line0: Value = serde_json::from_str(
            fs::read_to_string(&pi_files[0])
                .unwrap()
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(pi_line0["id"], new_pi);
        assert_eq!(pi_line0["cwd"], dst_ws.to_str().unwrap());
        let pi_map_doc: Value =
            serde_json::from_str(&fs::read_to_string(&pi_dst_map).unwrap()).unwrap();
        assert_eq!(
            pi_map_doc["sessions"][&new_pi]["cwd"],
            dst_ws.to_str().unwrap()
        );
    }

    #[test]
    fn kimi_copilot_cursor_grok_and_cline_roundtrip_native_state() {
        let dir = tempdir().unwrap();
        let src_ws = dir.path().join("src-ws");
        let dst_ws = dir.path().join("dst-ws");
        let db_path = dir.path().join("vibex.db");

        // Kimi
        let km_src = dir.path().join("src-kimi");
        let km_dst = dir.path().join("dst-kimi");
        let km_sid = format!("session_{}", Uuid::new_v4());
        let km_src_dir = km_src
            .join("sessions")
            .join(kimi_workspace_dir_key(src_ws.to_str().unwrap()))
            .join(&km_sid);
        write_file_atomic(
            &km_src_dir.join("state.json"),
            json!({
                "id": km_sid,
                "version": 2,
                "cwd": src_ws.to_str().unwrap(),
                "agents": { "main": { "homedir": km_src_dir.join("agents/main").to_string_lossy() } }
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        write_file_atomic(
            &km_src_dir.join("agents/main/wire.jsonl"),
            b"{\"type\":\"turn\"}\n",
        )
        .unwrap();
        let new_km = roundtrip_expect_payload(
            &db_path,
            KIMI_AGENT_ID,
            &km_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(KIMI_AGENT_ID, "KIMI_CODE_HOME", &km_src),
            &profile_with_env(KIMI_AGENT_ID, "KIMI_CODE_HOME", &km_dst),
        );
        let km_dst_dir = km_dst
            .join("sessions")
            .join(kimi_workspace_dir_key(dst_ws.to_str().unwrap()))
            .join(&new_km);
        let km_state: Value =
            serde_json::from_str(&fs::read_to_string(km_dst_dir.join("state.json")).unwrap())
                .unwrap();
        assert_eq!(km_state["id"], new_km);
        assert_eq!(km_state["cwd"], dst_ws.to_str().unwrap());
        assert!(km_dst_dir.join("agents/main/wire.jsonl").is_file());

        // Copilot
        let cp_src = dir.path().join("src-copilot");
        let cp_dst = dir.path().join("dst-copilot");
        let cp_sid = Uuid::new_v4().to_string();
        let cp_src_dir = cp_src.join("session-state").join(&cp_sid);
        write_file_atomic(
            &cp_src_dir.join("workspace.yaml"),
            format!("id: {cp_sid}\ncwd: {}\n", src_ws.display()).as_bytes(),
        )
        .unwrap();
        write_file_atomic(
            &cp_src_dir.join("events.jsonl"),
            format!(
                "{}\n",
                json!({
                    "type": "session.start",
                    "data": {
                        "sessionId": cp_sid,
                        "context": {
                            "cwd": src_ws.to_str().unwrap(),
                        },
                    },
                })
            )
            .as_bytes(),
        )
        .unwrap();
        let new_cp = roundtrip_expect_payload(
            &db_path,
            COPILOT_AGENT_ID,
            &cp_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(COPILOT_AGENT_ID, "COPILOT_HOME", &cp_src),
            &profile_with_env(COPILOT_AGENT_ID, "COPILOT_HOME", &cp_dst),
        );
        let cp_yaml = fs::read_to_string(
            cp_dst
                .join("session-state")
                .join(&new_cp)
                .join("workspace.yaml"),
        )
        .unwrap();
        assert!(cp_yaml.contains(&format!("id: {new_cp}")));
        assert!(cp_yaml.contains(&format!("cwd: {}", dst_ws.display())));

        // Cursor
        let cur_src = dir.path().join("src-cursor");
        let cur_dst = dir.path().join("dst-cursor");
        let cur_sid = Uuid::new_v4().to_string();
        let cur_chat = cur_src
            .join("chats")
            .join(md5_hex(src_ws.to_str().unwrap().as_bytes()))
            .join(&cur_sid);
        fs::create_dir_all(&cur_chat).unwrap();
        {
            let conn = Connection::open(cur_chat.join("store.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT); CREATE TABLE blobs (id TEXT PRIMARY KEY, data BLOB);",
            )
            .unwrap();
            let meta_hex = encode_hex_lower(
                json!({ "agentId": cur_sid, "name": "Test" })
                    .to_string()
                    .as_bytes(),
            );
            conn.execute("INSERT INTO meta VALUES ('0', ?1)", params![meta_hex])
                .unwrap();
            conn.execute("INSERT INTO blobs VALUES ('b1', X'DEADBEEF')", [])
                .unwrap();
        }
        let new_cur = roundtrip_expect_payload(
            &db_path,
            CURSOR_AGENT_ID,
            &cur_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(CURSOR_AGENT_ID, "CURSOR_CONFIG_DIR", &cur_src),
            &profile_with_env(CURSOR_AGENT_ID, "CURSOR_CONFIG_DIR", &cur_dst),
        );
        let dst_cur_db = cur_dst
            .join("chats")
            .join(md5_hex(dst_ws.to_str().unwrap().as_bytes()))
            .join(&new_cur)
            .join("store.db");
        let conn = Connection::open(&dst_cur_db).unwrap();
        let hex_val: String = conn
            .query_row("SELECT value FROM meta WHERE key = '0'", [], |r| r.get(0))
            .unwrap();
        let parsed: Value = serde_json::from_slice(&decode_hex_bytes(&hex_val).unwrap()).unwrap();
        assert_eq!(parsed["agentId"], new_cur);
        assert!(
            cur_dst
                .join("acp-sessions")
                .join(&new_cur)
                .join("meta.json")
                .is_file()
        );

        // Grok
        let gr_src = dir.path().join("src-grok");
        let gr_dst = dir.path().join("dst-grok");
        let gr_sid = Uuid::new_v4().to_string();
        let gr_dir = gr_src
            .join("sessions")
            .join(percent_encode_cwd(src_ws.to_str().unwrap()))
            .join(&gr_sid);
        write_file_atomic(
            &gr_dir.join("summary.json"),
            json!({ "info": { "id": gr_sid, "cwd": src_ws.to_str().unwrap() } })
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        write_file_atomic(&gr_dir.join("chat_history.jsonl"), b"{\"type\":\"user\"}\n").unwrap();
        let new_gr = roundtrip_expect_payload(
            &db_path,
            GROK_AGENT_ID,
            &gr_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(GROK_AGENT_ID, "GROK_HOME", &gr_src),
            &profile_with_env(GROK_AGENT_ID, "GROK_HOME", &gr_dst),
        );
        let gr_summary: Value = serde_json::from_str(
            &fs::read_to_string(
                gr_dst
                    .join("sessions")
                    .join(percent_encode_cwd(dst_ws.to_str().unwrap()))
                    .join(&new_gr)
                    .join("summary.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(gr_summary["info"]["id"], new_gr);
        assert_eq!(gr_summary["info"]["cwd"], dst_ws.to_str().unwrap());

        // Cline
        let cl_src = dir.path().join("src-cline");
        let cl_dst = dir.path().join("dst-cline");
        let cl_sid = "1793973116642_mUo2z_cli";
        let cl_dir = cl_src.join("sessions").join(cl_sid);
        write_file_atomic(
            &cl_dir.join(format!("{cl_sid}.json")),
            json!({
                "version": 1,
                "session_id": cl_sid,
                "cwd": src_ws.to_str().unwrap(),
                "workspace_root": src_ws.to_str().unwrap(),
                "messages_path": cl_dir.join(format!("{cl_sid}.messages.json")).to_string_lossy(),
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        write_file_atomic(
            &cl_dir.join(format!("{cl_sid}.messages.json")),
            b"[{\"role\":\"user\",\"content\":\"hi\"}]",
        )
        .unwrap();
        let new_cl = roundtrip_expect_payload(
            &db_path,
            CLINE_AGENT_ID,
            cl_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(CLINE_AGENT_ID, "CLINE_DATA_DIR", &cl_src),
            &profile_with_env(CLINE_AGENT_ID, "CLINE_DATA_DIR", &cl_dst),
        );
        assert!(new_cl.ends_with("_cli"));
        let cl_out: Value = serde_json::from_str(
            &fs::read_to_string(
                cl_dst
                    .join("sessions")
                    .join(&new_cl)
                    .join(format!("{new_cl}.json")),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(cl_out["session_id"], new_cl);
        assert_eq!(cl_out["cwd"], dst_ws.to_str().unwrap());
        assert!(
            cl_dst
                .join("sessions")
                .join(&new_cl)
                .join(format!("{new_cl}.messages.json"))
                .is_file()
        );
    }

    #[test]
    fn hermes_devin_and_zcode_roundtrip_sqlite_sessions() {
        let dir = tempdir().unwrap();
        let src_ws = dir.path().join("src-ws");
        let dst_ws = dir.path().join("dst-ws");
        let db_path = dir.path().join("vibex.db");

        // Hermes
        let hm_src = dir.path().join("src-hermes");
        let hm_dst = dir.path().join("dst-hermes");
        fs::create_dir_all(&hm_src).unwrap();
        let hm_sid = Uuid::new_v4().to_string();
        {
            let conn = Connection::open(hm_src.join("state.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_version (version INTEGER NOT NULL);
                 INSERT INTO schema_version VALUES (7);
                 CREATE TABLE sessions (id TEXT PRIMARY KEY, source TEXT NOT NULL, cwd TEXT, title TEXT);
                 CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, role TEXT NOT NULL, content TEXT);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO sessions VALUES (?1, 'acp', ?2, 'hi')",
                params![hm_sid, src_ws.to_str().unwrap()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO messages (session_id, role, content) VALUES (?1, 'user', 'hello hermes')",
                params![hm_sid],
            )
            .unwrap();
        }
        let new_hm = roundtrip_expect_payload(
            &db_path,
            HERMES_AGENT_ID,
            &hm_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(HERMES_AGENT_ID, "HERMES_HOME", &hm_src),
            &profile_with_env(HERMES_AGENT_ID, "HERMES_HOME", &hm_dst),
        );
        {
            let conn = Connection::open(hm_dst.join("state.db")).unwrap();
            let cwd: String = conn
                .query_row(
                    "SELECT cwd FROM sessions WHERE id = ?1",
                    params![new_hm],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(cwd, dst_ws.to_str().unwrap());
            let msg: String = conn
                .query_row(
                    "SELECT content FROM messages WHERE session_id = ?1",
                    params![new_hm],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(msg, "hello hermes");
        }

        // Devin
        let dv_src = dir.path().join("src-devin");
        let dv_dst = dir.path().join("dst-devin");
        fs::create_dir_all(&dv_src).unwrap();
        let dv_sid = "curious-puck";
        {
            let conn = Connection::open(dv_src.join("sessions.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE refinery_schema_history (version INT PRIMARY KEY, name TEXT);
                 INSERT INTO refinery_schema_history VALUES (1, 'init');
                 CREATE TABLE sessions (id TEXT PRIMARY KEY, working_directory TEXT NOT NULL, workspace_dirs TEXT);
                 CREATE TABLE message_nodes (row_id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, node_id INTEGER NOT NULL, chat_message TEXT);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO sessions VALUES (?1, ?2, ?3)",
                params![
                    dv_sid,
                    src_ws.to_str().unwrap(),
                    json!([src_ws.to_str().unwrap()]).to_string()
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO message_nodes (session_id, node_id, chat_message) VALUES (?1, 1, 'hello devin')",
                params![dv_sid],
            )
            .unwrap();
        }
        let new_dv = roundtrip_expect_payload(
            &db_path,
            DEVIN_AGENT_ID,
            dv_sid,
            &src_ws,
            &dst_ws,
            &profile_with_env(DEVIN_AGENT_ID, "DEVIN_DATA_DIR", &dv_src),
            &profile_with_env(DEVIN_AGENT_ID, "DEVIN_DATA_DIR", &dv_dst),
        );
        {
            let conn = Connection::open(dv_dst.join("sessions.db")).unwrap();
            let wd: String = conn
                .query_row(
                    "SELECT working_directory FROM sessions WHERE id = ?1",
                    params![new_dv],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(wd, dst_ws.to_str().unwrap());
            let node_msg: String = conn
                .query_row(
                    "SELECT chat_message FROM message_nodes WHERE session_id = ?1",
                    params![new_dv],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(node_msg, "hello devin");
        }

        // ZCode
        let zc_src = dir.path().join("src-zcode-home");
        let zc_dst = dir.path().join("dst-zcode-home");
        let zc_acp_id = Uuid::new_v4().to_string();
        let zc_sid = format!("sess_{}", Uuid::new_v4());
        fs::create_dir_all(zc_src.join(".zcode/cli/db")).unwrap();
        write_file_atomic(
            &zc_src.join(".zcode/v2/acp-lazy-sessions.json"),
            json!({
                &zc_acp_id: {
                    "cwd": src_ws.to_str().unwrap(),
                    "zcodeSid": zc_sid,
                    "createdAt": 123456
                }
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        {
            let conn = Connection::open(zc_src.join(".zcode/cli/db/db.sqlite")).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_migration (id TEXT PRIMARY KEY, checksum TEXT NOT NULL, time_applied INTEGER NOT NULL);
                 INSERT INTO schema_migration VALUES ('m1', 'abc', 1);
                 CREATE TABLE session (id TEXT PRIMARY KEY, project_id TEXT NOT NULL, directory TEXT NOT NULL, title TEXT);
                 CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, time_created INTEGER NOT NULL, data TEXT);
                 CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT NOT NULL, session_id TEXT NOT NULL, time_created INTEGER NOT NULL, data TEXT);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO session VALUES (?1, 'proj_src', ?2, 'hello zcode')",
                params![zc_sid, src_ws.to_str().unwrap()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO message VALUES ('msg_1', ?1, 100, '{\"role\":\"user\"}')",
                params![zc_sid],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO part VALUES ('prt_1', 'msg_1', ?1, 100, '{\"text\":\"hi\"}')",
                params![zc_sid],
            )
            .unwrap();
        }
        let new_zc_acp = roundtrip_expect_payload(
            &db_path,
            ZCODE_AGENT_ID,
            &zc_acp_id,
            &src_ws,
            &dst_ws,
            &profile_with_env(ZCODE_AGENT_ID, "HOME", &zc_src),
            &profile_with_env(ZCODE_AGENT_ID, "HOME", &zc_dst),
        );
        let lazy_doc: Value = serde_json::from_str(
            &fs::read_to_string(zc_dst.join(".zcode/v2/acp-lazy-sessions.json")).unwrap(),
        )
        .unwrap();
        let mapped_sid = lazy_doc[&new_zc_acp]["zcodeSid"].as_str().unwrap();
        assert_eq!(lazy_doc[&new_zc_acp]["cwd"], dst_ws.to_str().unwrap());
        {
            let conn = Connection::open(zc_dst.join(".zcode/cli/db/db.sqlite")).unwrap();
            let dir_val: String = conn
                .query_row(
                    "SELECT directory FROM session WHERE id = ?1",
                    params![mapped_sid],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(dir_val, dst_ws.to_str().unwrap());
            let part_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM part p JOIN message m ON p.message_id = m.id WHERE m.session_id = ?1",
                    params![mapped_sid],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(part_count, 1);
        }
    }

    #[test]
    fn oversized_deepseek_and_generic_session_files_return_too_large_without_slurping() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let src_ws = dir.path().join("src-ws");
        fs::create_dir_all(&src_ws).unwrap();

        // 1. Oversized DeepSeek raw .jsonl (> MAX_SINGLE_FILE_BYTES) returns TooLarge.
        let dsh_home = dir.path().join("dsh-oversized");
        let dsh_sid = "dsh-big-1";
        let dsh_dir = dsh_home.join("sessions").join("-src-ws").join(dsh_sid);
        fs::create_dir_all(&dsh_dir).unwrap();
        let dsh_file = dsh_dir.join("session.v3.jsonl");
        File::create(&dsh_file)
            .unwrap()
            .set_len((MAX_SINGLE_FILE_BYTES as u64) + 1)
            .unwrap();
        let dsh_profile = profile_with_env(DEEPSEEK_HARNESS_AGENT_ID, "DSH_HOME", &dsh_home);
        assert!(matches!(
            export_deepseek_harness(&db_path, dsh_sid, &src_ws, Some(&dsh_profile)),
            ExportOutcome::TooLarge
        ));

        // 2. Oversized DeepSeek .jsonl.zstd (> MAX_SINGLE_FILE_BYTES) returns TooLarge before reading.
        let dsh_zstd_home = dir.path().join("dsh-zstd-oversized");
        let dsh_zstd_dir = dsh_zstd_home.join("sessions").join("-src-ws").join(dsh_sid);
        fs::create_dir_all(&dsh_zstd_dir).unwrap();
        let dsh_zstd_file = dsh_zstd_dir.join("session.v3.jsonl.zstd");
        File::create(&dsh_zstd_file)
            .unwrap()
            .set_len((MAX_SINGLE_FILE_BYTES as u64) + 1)
            .unwrap();
        let dsh_zstd_profile =
            profile_with_env(DEEPSEEK_HARNESS_AGENT_ID, "DSH_HOME", &dsh_zstd_home);
        assert!(matches!(
            export_deepseek_harness(&db_path, dsh_sid, &src_ws, Some(&dsh_zstd_profile)),
            ExportOutcome::TooLarge
        ));

        // 3. Oversized generic agent session file returns TooLarge without slurping.
        let omp_spec = generic_agent_clone_spec("omp").expect("omp generic spec");
        let omp_home = dir.path().join("omp-oversized");
        let omp_sid = "omp-big-1";
        let omp_sessions = omp_home.join(omp_spec.sessions_subdir);
        fs::create_dir_all(&omp_sessions).unwrap();
        File::create(omp_sessions.join(format!("{omp_sid}.jsonl")))
            .unwrap()
            .set_len((MAX_SINGLE_FILE_BYTES as u64) + 1)
            .unwrap();
        let omp_profile = profile_with_env("omp", omp_spec.env_key, &omp_home);
        assert!(matches!(
            export_generic_agent(omp_spec, &db_path, omp_sid, &src_ws, Some(&omp_profile)),
            ExportOutcome::TooLarge
        ));

        // 4. Oversized (> 4 MiB) metadata JSON is rejected by bounded metadata reader.
        let oversized_meta = dir.path().join("projects.json");
        File::create(&oversized_meta)
            .unwrap()
            .set_len((MAX_METADATA_JSON_BYTES as u64) + 1)
            .unwrap();
        assert!(matches!(
            read_regular_file_nofollow_utf8_bounded(&oversized_meta, MAX_METADATA_JSON_BYTES),
            Err(BoundedFileReadError::TooLarge)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn exporters_reject_symlinked_session_artifacts() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        let src_ws = dir.path().join("src-ws");
        fs::create_dir_all(&src_ws).unwrap();

        let outside_secret = dir.path().join("secret.jsonl");
        fs::write(
            &outside_secret,
            "{\"role\":\"user\",\"content\":\"secret\"}\n",
        )
        .unwrap();

        // 1. Symlinked DeepSeek session file is rejected.
        let dsh_home = dir.path().join("dsh-symlink");
        let dsh_sid = "dsh-link-1";
        let dsh_dir = dsh_home.join("sessions").join("-src-ws").join(dsh_sid);
        fs::create_dir_all(&dsh_dir).unwrap();
        symlink(&outside_secret, dsh_dir.join("session.v3.jsonl")).unwrap();
        let dsh_profile = profile_with_env(DEEPSEEK_HARNESS_AGENT_ID, "DSH_HOME", &dsh_home);
        assert!(matches!(
            export_deepseek_harness(&db_path, dsh_sid, &src_ws, Some(&dsh_profile)),
            ExportOutcome::Missing
        ));

        // 2. Symlinked CodeBuddy session file is rejected.
        let cb_home = dir.path().join("cb-symlink");
        let cb_sid = "cb-link-1";
        let cb_proj = cb_home.join("projects").join("proj-a");
        fs::create_dir_all(&cb_proj).unwrap();
        symlink(&outside_secret, cb_proj.join(format!("{cb_sid}.jsonl"))).unwrap();
        let cb_profile = profile_with_env(CODEBUDDY_CODE_AGENT_ID, "CODEBUDDY_HOME", &cb_home);
        assert!(matches!(
            export_codebuddy_code(cb_sid, Some(&cb_profile)),
            ExportOutcome::Missing
        ));

        // 3. Symlinked generic agent session file is rejected.
        let omp_spec = generic_agent_clone_spec("omp").expect("omp generic spec");
        let omp_home = dir.path().join("omp-symlink");
        let omp_sid = "omp-link-1";
        let omp_sessions = omp_home.join(omp_spec.sessions_subdir);
        fs::create_dir_all(&omp_sessions).unwrap();
        symlink(
            &outside_secret,
            omp_sessions.join(format!("{omp_sid}.jsonl")),
        )
        .unwrap();
        let omp_profile = profile_with_env("omp", omp_spec.env_key, &omp_home);
        assert!(matches!(
            export_generic_agent(omp_spec, &db_path, omp_sid, &src_ws, Some(&omp_profile)),
            ExportOutcome::Missing
        ));

        // 4. Symlinked session directory is rejected by collect_session_directory_files.
        let outside_dir = dir.path().join("outside-session-dir");
        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join("state.json"), "{}").unwrap();
        let link_dir = dir.path().join("linked-session-dir");
        symlink(&outside_dir, &link_dir).unwrap();
        assert!(
            collect_session_directory_files(&link_dir, &[])
                .unwrap()
                .is_empty()
        );
    }
}
