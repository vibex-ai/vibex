use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vibex_core::{VibexError, VibexResult, unix_timestamp_ms};
use vibex_db::{
    CURRENT_SCHEMA_VERSION, apply_migrations, current_schema_version, open_database, run_smoke,
};

pub const BACKUP_MANIFEST_SCHEMA_VERSION: &str = "vibex_backup.v1";
pub const MANIFEST_FILE_NAME: &str = "manifest.json";
pub const DATABASE_ARTIFACT_PATH: &str = "data/vibex.db";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(15);
static BACKUP_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupArtifactKind {
    Database,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupArtifact {
    pub path: String,
    pub kind: BackupArtifactKind,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationCompatibility {
    Ready,
    MigrationRequired,
    UnsupportedNewerSchema,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupExcludedContent {
    Prompts,
    AgentMessages,
    TerminalOutput,
    FileContents,
    Secrets,
    EnvValues,
    RawHeaders,
    ProviderNativePayloads,
    NativeIds,
    RawGitDiffs,
    RawLogs,
    DevicePrivateKeys,
    AuthTokens,
    RelayPairingSecrets,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupManifest {
    pub schema_version: String,
    pub created_at_ms: i64,
    pub app_version: String,
    pub source_database_schema_version: i64,
    pub expected_database_schema_version: i64,
    pub migration_compatibility: MigrationCompatibility,
    pub artifacts: Vec<BackupArtifact>,
    pub excluded_content: Vec<BackupExcludedContent>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct BackupCreateRequest {
    pub source_db_path: PathBuf,
    pub backup_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupCreateResult {
    pub backup_dir: PathBuf,
    pub database_artifact_path: PathBuf,
    pub manifest: BackupManifest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInspection {
    pub backup_dir: PathBuf,
    pub database_artifact_path: PathBuf,
    pub manifest: BackupManifest,
    pub database_schema_version: i64,
    pub migration_compatibility: MigrationCompatibility,
}

#[derive(Debug, Clone)]
pub struct BackupRestoreRequest {
    pub backup_dir: PathBuf,
    pub target_db_path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupRestoreStatus {
    Restored,
    RestoredMigrated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRestoreResult {
    pub target_db_path: PathBuf,
    pub source_schema_version: i64,
    pub restored_schema_version: i64,
    pub migration_compatibility: MigrationCompatibility,
    pub status: BackupRestoreStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRestoreSmokeResult {
    pub status: String,
    pub source_db_path: String,
    pub backup_path: String,
    pub restored_db_path: String,
    pub source_schema_version: i64,
    pub restored_schema_version: i64,
    pub migration_compatibility: MigrationCompatibility,
    pub round_trip_verified: bool,
    pub redaction_verified: bool,
}

pub fn classify_migration_compatibility(source_schema_version: i64) -> MigrationCompatibility {
    classify_migration_compatibility_against(source_schema_version, CURRENT_SCHEMA_VERSION)
}

fn classify_migration_compatibility_against(
    source_schema_version: i64,
    expected_schema_version: i64,
) -> MigrationCompatibility {
    if source_schema_version <= 0 || expected_schema_version <= 0 {
        MigrationCompatibility::Invalid
    } else if source_schema_version < expected_schema_version {
        MigrationCompatibility::MigrationRequired
    } else if source_schema_version == expected_schema_version {
        MigrationCompatibility::Ready
    } else {
        MigrationCompatibility::UnsupportedNewerSchema
    }
}

pub fn create_backup(request: BackupCreateRequest) -> VibexResult<BackupCreateResult> {
    if !request.source_db_path.exists() {
        return Err(VibexError::validation(
            "backup_source_database_missing",
            "backup source database does not exist",
        ));
    }

    let data_dir = request.backup_dir.join("data");
    let database_artifact_path = request.backup_dir.join(DATABASE_ARTIFACT_PATH);
    let manifest_path = request.backup_dir.join(MANIFEST_FILE_NAME);
    if manifest_path.exists() || database_artifact_path.exists() {
        return Err(VibexError::conflict(
            "backup_target_exists",
            "backup target already contains Vibex backup artifacts",
        ));
    }

    let conn = open_source_database_for_backup(&request.source_db_path)?;
    let source_schema_version = read_initialized_source_schema_version(&conn)?;

    fs::create_dir_all(&request.backup_dir).map_err(|err| {
        VibexError::storage(
            "backup_directory_create_failed",
            "failed to create backup directory",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    restrict_unix_permissions(
        &request.backup_dir,
        0o700,
        "backup_directory_permissions_failed",
        "failed to restrict backup directory permissions",
    )?;
    fs::create_dir_all(&data_dir).map_err(|err| {
        VibexError::storage(
            "backup_directory_create_failed",
            "failed to create backup directory",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    restrict_unix_permissions(
        &data_dir,
        0o700,
        "backup_directory_permissions_failed",
        "failed to restrict backup data directory permissions",
    )?;

    checkpoint_source_wal_if_active(&conn)?;
    let vacuum_sql = format!(
        "VACUUM main INTO '{}';",
        escape_sqlite_string(&database_artifact_path.display().to_string())
    );
    conn.execute_batch(&vacuum_sql).map_err(storage_io_error(
        "backup_database_copy_failed",
        "failed to copy SQLite database into backup artifact",
    ))?;
    drop(conn);
    restrict_unix_permissions(
        &database_artifact_path,
        0o600,
        "backup_database_permissions_failed",
        "failed to restrict backup database artifact permissions",
    )?;

    let copied_schema_version = read_database_schema_version(&database_artifact_path)?;
    if copied_schema_version != source_schema_version {
        return Err(VibexError::storage(
            "backup_database_schema_mismatch",
            "backup database artifact schema did not match source schema",
        )
        .with_diagnostic("sourceSchemaVersion", source_schema_version.to_string())
        .with_diagnostic("artifactSchemaVersion", copied_schema_version.to_string()));
    }

    let artifact = BackupArtifact {
        path: DATABASE_ARTIFACT_PATH.to_string(),
        kind: BackupArtifactKind::Database,
        size_bytes: file_size(&database_artifact_path)?,
        sha256: sha256_file(&database_artifact_path)?,
    };
    let manifest = BackupManifest {
        schema_version: BACKUP_MANIFEST_SCHEMA_VERSION.to_string(),
        created_at_ms: unix_timestamp_ms(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        source_database_schema_version: source_schema_version,
        expected_database_schema_version: CURRENT_SCHEMA_VERSION,
        migration_compatibility: classify_migration_compatibility(source_schema_version),
        artifacts: vec![artifact],
        excluded_content: default_excluded_content(),
        notes: vec!["Restore requires explicit target path; device keys and auth material are non-exportable by default.".to_string()],
    };
    write_manifest(&manifest_path, &manifest)?;

    Ok(BackupCreateResult {
        backup_dir: request.backup_dir,
        database_artifact_path,
        manifest,
    })
}

pub fn inspect_backup(backup_dir: &Path) -> VibexResult<BackupInspection> {
    ensure_non_symlink_backup_dir(backup_dir)?;

    let manifest = read_manifest(&backup_dir.join(MANIFEST_FILE_NAME))?;
    validate_manifest(&manifest)?;

    let database_artifact = database_artifact(&manifest)?;
    let (database_artifact_path, mut artifact_file, artifact_meta) =
        open_backup_database_artifact(backup_dir, &database_artifact.path)?;

    if artifact_meta.len() != database_artifact.size_bytes {
        return Err(VibexError::validation(
            "backup_database_artifact_size_mismatch",
            "backup database artifact size does not match manifest",
        ));
    }
    let (hashed_bytes, actual_sha256) =
        sha256_bounded_reader(&mut artifact_file, database_artifact.size_bytes)?;
    if hashed_bytes != database_artifact.size_bytes {
        return Err(VibexError::validation(
            "backup_database_artifact_size_mismatch",
            "backup database artifact size does not match manifest",
        ));
    }
    if actual_sha256 != database_artifact.sha256 {
        return Err(VibexError::validation(
            "backup_database_artifact_checksum_mismatch",
            "backup database artifact checksum does not match manifest",
        ));
    }
    drop(artifact_file);

    let database_schema_version = read_database_schema_version(&database_artifact_path)?;
    if database_schema_version != manifest.source_database_schema_version {
        return Err(VibexError::validation(
            "backup_database_schema_mismatch",
            "backup manifest schema version does not match database artifact",
        )
        .with_diagnostic(
            "manifestSchemaVersion",
            manifest.source_database_schema_version.to_string(),
        )
        .with_diagnostic("databaseSchemaVersion", database_schema_version.to_string()));
    }
    let migration_compatibility =
        classify_migration_compatibility(manifest.source_database_schema_version);

    Ok(BackupInspection {
        backup_dir: backup_dir.to_path_buf(),
        database_artifact_path,
        manifest,
        database_schema_version,
        migration_compatibility,
    })
}

pub fn restore_backup(request: BackupRestoreRequest) -> VibexResult<BackupRestoreResult> {
    let inspection = inspect_backup(&request.backup_dir)?;
    match inspection.migration_compatibility {
        MigrationCompatibility::UnsupportedNewerSchema => {
            return Err(VibexError::validation(
                "backup_restore_newer_schema_unsupported",
                "backup was created by a newer Vibex schema and cannot be restored safely",
            )
            .with_diagnostic(
                "sourceSchemaVersion",
                inspection
                    .manifest
                    .source_database_schema_version
                    .to_string(),
            )
            .with_diagnostic("currentSchemaVersion", CURRENT_SCHEMA_VERSION.to_string()));
        }
        MigrationCompatibility::Invalid => {
            return Err(VibexError::validation(
                "backup_restore_invalid_schema",
                "backup schema metadata is invalid",
            ));
        }
        MigrationCompatibility::Ready | MigrationCompatibility::MigrationRequired => {}
    }

    if database_family_exists(&request.target_db_path) {
        return Err(VibexError::conflict(
            "backup_restore_target_exists",
            "restore target database already exists",
        )
        .with_recovery_hint(
            "Choose an empty disposable target path or move the existing database first.",
        ));
    }

    let database_artifact = database_artifact(&inspection.manifest)?;
    let (_, src_file, src_meta) =
        open_backup_database_artifact(&request.backup_dir, &database_artifact.path)?;
    if src_meta.len() != database_artifact.size_bytes {
        return Err(VibexError::validation(
            "backup_database_artifact_size_mismatch",
            "backup database artifact size does not match manifest",
        ));
    }

    if let Some(parent) = request.target_db_path.parent()
        && !parent.as_os_str().is_empty()
        && parent != Path::new(".")
    {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(parent).map_err(|err| {
            VibexError::storage(
                "backup_restore_target_directory_failed",
                "failed to create restore target directory",
            )
            .with_diagnostic("error", err.to_string())
        })?;
    }

    let mut dest_options = OpenOptions::new();
    dest_options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        dest_options.mode(0o600);
    }
    let mut dest_file = dest_options.open(&request.target_db_path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            VibexError::conflict(
                "backup_restore_target_exists",
                "restore target database already exists",
            )
            .with_recovery_hint(
                "Choose an empty disposable target path or move the existing database first.",
            )
        } else {
            VibexError::storage(
                "backup_restore_copy_failed",
                "failed to create restore target database file",
            )
            .with_diagnostic("error", err.to_string())
        }
    })?;

    let copy_and_sync = (|| -> VibexResult<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            dest_file
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|err| {
                    VibexError::storage(
                        "backup_restore_permissions_failed",
                        "failed to restrict restored database file permissions",
                    )
                    .with_diagnostic("error", err.to_string())
                })?;
        }

        let expected_size = database_artifact.size_bytes;
        let mut bounded_src = src_file.take(expected_size.saturating_add(1));
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 16 * 1024];
        let mut copied: u64 = 0;
        loop {
            let read = bounded_src.read(&mut buffer).map_err(|err| {
                VibexError::storage(
                    "backup_restore_copy_failed",
                    "failed to read backup database artifact during restore",
                )
                .with_diagnostic("error", err.to_string())
            })?;
            if read == 0 {
                break;
            }
            copied = copied.saturating_add(read as u64);
            if copied > expected_size {
                return Err(VibexError::validation(
                    "backup_database_artifact_size_mismatch",
                    "backup database artifact exceeded manifest size during restore",
                ));
            }
            hasher.update(&buffer[..read]);
            dest_file.write_all(&buffer[..read]).map_err(|err| {
                VibexError::storage(
                    "backup_restore_copy_failed",
                    "failed to write backup database artifact to restore target",
                )
                .with_diagnostic("error", err.to_string())
            })?;
        }
        if copied != expected_size {
            return Err(VibexError::validation(
                "backup_database_artifact_size_mismatch",
                "backup database artifact size changed during restore",
            ));
        }
        let copied_sha256: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if copied_sha256 != database_artifact.sha256 {
            return Err(VibexError::validation(
                "backup_database_artifact_checksum_mismatch",
                "backup database artifact checksum changed during restore",
            ));
        }
        dest_file.sync_all().map_err(|err| {
            VibexError::storage(
                "backup_restore_copy_failed",
                "failed to flush restored database artifact to disk",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        Ok(())
    })();

    drop(dest_file);
    if let Err(err) = copy_and_sync {
        let _ = remove_database_family(&request.target_db_path);
        return Err(err);
    }

    let verify_result = (|| -> VibexResult<(BackupRestoreStatus, i64)> {
        let mut conn = open_database(&request.target_db_path)?;
        let status =
            if inspection.migration_compatibility == MigrationCompatibility::MigrationRequired {
                apply_migrations(&mut conn)?;
                BackupRestoreStatus::RestoredMigrated
            } else {
                BackupRestoreStatus::Restored
            };
        let restored_schema_version = current_schema_version(&conn)?;
        if restored_schema_version != CURRENT_SCHEMA_VERSION {
            return Err(VibexError::storage(
                "backup_restore_schema_verification_failed",
                "restored database schema did not reach the current expected version",
            )
            .with_diagnostic("restoredSchemaVersion", restored_schema_version.to_string())
            .with_diagnostic("currentSchemaVersion", CURRENT_SCHEMA_VERSION.to_string()));
        }
        Ok((status, restored_schema_version))
    })();

    let (status, restored_schema_version) = match verify_result {
        Ok(result) => result,
        Err(err) => {
            let _ = remove_database_family(&request.target_db_path);
            return Err(err);
        }
    };

    Ok(BackupRestoreResult {
        target_db_path: request.target_db_path,
        source_schema_version: inspection.manifest.source_database_schema_version,
        restored_schema_version,
        migration_compatibility: inspection.migration_compatibility,
        status,
    })
}

pub fn run_backup_restore_smoke() -> VibexResult<BackupRestoreSmokeResult> {
    let root = PathBuf::from("target").join("stage0");
    let source_db_path = root.join("vibex-backup-source.db");
    let backup_path = root.join("vibex-backup-smoke");
    let restored_db_path = root.join("vibex-backup-restored.db");

    remove_database_family(&source_db_path)?;
    remove_database_family(&restored_db_path)?;
    remove_dir_if_exists(&backup_path)?;

    let source_smoke = run_smoke(&source_db_path)?;
    let created = create_backup(BackupCreateRequest {
        source_db_path: source_db_path.clone(),
        backup_dir: backup_path.clone(),
    })?;
    let inspected = inspect_backup(&backup_path)?;
    let restored = restore_backup(BackupRestoreRequest {
        backup_dir: backup_path.clone(),
        target_db_path: restored_db_path.clone(),
    })?;
    let restored_marker = read_foundation_marker(&restored_db_path)?;
    if restored_marker != source_smoke.marker {
        return Err(VibexError::storage(
            "backup_restore_smoke_marker_mismatch",
            "restored database marker did not match source database marker",
        ));
    }

    let manifest_json = serde_json::to_string(&created.manifest).map_err(|err| {
        VibexError::storage(
            "backup_restore_smoke_manifest_encode_failed",
            "failed to encode backup manifest for smoke redaction check",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    assert_no_sensitive_sentinels(&manifest_json)?;
    let result_json = serde_json::to_string(&restored).map_err(|err| {
        VibexError::storage(
            "backup_restore_smoke_result_encode_failed",
            "failed to encode backup restore result for redaction check",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    assert_no_sensitive_sentinels(&result_json)?;

    Ok(BackupRestoreSmokeResult {
        status: "ok".to_string(),
        source_db_path: source_db_path.display().to_string(),
        backup_path: backup_path.display().to_string(),
        restored_db_path: restored_db_path.display().to_string(),
        source_schema_version: inspected.manifest.source_database_schema_version,
        restored_schema_version: restored.restored_schema_version,
        migration_compatibility: inspected.migration_compatibility,
        round_trip_verified: true,
        redaction_verified: true,
    })
}

fn validate_manifest(manifest: &BackupManifest) -> VibexResult<()> {
    if manifest.schema_version != BACKUP_MANIFEST_SCHEMA_VERSION {
        return Err(VibexError::validation(
            "backup_manifest_version_unsupported",
            "backup manifest schema version is unsupported",
        ));
    }
    if manifest.expected_database_schema_version <= 0 {
        return Err(VibexError::validation(
            "backup_manifest_expected_schema_invalid",
            "backup manifest expected schema version must be positive",
        )
        .with_diagnostic(
            "expectedSchemaVersion",
            manifest.expected_database_schema_version.to_string(),
        ));
    }
    if manifest.source_database_schema_version <= 0 {
        return Err(VibexError::validation(
            "backup_manifest_source_schema_invalid",
            "backup manifest source schema version must be positive",
        )
        .with_diagnostic(
            "sourceSchemaVersion",
            manifest.source_database_schema_version.to_string(),
        ));
    }
    let expected_compatibility = classify_migration_compatibility_against(
        manifest.source_database_schema_version,
        manifest.expected_database_schema_version,
    );
    if manifest.migration_compatibility != expected_compatibility {
        return Err(VibexError::validation(
            "backup_manifest_compatibility_mismatch",
            "backup manifest migration compatibility does not match manifest schema versions",
        ));
    }
    if manifest.artifacts.is_empty() {
        return Err(VibexError::validation(
            "backup_manifest_artifacts_missing",
            "backup manifest does not list any artifacts",
        ));
    }
    let mut seen = BTreeSet::new();
    for artifact in &manifest.artifacts {
        validate_artifact_path(&artifact.path)?;
        if !seen.insert(artifact.path.clone()) {
            return Err(VibexError::validation(
                "backup_manifest_duplicate_artifact",
                "backup manifest contains duplicate artifact paths",
            ));
        }
        if artifact.kind != BackupArtifactKind::Database || artifact.path != DATABASE_ARTIFACT_PATH
        {
            return Err(VibexError::validation(
                "backup_manifest_unexpected_artifact",
                "backup manifest contains an unexpected artifact",
            ));
        }
        if artifact.size_bytes == 0 || artifact.sha256.len() != 64 {
            return Err(VibexError::validation(
                "backup_manifest_artifact_invalid",
                "backup artifact metadata is invalid",
            ));
        }
    }
    ensure_excluded_content(manifest)?;
    Ok(())
}

fn ensure_excluded_content(manifest: &BackupManifest) -> VibexResult<()> {
    let excluded: BTreeSet<BackupExcludedContent> =
        manifest.excluded_content.iter().copied().collect();
    for required in default_excluded_content() {
        if !excluded.contains(&required) {
            return Err(VibexError::validation(
                "backup_manifest_exclusion_missing",
                "backup manifest is missing a required sensitive-content exclusion",
            ));
        }
    }
    Ok(())
}

fn database_artifact(manifest: &BackupManifest) -> VibexResult<&BackupArtifact> {
    manifest
        .artifacts
        .iter()
        .find(|artifact| {
            artifact.kind == BackupArtifactKind::Database && artifact.path == DATABASE_ARTIFACT_PATH
        })
        .ok_or_else(|| {
            VibexError::validation(
                "backup_database_artifact_not_listed",
                "backup manifest does not list the database artifact",
            )
        })
}

fn validate_artifact_path(value: &str) -> VibexResult<()> {
    let path = Path::new(value);
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(VibexError::validation(
            "backup_artifact_path_unsafe",
            "backup artifact path must be a relative path",
        ));
    }
    for component in path.components() {
        match component {
            Component::Normal(_) => {}
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(VibexError::validation(
                    "backup_artifact_path_unsafe",
                    "backup artifact path must not traverse outside the backup directory",
                ));
            }
        }
    }
    Ok(())
}

fn open_regular_file_no_symlink(path: &Path) -> std::io::Result<(File, fs::Metadata)> {
    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to open symlink or non-regular file",
        ));
    }
    let file = File::open(path)?;
    let fstat = file.metadata()?;
    if !fstat.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to open non-regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "file changed concurrently while opening",
            ));
        }
    }
    Ok((file, fstat))
}

fn ensure_non_symlink_backup_dir(backup_dir: &Path) -> VibexResult<()> {
    let meta = fs::symlink_metadata(backup_dir).map_err(|err| {
        VibexError::validation(
            "backup_directory_invalid",
            "backup directory does not exist or cannot be inspected",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(VibexError::validation(
            "backup_directory_unsafe",
            "backup directory must be a regular directory and not a symlink",
        ));
    }
    Ok(())
}

fn open_backup_database_artifact(
    backup_dir: &Path,
    relative_path: &str,
) -> VibexResult<(PathBuf, File, fs::Metadata)> {
    ensure_non_symlink_backup_dir(backup_dir)?;
    validate_artifact_path(relative_path)?;

    let components: Vec<_> = Path::new(relative_path).components().collect();
    if components.is_empty() {
        return Err(VibexError::validation(
            "backup_artifact_path_unsafe",
            "backup artifact path must not be empty",
        ));
    }

    let mut cursor = backup_dir.to_path_buf();
    for component in &components[..components.len().saturating_sub(1)] {
        cursor.push(component);
        let meta = fs::symlink_metadata(&cursor).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                VibexError::validation(
                    "backup_database_artifact_missing",
                    "backup database artifact is missing",
                )
            } else {
                VibexError::validation(
                    "backup_database_artifact_unsafe",
                    "failed to inspect backup artifact directory component",
                )
                .with_diagnostic("error", err.to_string())
            }
        })?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(VibexError::validation(
                "backup_database_artifact_unsafe",
                "backup artifact directory component must not be a symlink",
            ));
        }
    }

    cursor.push(components[components.len() - 1]);
    let (file, fstat) = open_regular_file_no_symlink(&cursor).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            VibexError::validation(
                "backup_database_artifact_missing",
                "backup database artifact is missing",
            )
        } else {
            VibexError::validation(
                "backup_database_artifact_unsafe",
                "backup database artifact must be a regular file and not a symlink",
            )
            .with_diagnostic("error", err.to_string())
        }
    })?;
    Ok((cursor, file, fstat))
}

fn read_manifest(path: &Path) -> VibexResult<BackupManifest> {
    let (file, fstat) = open_regular_file_no_symlink(path).map_err(|err| {
        VibexError::validation(
            "backup_manifest_read_failed",
            "failed to read backup manifest",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    if fstat.len() > MAX_MANIFEST_BYTES {
        return Err(VibexError::validation(
            "backup_manifest_read_failed",
            "backup manifest exceeds maximum allowed size",
        )
        .with_diagnostic("maxBytes", MAX_MANIFEST_BYTES.to_string()));
    }
    let mut bytes = Vec::with_capacity((fstat.len() as usize).min(64 * 1024));
    file.take(MAX_MANIFEST_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| {
            VibexError::validation(
                "backup_manifest_read_failed",
                "failed to read backup manifest",
            )
            .with_diagnostic("error", err.to_string())
        })?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(VibexError::validation(
            "backup_manifest_read_failed",
            "backup manifest exceeds maximum allowed size",
        )
        .with_diagnostic("maxBytes", MAX_MANIFEST_BYTES.to_string()));
    }
    let raw = String::from_utf8(bytes).map_err(|err| {
        VibexError::validation(
            "backup_manifest_read_failed",
            "backup manifest is not valid UTF-8",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    serde_json::from_str(&raw).map_err(|err| {
        VibexError::validation(
            "backup_manifest_decode_failed",
            "failed to decode backup manifest",
        )
        .with_diagnostic("error", err.to_string())
    })
}

fn write_manifest(path: &Path, manifest: &BackupManifest) -> VibexResult<()> {
    let json = serde_json::to_string_pretty(manifest).map_err(|err| {
        VibexError::storage(
            "backup_manifest_encode_failed",
            "failed to encode backup manifest",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    let (tmp_path, mut file) = create_unique_private_temp(path).map_err(|err| {
        VibexError::storage(
            "backup_manifest_write_failed",
            "failed to create temporary backup manifest",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    let write_result = file
        .write_all(json.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(VibexError::storage(
            "backup_manifest_write_failed",
            "failed to write backup manifest",
        )
        .with_diagnostic("error", err.to_string()));
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(VibexError::storage(
            "backup_manifest_write_failed",
            "failed to publish backup manifest",
        )
        .with_diagnostic("error", err.to_string()));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = File::open(parent).and_then(|dir| dir.sync_all());
    }
    Ok(())
}

fn create_unique_private_temp(path: &Path) -> std::io::Result<(PathBuf, File)> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "backup manifest path must include a file name",
            )
        })?;
    let pid = std::process::id();

    for _ in 0..64 {
        let seq = BACKUP_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(err) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(err);
                    }
                }
                return Ok((candidate, file));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary backup manifest file",
    ))
}

#[cfg(unix)]
fn restrict_unix_permissions(
    path: &Path,
    mode: u32,
    code: &'static str,
    message: &'static str,
) -> VibexResult<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|err| VibexError::storage(code, message).with_diagnostic("error", err.to_string()))
}

#[cfg(not(unix))]
fn restrict_unix_permissions(
    _path: &Path,
    _mode: u32,
    _code: &'static str,
    _message: &'static str,
) -> VibexResult<()> {
    Ok(())
}

fn open_source_database_for_backup(path: &Path) -> VibexResult<Connection> {
    let conn =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|err| {
            VibexError::storage(
                "backup_source_database_open_failed",
                "failed to open backup source database",
            )
            .with_diagnostic("error", err.to_string())
        })?;
    conn.busy_timeout(SQLITE_BUSY_TIMEOUT)
        .map_err(storage_io_error(
            "backup_source_database_open_failed",
            "failed to configure SQLite busy timeout for backup",
        ))?;
    Ok(conn)
}

fn read_initialized_source_schema_version(conn: &Connection) -> VibexResult<i64> {
    let has_schema_migrations: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |row| row.get(0),
        )
        .map_err(storage_io_error(
            "backup_source_schema_probe_failed",
            "failed to inspect backup source database schema",
        ))?;
    if has_schema_migrations == 0 {
        return Err(VibexError::validation(
            "backup_source_database_uninitialized",
            "backup source database does not contain an initialized Vibex schema",
        ));
    }

    let source_schema_version = current_schema_version(conn)?;
    if source_schema_version <= 0 {
        return Err(VibexError::validation(
            "backup_source_database_uninitialized",
            "backup source database schema version is invalid or uninitialized",
        )
        .with_diagnostic("sourceSchemaVersion", source_schema_version.to_string()));
    }

    Ok(source_schema_version)
}

fn checkpoint_source_wal_if_active(conn: &Connection) -> VibexResult<()> {
    let journal_mode: String = conn
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .map_err(storage_io_error(
            "backup_wal_checkpoint_failed",
            "failed to inspect source database journal mode before backup",
        ))?;
    if journal_mode.eq_ignore_ascii_case("wal") {
        conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);")
            .map_err(storage_io_error(
                "backup_wal_checkpoint_failed",
                "failed to checkpoint database WAL before backup",
            ))?;
    }
    Ok(())
}

fn read_database_schema_version(path: &Path) -> VibexResult<i64> {
    let _ = open_regular_file_no_symlink(path).map_err(|err| {
        VibexError::validation(
            "backup_database_artifact_unsafe",
            "backup database artifact must be a regular file and not a symlink",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    let conn =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|err| {
            VibexError::storage(
                "backup_database_open_read_only_failed",
                "failed to open backup database artifact read-only",
            )
            .with_diagnostic("error", err.to_string())
        })?;
    current_schema_version(&conn)
}

fn read_foundation_marker(path: &Path) -> VibexResult<String> {
    let conn = open_database(path)?;
    conn.query_row(
        "SELECT marker FROM foundation_smoke WHERE id = 1",
        [],
        |row| row.get::<_, String>(0),
    )
    .map_err(storage_io_error(
        "backup_restore_smoke_marker_read_failed",
        "failed to read restored smoke marker",
    ))
}

fn file_size(path: &Path) -> VibexResult<u64> {
    open_regular_file_no_symlink(path)
        .map(|(_, metadata)| metadata.len())
        .map_err(|err| {
            VibexError::storage(
                "backup_artifact_metadata_failed",
                "failed to read artifact metadata",
            )
            .with_diagnostic("error", err.to_string())
        })
}

fn sha256_bounded_reader(reader: &mut File, max_bytes: u64) -> VibexResult<(u64, String)> {
    let mut bounded = reader.take(max_bytes.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 16 * 1024];
    let mut total: u64 = 0;
    loop {
        let read = bounded.read(&mut buffer).map_err(|err| {
            VibexError::storage(
                "backup_artifact_hash_failed",
                "failed to read artifact for hashing",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        hasher.update(&buffer[..read]);
    }
    let digest = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((total, digest))
}

fn sha256_file(path: &Path) -> VibexResult<String> {
    let (mut file, _) = open_regular_file_no_symlink(path).map_err(|err| {
        VibexError::storage(
            "backup_artifact_hash_failed",
            "failed to open artifact for hashing",
        )
        .with_diagnostic("error", err.to_string())
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|err| {
            VibexError::storage(
                "backup_artifact_hash_failed",
                "failed to read artifact for hashing",
            )
            .with_diagnostic("error", err.to_string())
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn database_family_exists(path: &Path) -> bool {
    [path.to_path_buf(), wal_path(path), shm_path(path)]
        .iter()
        .any(|member| fs::symlink_metadata(member).is_ok())
}

fn remove_database_family(path: &Path) -> VibexResult<()> {
    let mut first_error = None;
    for member in [path.to_path_buf(), wal_path(path), shm_path(path)] {
        if let Err(err) = fs::remove_file(&member)
            && err.kind() != std::io::ErrorKind::NotFound
            && first_error.is_none()
        {
            first_error = Some(
                VibexError::storage(
                    "backup_smoke_database_cleanup_failed",
                    "failed to remove disposable smoke database file",
                )
                .with_diagnostic("error", err.to_string()),
            );
        }
    }
    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn remove_dir_if_exists(path: &Path) -> VibexResult<()> {
    if path.exists() {
        fs::remove_dir_all(path).map_err(|err| {
            VibexError::storage(
                "backup_smoke_directory_cleanup_failed",
                "failed to remove disposable smoke backup directory",
            )
            .with_diagnostic("error", err.to_string())
        })?;
    }
    Ok(())
}

fn wal_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", path.display()))
}

fn shm_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}-shm", path.display()))
}

fn default_excluded_content() -> Vec<BackupExcludedContent> {
    vec![
        BackupExcludedContent::Prompts,
        BackupExcludedContent::AgentMessages,
        BackupExcludedContent::TerminalOutput,
        BackupExcludedContent::FileContents,
        BackupExcludedContent::Secrets,
        BackupExcludedContent::EnvValues,
        BackupExcludedContent::RawHeaders,
        BackupExcludedContent::ProviderNativePayloads,
        BackupExcludedContent::NativeIds,
        BackupExcludedContent::RawGitDiffs,
        BackupExcludedContent::RawLogs,
        BackupExcludedContent::DevicePrivateKeys,
        BackupExcludedContent::AuthTokens,
        BackupExcludedContent::RelayPairingSecrets,
    ]
}

fn assert_no_sensitive_sentinels(value: &str) -> VibexResult<()> {
    for sentinel in [
        "super-secret",
        "secret-auth-token",
        "BEGIN PRIVATE KEY",
        "raw-provider-payload",
        "terminal output sentinel",
        "prompt body sentinel",
    ] {
        if value.contains(sentinel) {
            return Err(VibexError::storage(
                "backup_restore_smoke_redaction_failed",
                "backup/restore smoke evidence contained a sensitive sentinel",
            )
            .with_diagnostic("sentinel", sentinel));
        }
    }
    Ok(())
}

fn escape_sqlite_string(value: &str) -> String {
    value.replace('\'', "''")
}

fn storage_io_error<E>(code: &'static str, message: &'static str) -> impl FnOnce(E) -> VibexError
where
    E: std::fmt::Display,
{
    move |err| VibexError::storage(code, message).with_diagnostic("error", err.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use vibex_core::{
        AcpAdapterId, AgentId, AgentSession, AgentSessionSafety, AgentSessionState,
        AgentUsageCounterOrigin, AgentUsageCounterScope, AgentUsageExecutionContext,
        AgentUsageObservation, AgentUsageObservationSource, AgentUsageStreamAttribution,
        AgentUsageTokenValues, BindingState, NativeStateHomeId, ProviderProfileId, RuntimeBinding,
        RuntimeBindingId, SessionRuntimeConfigState, TransportKind, UsageExecutionId,
        VibexSessionId, WorkspaceMode,
    };
    use vibex_db::{
        AgentUsageRepository, DbConnection, RuntimeBindingRepository, SessionRepository,
        WorkspaceRepository,
    };

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn classifies_migration_compatibility() {
        assert_eq!(
            classify_migration_compatibility(CURRENT_SCHEMA_VERSION),
            MigrationCompatibility::Ready
        );
        assert_eq!(
            classify_migration_compatibility(CURRENT_SCHEMA_VERSION - 1),
            MigrationCompatibility::MigrationRequired
        );
        assert_eq!(
            classify_migration_compatibility(CURRENT_SCHEMA_VERSION + 1),
            MigrationCompatibility::UnsupportedNewerSchema
        );
        assert_eq!(
            classify_migration_compatibility(0),
            MigrationCompatibility::Invalid
        );
    }

    #[test]
    fn manifest_records_required_exclusions() {
        let root = test_root("manifest-exclusions");
        let created = seeded_backup(&root);
        let json = serde_json::to_string(&created.manifest).unwrap();

        assert!(json.contains("device_private_keys"));
        assert!(json.contains("auth_tokens"));
        assert!(json.contains("relay_pairing_secrets"));
        assert!(!json.contains("super-secret"));
        validate_manifest(&created.manifest).unwrap();
    }

    #[test]
    fn inspect_rejects_unsafe_artifact_paths() {
        let root = test_root("unsafe-artifact");
        let created = seeded_backup(&root);
        let mut manifest = created.manifest;
        manifest.artifacts[0].path = "../vibex.db".to_string();
        write_manifest(&root.join("backup").join(MANIFEST_FILE_NAME), &manifest).unwrap();

        let err = inspect_backup(&root.join("backup")).unwrap_err();
        assert_eq!(err.code, "backup_artifact_path_unsafe");
    }

    #[test]
    fn inspect_rejects_manifest_database_schema_mismatch() {
        let root = test_root("schema-mismatch");
        let created = seeded_backup(&root);
        let mut manifest = created.manifest;
        manifest.source_database_schema_version = CURRENT_SCHEMA_VERSION - 1;
        manifest.migration_compatibility =
            classify_migration_compatibility(manifest.source_database_schema_version);
        write_manifest(&root.join("backup").join(MANIFEST_FILE_NAME), &manifest).unwrap();

        let err = inspect_backup(&root.join("backup")).unwrap_err();
        assert_eq!(err.code, "backup_database_schema_mismatch");
    }

    #[test]
    fn restore_rejects_newer_schema_without_target_mutation() {
        let root = test_root("newer-schema");
        let created = seeded_backup(&root);
        let artifact_path = created.database_artifact_path;
        insert_schema_version(&artifact_path, CURRENT_SCHEMA_VERSION + 1);

        let mut manifest = created.manifest;
        manifest.source_database_schema_version = CURRENT_SCHEMA_VERSION + 1;
        manifest.migration_compatibility = MigrationCompatibility::UnsupportedNewerSchema;
        manifest.artifacts[0].size_bytes = file_size(&artifact_path).unwrap();
        manifest.artifacts[0].sha256 = sha256_file(&artifact_path).unwrap();
        write_manifest(&root.join("backup").join(MANIFEST_FILE_NAME), &manifest).unwrap();

        let target = root.join("target.db");
        let err = restore_backup(BackupRestoreRequest {
            backup_dir: root.join("backup"),
            target_db_path: target.clone(),
        })
        .unwrap_err();

        assert_eq!(err.code, "backup_restore_newer_schema_unsupported");
        assert!(!database_family_exists(&target));
    }

    #[test]
    fn restore_rejects_existing_target() {
        let root = test_root("existing-target");
        seeded_backup(&root);
        let target = root.join("target.db");
        fs::write(&target, b"existing").unwrap();

        let err = restore_backup(BackupRestoreRequest {
            backup_dir: root.join("backup"),
            target_db_path: target,
        })
        .unwrap_err();
        assert_eq!(err.code, "backup_restore_target_exists");
    }

    #[test]
    fn backup_restore_round_trips_disposable_database() {
        let root = test_root("roundtrip");
        let source = root.join("source.db");
        let backup = root.join("backup");
        let target = root.join("target.db");
        let source_smoke = run_smoke(&source).unwrap();
        let (usage_execution_id, expected_total_tokens) = seed_usage_fact(&source, &root);

        create_backup(BackupCreateRequest {
            source_db_path: source,
            backup_dir: backup.clone(),
        })
        .unwrap();
        let inspected = inspect_backup(&backup).unwrap();
        let restored = restore_backup(BackupRestoreRequest {
            backup_dir: backup,
            target_db_path: target.clone(),
        })
        .unwrap();

        assert_eq!(
            inspected.migration_compatibility,
            MigrationCompatibility::Ready
        );
        assert_eq!(restored.restored_schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(
            read_foundation_marker(&target).unwrap(),
            source_smoke.marker
        );
        let restored_connection = open_database(&target).unwrap();
        let restored_fact =
            AgentUsageRepository::get_fact(&restored_connection, &usage_execution_id)
                .unwrap()
                .unwrap();
        assert_eq!(
            restored_fact.delta.total_tokens,
            Some(expected_total_tokens)
        );
        let checkpoint_count: i64 = restored_connection
            .query_row(
                "SELECT COUNT(*) FROM agent_usage_checkpoints WHERE last_usage_execution_id = ?1",
                [usage_execution_id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(checkpoint_count, 1);
    }

    #[test]
    fn cross_version_older_build_backup_inspects_and_restores_with_migration() {
        let root = test_root("cross-version-older-build");
        let source = root.join("source.db");
        let backup = root.join("backup");
        let target = root.join("target.db");
        let source_smoke = run_smoke(&source).unwrap();
        let older_schema = rewind_schema_version_by_one(&source);

        let created = create_backup(BackupCreateRequest {
            source_db_path: source,
            backup_dir: backup.clone(),
        })
        .unwrap();

        // Simulate a manifest written by an older Vibex build whose
        // CURRENT_SCHEMA_VERSION was `older_schema` and therefore recorded
        // `Ready` at creation time.
        let mut manifest = created.manifest;
        manifest.source_database_schema_version = older_schema;
        manifest.expected_database_schema_version = older_schema;
        manifest.migration_compatibility = MigrationCompatibility::Ready;
        write_manifest(&backup.join(MANIFEST_FILE_NAME), &manifest).unwrap();

        let inspected = inspect_backup(&backup).unwrap();
        assert_eq!(inspected.database_schema_version, older_schema);
        assert_eq!(
            inspected.manifest.expected_database_schema_version,
            older_schema
        );
        assert_eq!(
            inspected.manifest.migration_compatibility,
            MigrationCompatibility::Ready
        );
        assert_eq!(
            inspected.migration_compatibility,
            MigrationCompatibility::MigrationRequired
        );

        let restored = restore_backup(BackupRestoreRequest {
            backup_dir: backup,
            target_db_path: target.clone(),
        })
        .unwrap();
        assert_eq!(restored.source_schema_version, older_schema);
        assert_eq!(restored.restored_schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(
            restored.migration_compatibility,
            MigrationCompatibility::MigrationRequired
        );
        assert_eq!(restored.status, BackupRestoreStatus::RestoredMigrated);
        assert_eq!(
            read_foundation_marker(&target).unwrap(),
            source_smoke.marker
        );
        assert_eq!(
            read_database_schema_version(&target).unwrap(),
            CURRENT_SCHEMA_VERSION
        );
        assert_eq!(
            read_database_schema_version(&created.database_artifact_path).unwrap(),
            older_schema
        );
    }

    #[test]
    fn create_backup_preserves_older_source_schema_without_migrating_source_db() {
        let root = test_root("preserve-source-schema");
        let source = root.join("source.db");
        let backup = root.join("backup");
        let target = root.join("target.db");
        run_smoke(&source).unwrap();
        let older_schema = rewind_schema_version_by_one(&source);

        // Write an update through an active WAL connection so we also verify
        // WAL checkpointing + VACUUM INTO without running schema migrations.
        let updated_marker = "pre-upgrade-wal-marker";
        {
            let conn = open_database(&source).unwrap();
            conn.execute(
                "UPDATE foundation_smoke SET marker = ?1 WHERE id = 1",
                [updated_marker],
            )
            .unwrap();
        }

        let created = create_backup(BackupCreateRequest {
            source_db_path: source.clone(),
            backup_dir: backup.clone(),
        })
        .unwrap();

        assert_eq!(
            created.manifest.source_database_schema_version,
            older_schema
        );
        assert_eq!(
            created.manifest.expected_database_schema_version,
            CURRENT_SCHEMA_VERSION
        );
        assert_eq!(
            created.manifest.migration_compatibility,
            MigrationCompatibility::MigrationRequired
        );
        assert_eq!(
            read_database_schema_version(&created.database_artifact_path).unwrap(),
            older_schema
        );

        // Source DB must remain untouched at its original older schema version.
        let source_conn =
            Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(current_schema_version(&source_conn).unwrap(), older_schema);
        let newer_migration_rows: i64 = source_conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version > ?1",
                [older_schema],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(newer_migration_rows, 0);
        drop(source_conn);

        // The resulting backup should inspect as MigrationRequired and restore
        // cleanly with automatic migration on the target DB only.
        let inspected = inspect_backup(&backup).unwrap();
        assert_eq!(inspected.database_schema_version, older_schema);
        assert_eq!(
            inspected.migration_compatibility,
            MigrationCompatibility::MigrationRequired
        );

        let restored = restore_backup(BackupRestoreRequest {
            backup_dir: backup,
            target_db_path: target.clone(),
        })
        .unwrap();
        assert_eq!(restored.source_schema_version, older_schema);
        assert_eq!(restored.restored_schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(restored.status, BackupRestoreStatus::RestoredMigrated);
        assert_eq!(read_foundation_marker(&target).unwrap(), updated_marker);

        // Source DB is still untouched after restore.
        let source_conn_after =
            Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(
            current_schema_version(&source_conn_after).unwrap(),
            older_schema
        );
    }

    #[test]
    fn restore_rejects_newer_build_backup_without_target_mutation() {
        let root = test_root("newer-build-backup");
        let created = seeded_backup(&root);
        let artifact_path = created.database_artifact_path;
        let newer_schema = CURRENT_SCHEMA_VERSION + 1;
        insert_schema_version(&artifact_path, newer_schema);

        // Simulate a backup created on a newer Vibex build where both source
        // and expected schema versions were `newer_schema` (classified `Ready`
        // by that newer build).
        let mut manifest = created.manifest;
        manifest.source_database_schema_version = newer_schema;
        manifest.expected_database_schema_version = newer_schema;
        manifest.migration_compatibility = MigrationCompatibility::Ready;
        manifest.artifacts[0].size_bytes = file_size(&artifact_path).unwrap();
        manifest.artifacts[0].sha256 = sha256_file(&artifact_path).unwrap();
        write_manifest(&root.join("backup").join(MANIFEST_FILE_NAME), &manifest).unwrap();

        let inspected = inspect_backup(&root.join("backup")).unwrap();
        assert_eq!(inspected.database_schema_version, newer_schema);
        assert_eq!(
            inspected.migration_compatibility,
            MigrationCompatibility::UnsupportedNewerSchema
        );

        let target = root.join("target.db");
        let err = restore_backup(BackupRestoreRequest {
            backup_dir: root.join("backup"),
            target_db_path: target.clone(),
        })
        .unwrap_err();
        assert_eq!(err.code, "backup_restore_newer_schema_unsupported");
        assert!(!database_family_exists(&target));
    }

    #[test]
    fn validate_manifest_checks_schema_bounds_and_self_consistency() {
        let root = test_root("manifest-schema-validation");
        let created = seeded_backup(&root);

        let mut zero_expected = created.manifest.clone();
        zero_expected.expected_database_schema_version = 0;
        let err = validate_manifest(&zero_expected).unwrap_err();
        assert_eq!(err.code, "backup_manifest_expected_schema_invalid");

        let mut zero_source = created.manifest.clone();
        zero_source.source_database_schema_version = 0;
        let err = validate_manifest(&zero_source).unwrap_err();
        assert_eq!(err.code, "backup_manifest_source_schema_invalid");

        let mut inconsistent = created.manifest;
        inconsistent.source_database_schema_version = CURRENT_SCHEMA_VERSION - 1;
        inconsistent.expected_database_schema_version = CURRENT_SCHEMA_VERSION - 1;
        inconsistent.migration_compatibility = MigrationCompatibility::MigrationRequired;
        let err = validate_manifest(&inconsistent).unwrap_err();
        assert_eq!(err.code, "backup_manifest_compatibility_mismatch");
    }

    #[test]
    fn create_backup_rejects_uninitialized_source_database_without_mutation() {
        let root = test_root("uninitialized-source");

        // Case 1: SQLite database without a `schema_migrations` table.
        let no_table_source = root.join("no-table.db");
        {
            let conn = DbConnection::open(&no_table_source).unwrap();
            conn.execute_batch("CREATE TABLE unrelated (id INTEGER PRIMARY KEY);")
                .unwrap();
        }
        let no_table_backup = root.join("backup-no-table");
        let err = create_backup(BackupCreateRequest {
            source_db_path: no_table_source.clone(),
            backup_dir: no_table_backup.clone(),
        })
        .unwrap_err();
        assert_eq!(err.code, "backup_source_database_uninitialized");
        assert!(!no_table_backup.exists());
        {
            let conn =
                Connection::open_with_flags(&no_table_source, OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .unwrap();
            let table_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(table_count, 0);
        }

        // Case 2: SQLite database with an empty `schema_migrations` table (version 0).
        let empty_table_source = root.join("empty-migrations.db");
        {
            let conn = DbConnection::open(&empty_table_source).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at_ms INTEGER NOT NULL);",
            )
            .unwrap();
        }
        let empty_table_backup = root.join("backup-empty-migrations");
        let err = create_backup(BackupCreateRequest {
            source_db_path: empty_table_source.clone(),
            backup_dir: empty_table_backup.clone(),
        })
        .unwrap_err();
        assert_eq!(err.code, "backup_source_database_uninitialized");
        assert!(!empty_table_backup.exists());
        {
            let conn =
                Connection::open_with_flags(&empty_table_source, OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .unwrap();
            assert_eq!(current_schema_version(&conn).unwrap(), 0);
        }
    }

    fn seed_usage_fact(source: &Path, root: &Path) -> (UsageExecutionId, u64) {
        let connection = open_database(source).unwrap();
        let workspace_root = root.join("usage-workspace");
        fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) = WorkspaceRepository::ensure(
            &connection,
            &workspace_root,
            WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "Backup usage".to_string(),
            project_id: project.id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("opencode").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            last_message_at_ms: 1_000,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&connection, &session).unwrap();
        let migration_applied_at_ms = connection
            .query_row(
                "SELECT applied_at_ms FROM schema_migrations WHERE version = 31",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        let binding_created_at_ms = migration_applied_at_ms.saturating_add(1);
        let binding_id = RuntimeBindingId::new();
        let provider_profile_id = ProviderProfileId::new();
        RuntimeBindingRepository::insert(
            &connection,
            &RuntimeBinding {
                binding_id: binding_id.clone(),
                session_id: session.id.clone(),
                agent_id: session.agent_id.clone(),
                transport_kind: TransportKind::Acp,
                auth_source: vibex_core::RuntimeAuthSource::provider_profile(
                    provider_profile_id.clone(),
                ),
                auth_source_revision: 1,
                adapter_id: AcpAdapterId::parse("usage-test-adapter").unwrap(),
                adapter_version: "1.0.0".to_string(),
                adapter_compatibility_identity: "usage-test-compatibility".to_string(),
                native_session_id: None,
                native_state_home_id: NativeStateHomeId::new(),
                provider_resume_identity: None,
                process_spawn_fingerprint: "usage-test-fingerprint".to_string(),
                session_runtime_config_state: SessionRuntimeConfigState::default(),
                capability_snapshot: None,
                restore_compatibility_key: None,
                last_context_sequence: 0,
                last_summary_sequence: 0,
                context_bridge_version: 0,
                activation_generation: 1,
                binding_state: BindingState::Current,
                created_by_switch_id: None,
                created_at_ms: binding_created_at_ms,
                updated_at_ms: binding_created_at_ms,
            },
        )
        .unwrap();

        let usage_execution_id = UsageExecutionId::new();
        RuntimeBindingRepository::claim_usage_zero_baseline(
            &connection,
            &binding_id,
            1,
            &usage_execution_id,
        )
        .unwrap();
        let execution = AgentUsageExecutionContext {
            usage_execution_id: usage_execution_id.clone(),
            message_submission_id: None,
            project_id: project.id,
            workspace_id: workspace.id,
            stream: AgentUsageStreamAttribution {
                session_id: session.id,
                binding_id,
                activation_generation: 1,
                agent_id: session.agent_id,
                auth_source: vibex_core::RuntimeAuthSource::provider_profile(provider_profile_id),
                auth_source_revision: 1,
                model_id: Some("backup-test-model".to_string()),
            },
        }
        .dispatched_at(binding_created_at_ms.saturating_add(1));
        let expected_total_tokens = 1_234;
        let mut mutable_connection = connection;
        AgentUsageRepository::apply_observation(
            &mut mutable_connection,
            &AgentUsageObservation {
                stream: execution.stream.clone(),
                execution: Some(execution),
                counter_origin: AgentUsageCounterOrigin::KnownZero,
                counter_scope: AgentUsageCounterScope::Session,
                observation_sequence: 1,
                cumulative: AgentUsageTokenValues {
                    input_tokens: Some(800),
                    output_tokens: Some(434),
                    cached_read_tokens: Some(200),
                    total_tokens: Some(expected_total_tokens),
                    ..AgentUsageTokenValues::default()
                },
                context_window_used_tokens: Some(1_100),
                context_window_size_tokens: Some(200_000),
                source: AgentUsageObservationSource::PromptResponse,
                observed_at_ms: binding_created_at_ms.saturating_add(2),
            },
        )
        .unwrap();
        (usage_execution_id, expected_total_tokens)
    }

    fn seeded_backup(root: &Path) -> BackupCreateResult {
        fs::create_dir_all(root).unwrap();
        let source = root.join("source.db");
        run_smoke(&source).unwrap();
        create_backup(BackupCreateRequest {
            source_db_path: source,
            backup_dir: root.join("backup"),
        })
        .unwrap()
    }

    fn insert_schema_version(path: &Path, version: i64) {
        let conn = DbConnection::open(path).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
            (version, "future_schema", unix_timestamp_ms()),
        )
        .unwrap();
    }

    fn rewind_schema_version_by_one(path: &Path) -> i64 {
        let older_version = CURRENT_SCHEMA_VERSION - 1;
        let conn = DbConnection::open(path).unwrap();
        conn.execute(
            "DELETE FROM schema_migrations WHERE version > ?1",
            [older_version],
        )
        .unwrap();
        assert_eq!(current_schema_version(&conn).unwrap(), older_version);
        older_version
    }

    struct TestRoot {
        path: PathBuf,
    }

    impl TestRoot {
        fn new(name: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "vibex-backup-test-{name}-{}-{nanos}-{}",
                std::process::id(),
                NEXT_TEST_ID.fetch_add(1, Ordering::SeqCst)
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl std::ops::Deref for TestRoot {
        type Target = Path;

        fn deref(&self) -> &Self::Target {
            &self.path
        }
    }

    impl AsRef<Path> for TestRoot {
        fn as_ref(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn test_root(name: &str) -> TestRoot {
        TestRoot::new(name)
    }

    #[test]
    fn create_backup_restricts_unix_permissions_and_leaves_no_temp_files() {
        let root = test_root("unix-permissions");
        let source = root.join("source.db");
        let backup_dir = root.join("backup");
        run_smoke(&source).unwrap();

        // Pre-create backup_dir with permissive permissions to verify create_backup tightens it.
        fs::create_dir_all(&backup_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&backup_dir, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let created = create_backup(BackupCreateRequest {
            source_db_path: source,
            backup_dir: backup_dir.clone(),
        })
        .unwrap();
        let data_dir = backup_dir.join("data");
        let manifest_path = backup_dir.join(MANIFEST_FILE_NAME);
        assert!(data_dir.is_dir());
        assert!(created.database_artifact_path.is_file());
        assert!(manifest_path.is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&backup_dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&data_dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&created.database_artifact_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&manifest_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let has_tmp_files = fs::read_dir(&backup_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains(".tmp."));
        assert!(
            !has_tmp_files,
            "create_backup must leave zero .tmp. files behind"
        );
    }

    #[test]
    fn write_manifest_writes_atomically_with_private_permissions_and_cleans_up_on_error() {
        let root = test_root("atomic-manifest");
        let created = seeded_backup(&root);
        let manifest_dir = root.join("atomic-dir");
        fs::create_dir_all(&manifest_dir).unwrap();
        let manifest_path = manifest_dir.join(MANIFEST_FILE_NAME);

        // Initial atomic write.
        write_manifest(&manifest_path, &created.manifest).unwrap();
        assert_eq!(read_manifest(&manifest_path).unwrap(), created.manifest);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&manifest_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // Atomic overwrite of existing manifest.
        let mut updated = created.manifest.clone();
        updated.notes.push("updated-atomically".to_string());
        write_manifest(&manifest_path, &updated).unwrap();
        assert_eq!(read_manifest(&manifest_path).unwrap(), updated);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&manifest_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let has_tmp_after_success = fs::read_dir(&manifest_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains(".tmp."));
        assert!(
            !has_tmp_after_success,
            "successful write_manifest must leave zero .tmp. files behind"
        );

        // Rename failure (target path is an existing directory) must clean up its sibling temp file.
        let dir_target = manifest_dir.join("existing-dir");
        fs::create_dir_all(&dir_target).unwrap();
        let err = write_manifest(&dir_target, &updated).unwrap_err();
        assert_eq!(err.code, "backup_manifest_write_failed");

        let has_tmp_after_error = fs::read_dir(&manifest_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains(".tmp."));
        assert!(
            !has_tmp_after_error,
            "failed write_manifest must clean up its unique .tmp. file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn inspect_backup_rejects_symlinks_in_dir_manifest_intermediate_and_artifact() {
        use std::os::unix::fs::symlink;

        let root = test_root("inspect-symlinks");
        let created = seeded_backup(&root);
        let real_backup = created.backup_dir;

        // 1. Symlinked backup_dir itself is rejected.
        let linked_backup = root.join("backup-link");
        symlink(&real_backup, &linked_backup).unwrap();
        let err = inspect_backup(&linked_backup).unwrap_err();
        assert_eq!(err.code, "backup_directory_unsafe");

        // 2. Symlinked manifest.json is rejected.
        let manifest_symlink_dir = root.join("backup-manifest-link");
        fs::create_dir_all(manifest_symlink_dir.join("data")).unwrap();
        fs::copy(
            &created.database_artifact_path,
            manifest_symlink_dir.join(DATABASE_ARTIFACT_PATH),
        )
        .unwrap();
        symlink(
            real_backup.join(MANIFEST_FILE_NAME),
            manifest_symlink_dir.join(MANIFEST_FILE_NAME),
        )
        .unwrap();
        let err = inspect_backup(&manifest_symlink_dir).unwrap_err();
        assert_eq!(err.code, "backup_manifest_read_failed");

        // 3. Symlinked intermediate `data` directory is rejected.
        let data_symlink_dir = root.join("backup-data-dir-link");
        fs::create_dir_all(&data_symlink_dir).unwrap();
        fs::copy(
            real_backup.join(MANIFEST_FILE_NAME),
            data_symlink_dir.join(MANIFEST_FILE_NAME),
        )
        .unwrap();
        symlink(real_backup.join("data"), data_symlink_dir.join("data")).unwrap();
        let err = inspect_backup(&data_symlink_dir).unwrap_err();
        assert_eq!(err.code, "backup_database_artifact_unsafe");

        // 4. Symlinked database artifact file is rejected.
        let artifact_symlink_dir = root.join("backup-artifact-link");
        fs::create_dir_all(artifact_symlink_dir.join("data")).unwrap();
        fs::copy(
            real_backup.join(MANIFEST_FILE_NAME),
            artifact_symlink_dir.join(MANIFEST_FILE_NAME),
        )
        .unwrap();
        symlink(
            &created.database_artifact_path,
            artifact_symlink_dir.join(DATABASE_ARTIFACT_PATH),
        )
        .unwrap();
        let err = inspect_backup(&artifact_symlink_dir).unwrap_err();
        assert_eq!(err.code, "backup_database_artifact_unsafe");
    }

    #[test]
    fn inspect_backup_rejects_oversized_manifest() {
        let root = test_root("oversized-manifest");
        let backup_dir = root.join("backup");
        fs::create_dir_all(&backup_dir).unwrap();
        let manifest_path = backup_dir.join(MANIFEST_FILE_NAME);
        {
            let f = File::create(&manifest_path).unwrap();
            f.set_len(MAX_MANIFEST_BYTES + 1).unwrap();
        }
        let err = inspect_backup(&backup_dir).unwrap_err();
        assert_eq!(err.code, "backup_manifest_read_failed");
    }

    #[cfg(unix)]
    #[test]
    fn restore_backup_creates_private_parent_and_0600_target_without_tightening_ancestors() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let root = test_root("restore-perms");
        let created = seeded_backup(&root);

        let ancestor = root.join("existing-ancestor");
        fs::create_dir_all(&ancestor).unwrap();
        fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o755)).unwrap();

        let created_parent = ancestor.join("fresh-nested");
        let target = created_parent.join("restored.db");
        restore_backup(BackupRestoreRequest {
            backup_dir: created.backup_dir.clone(),
            target_db_path: target.clone(),
        })
        .unwrap();

        assert_eq!(
            fs::metadata(&ancestor).unwrap().permissions().mode() & 0o777,
            0o755,
            "pre-existing ancestor directory permissions must not be tightened"
        );
        assert_eq!(
            fs::metadata(&created_parent).unwrap().permissions().mode() & 0o777,
            0o700,
            "newly created restore parent directory must be 0700"
        );
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600,
            "restored database file must be 0600"
        );

        // Restoring onto a dangling symlink must be rejected as existing target.
        let dangling_target = created_parent.join("dangling.db");
        symlink(
            created_parent.join("nonexistent-victim.db"),
            &dangling_target,
        )
        .unwrap();
        let err = restore_backup(BackupRestoreRequest {
            backup_dir: created.backup_dir,
            target_db_path: dangling_target,
        })
        .unwrap_err();
        assert_eq!(err.code, "backup_restore_target_exists");
        assert!(!created_parent.join("nonexistent-victim.db").exists());
    }

    #[test]
    fn restore_backup_cleans_up_database_family_on_post_copy_verification_failure() {
        // Case 1: migration fails after open_database enables WAL (producing -wal/-shm).
        let root_mig = test_root("restore-rollback-migration");
        let created_mig = seeded_backup(&root_mig);
        let artifact_mig = created_mig.database_artifact_path.clone();
        let older_schema = rewind_schema_version_by_one(&artifact_mig);
        {
            let conn = DbConnection::open(&artifact_mig).unwrap();
            conn.execute_batch(
                "CREATE TRIGGER fail_restore_migration BEFORE INSERT ON schema_migrations \
                 BEGIN SELECT RAISE(ABORT, 'simulated restore migration failure'); END;",
            )
            .unwrap();
        }
        let mut manifest_mig = created_mig.manifest;
        manifest_mig.source_database_schema_version = older_schema;
        manifest_mig.expected_database_schema_version = CURRENT_SCHEMA_VERSION;
        manifest_mig.migration_compatibility = MigrationCompatibility::MigrationRequired;
        manifest_mig.artifacts[0].size_bytes = file_size(&artifact_mig).unwrap();
        manifest_mig.artifacts[0].sha256 = sha256_file(&artifact_mig).unwrap();
        write_manifest(
            &created_mig.backup_dir.join(MANIFEST_FILE_NAME),
            &manifest_mig,
        )
        .unwrap();

        let target_mig = root_mig.join("failed-migration.db");
        let err = restore_backup(BackupRestoreRequest {
            backup_dir: created_mig.backup_dir,
            target_db_path: target_mig.clone(),
        })
        .unwrap_err();
        assert_eq!(err.code, "migration_record_failed");
        assert!(
            !database_family_exists(&target_mig),
            "target db and any -wal/-shm files must be removed after migration failure"
        );

        // Case 2: schema verification fails after migration completes without reaching CURRENT_SCHEMA_VERSION.
        let root_schema = test_root("restore-rollback-schema");
        let created_schema = seeded_backup(&root_schema);
        let artifact_schema = created_schema.database_artifact_path.clone();
        let older_schema_2 = rewind_schema_version_by_one(&artifact_schema);
        {
            let conn = DbConnection::open(&artifact_schema).unwrap();
            conn.execute_batch(&format!(
                "CREATE TRIGGER drop_current_version AFTER INSERT ON schema_migrations \
                 WHEN NEW.version = {CURRENT_SCHEMA_VERSION} \
                 BEGIN DELETE FROM schema_migrations WHERE version = NEW.version; END;"
            ))
            .unwrap();
        }
        let mut manifest_schema = created_schema.manifest;
        manifest_schema.source_database_schema_version = older_schema_2;
        manifest_schema.expected_database_schema_version = CURRENT_SCHEMA_VERSION;
        manifest_schema.migration_compatibility = MigrationCompatibility::MigrationRequired;
        manifest_schema.artifacts[0].size_bytes = file_size(&artifact_schema).unwrap();
        manifest_schema.artifacts[0].sha256 = sha256_file(&artifact_schema).unwrap();
        write_manifest(
            &created_schema.backup_dir.join(MANIFEST_FILE_NAME),
            &manifest_schema,
        )
        .unwrap();

        let target_schema = root_schema.join("failed-schema.db");
        let err = restore_backup(BackupRestoreRequest {
            backup_dir: created_schema.backup_dir,
            target_db_path: target_schema.clone(),
        })
        .unwrap_err();
        assert_eq!(err.code, "backup_restore_schema_verification_failed");
        assert!(
            !database_family_exists(&target_schema),
            "target db and any -wal/-shm files must be removed after schema verification failure"
        );
    }
}
