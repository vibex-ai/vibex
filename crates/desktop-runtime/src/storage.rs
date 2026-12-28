use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub use vibex_core::{StorageCleanupKind, StorageCleanupReport, StorageUsage};
use vibex_core::{VibexError, VibexResult};
use vibex_db::{
    AdapterDiagnosticsRepository, TerminalSessionRepository, apply_migrations, open_database,
};

use crate::DesktopRuntime;

pub fn storage_usage(home: &Path) -> VibexResult<StorageUsage> {
    if !home.is_absolute() || !home.is_dir() {
        return Err(VibexError::validation(
            "desktop_storage_home_invalid",
            "runtime home directory must be an existing absolute directory",
        ));
    }
    let mut usage = StorageUsage::default();
    collect_storage_usage(home, home, &mut usage).map_err(|error| {
        VibexError::storage(
            "desktop_storage_usage_failed",
            "failed to inspect desktop storage usage",
        )
        .with_diagnostic("errorKind", format!("{:?}", error.kind()))
    })?;
    Ok(usage)
}

fn collect_storage_usage(root: &Path, path: &Path, usage: &mut StorageUsage) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_storage_usage(root, &path, usage)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let bytes = entry.metadata()?.len();
        let relative = path.strip_prefix(root).unwrap_or(&path);
        let folded = relative
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        match storage_bucket(&folded) {
            StorageBucket::Database => {
                usage.database_bytes = usage.database_bytes.saturating_add(bytes)
            }
            StorageBucket::Attachment => {
                usage.attachment_bytes = usage.attachment_bytes.saturating_add(bytes)
            }
            StorageBucket::Diagnostic => {
                usage.diagnostic_bytes = usage.diagnostic_bytes.saturating_add(bytes)
            }
            StorageBucket::AgentInstallation => {
                usage.agent_installation_bytes =
                    usage.agent_installation_bytes.saturating_add(bytes)
            }
            StorageBucket::Terminal => {
                usage.terminal_bytes = usage.terminal_bytes.saturating_add(bytes)
            }
            StorageBucket::Session => {
                usage.session_bytes = usage.session_bytes.saturating_add(bytes)
            }
            StorageBucket::Other => usage.other_bytes = usage.other_bytes.saturating_add(bytes),
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageBucket {
    Database,
    Session,
    Terminal,
    Attachment,
    Diagnostic,
    AgentInstallation,
    Other,
}

pub fn storage_bucket(relative_path: &str) -> StorageBucket {
    if relative_path.ends_with("vibex.db")
        || relative_path.ends_with("vibex.db-wal")
        || relative_path.ends_with("vibex.db-shm")
    {
        StorageBucket::Database
    } else if relative_path == "acp-agents"
        || relative_path.starts_with("acp-agents/")
        || relative_path.starts_with("acp-agents\\")
    {
        StorageBucket::AgentInstallation
    } else if relative_path.contains("attachment") || relative_path.contains("upload") {
        StorageBucket::Attachment
    } else if relative_path.contains("diagnostic")
        || relative_path.contains("backup")
        || relative_path.contains("log")
    {
        StorageBucket::Diagnostic
    } else if relative_path.contains("terminal") || relative_path.contains("pty") {
        StorageBucket::Terminal
    } else if relative_path.contains("session") || relative_path.contains("transcript") {
        StorageBucket::Session
    } else {
        StorageBucket::Other
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileCleanupKind {
    SessionsAndAttachments,
    Diagnostics,
}

pub(crate) async fn clear_storage(
    runtime: &DesktopRuntime,
    kind: StorageCleanupKind,
) -> VibexResult<StorageCleanupReport> {
    match kind {
        StorageCleanupKind::SessionsAndAttachments => {
            let sessions = runtime.agent.manager.list_sessions(true).await?;
            let mut report = StorageCleanupReport::default();
            for session in sessions {
                runtime.agent.manager.delete_session(&session.id).await?;
                report.removed_records = report.removed_records.saturating_add(1);
            }
            let (removed_files, reclaimed_bytes) = clear_files(
                &runtime.config.home_dir,
                FileCleanupKind::SessionsAndAttachments,
            )?;
            report.removed_files = removed_files;
            report.reclaimed_bytes = reclaimed_bytes;
            vacuum_database(&runtime.config.database_path)?;
            Ok(report)
        }
        StorageCleanupKind::Terminals => {
            let _lifecycle = runtime.terminals.lock_lifecycle()?;
            let shutdown = runtime.terminals.manager.shutdown_all()?;
            if let Some(error) = shutdown.failures.into_iter().next() {
                return Err(error);
            }
            let mut connection = open_database(&runtime.config.database_path)?;
            apply_migrations(&mut connection)?;
            let removed_records = TerminalSessionRepository::delete_all(&connection)?;
            vacuum_connection(&connection)?;
            Ok(StorageCleanupReport {
                removed_records,
                ..StorageCleanupReport::default()
            })
        }
        StorageCleanupKind::Diagnostics => {
            let mut connection = open_database(&runtime.config.database_path)?;
            apply_migrations(&mut connection)?;
            let removed_records = AdapterDiagnosticsRepository::delete_all(&connection)?;
            let (removed_files, reclaimed_bytes) =
                clear_files(&runtime.config.home_dir, FileCleanupKind::Diagnostics)?;
            vacuum_connection(&connection)?;
            Ok(StorageCleanupReport {
                removed_records,
                removed_files,
                reclaimed_bytes,
            })
        }
    }
}

fn vacuum_database(path: &Path) -> VibexResult<()> {
    let connection = open_database(path)?;
    vacuum_connection(&connection)
}

fn vacuum_connection(connection: &rusqlite::Connection) -> VibexResult<()> {
    connection
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
        .map_err(|error| {
            VibexError::storage(
                "desktop_storage_vacuum_failed",
                "failed to compact local storage",
            )
            .with_diagnostic("errorKind", format!("{:?}", error))
        })
}

fn clear_files(home: &Path, kind: FileCleanupKind) -> VibexResult<(u64, u64)> {
    let mut paths = Vec::new();
    collect_cleanup_paths(home, kind, &mut paths).map_err(|error| {
        VibexError::storage(
            "desktop_storage_cleanup_scan_failed",
            "failed to inspect local storage for cleanup",
        )
        .with_diagnostic("errorKind", format!("{:?}", error.kind()))
    })?;

    let mut removed_files = 0u64;
    let mut reclaimed_bytes = 0u64;
    for path in paths {
        let (files, bytes) = remove_path(&path).map_err(|error| {
            VibexError::storage(
                "desktop_storage_cleanup_failed",
                "failed to clear local storage",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
        removed_files = removed_files.saturating_add(files);
        reclaimed_bytes = reclaimed_bytes.saturating_add(bytes);
    }
    Ok((removed_files, reclaimed_bytes))
}

fn collect_cleanup_paths(
    root: &Path,
    kind: FileCleanupKind,
    paths: &mut Vec<PathBuf>,
) -> io::Result<()> {
    // Cleanup owns a small, explicit set of top-level runtime directories. Do
    // not recursively match filenames in unrelated roots such as Relay or
    // provider state; those files may happen to contain a similar keyword.
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let relative = path.strip_prefix(root).unwrap_or(&path);
        if is_agent_installation_path(relative) {
            continue;
        }
        if file_type.is_dir() {
            if should_remove_directory(relative, kind) {
                paths.push(path);
            } else {
                continue;
            }
        } else if file_type.is_file() && should_remove_file(relative, kind) {
            paths.push(path);
        }
    }
    Ok(())
}

fn is_agent_installation_path(relative: &Path) -> bool {
    relative
        .components()
        .next()
        .is_some_and(|component| component.as_os_str() == "acp-agents")
}

fn should_remove_directory(relative: &Path, kind: FileCleanupKind) -> bool {
    let Some(name) = relative.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if relative.components().count() != 1 {
        return false;
    }
    match kind {
        FileCleanupKind::SessionsAndAttachments => matches!(
            name,
            "sessions" | "transcripts" | "clipboard-attachments" | "composer-edits"
        ),
        FileCleanupKind::Diagnostics => {
            name == "diagnostics" || name == "logs" || name.starts_with("backup-")
        }
    }
}

fn should_remove_file(relative: &Path, kind: FileCleanupKind) -> bool {
    if relative.components().count() != 1 {
        return false;
    }
    let Some(name) = relative.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let folded = name.to_ascii_lowercase();
    match kind {
        FileCleanupKind::SessionsAndAttachments => false,
        FileCleanupKind::Diagnostics => {
            folded == "diagnostics.json"
                || folded.starts_with("diagnostic-")
                || folded.starts_with("diagnostics-")
                || folded.ends_with(".log")
                || folded.contains(".log.")
        }
    }
}

fn remove_path(path: &Path) -> io::Result<(u64, u64)> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || metadata.is_file() {
        let bytes = metadata.len();
        fs::remove_file(path)?;
        return Ok((1, bytes));
    }
    if !metadata.is_dir() {
        return Ok((0, 0));
    }

    let mut files = 0u64;
    let mut bytes = 0u64;
    for entry in fs::read_dir(path)? {
        let (child_files, child_bytes) = remove_path(&entry?.path())?;
        files = files.saturating_add(child_files);
        bytes = bytes.saturating_add(child_bytes);
    }
    fs::remove_dir(path)?;
    Ok((files, bytes))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn cleanup_paths_skip_managed_agent_installations() {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("acp-agents/agents/codex")).unwrap();
        fs::write(
            root.path().join("acp-agents/agents/codex/session.log"),
            b"keep",
        )
        .unwrap();
        fs::create_dir_all(root.path().join("clipboard-attachments")).unwrap();
        fs::write(
            root.path().join("clipboard-attachments/image.png"),
            b"remove",
        )
        .unwrap();

        let (files, bytes) =
            clear_files(root.path(), FileCleanupKind::SessionsAndAttachments).unwrap();
        assert_eq!(files, 1);
        assert_eq!(bytes, 6);
        assert!(
            root.path()
                .join("acp-agents/agents/codex/session.log")
                .exists()
        );
        assert!(!root.path().join("clipboard-attachments").exists());
    }

    #[test]
    fn cleanup_paths_do_not_match_keywords_inside_unrelated_directories() {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("relay")).unwrap();
        fs::write(root.path().join("relay/session.log"), b"keep").unwrap();
        fs::write(root.path().join("relay/upload.bin"), b"keep").unwrap();

        let (files, bytes) =
            clear_files(root.path(), FileCleanupKind::SessionsAndAttachments).unwrap();
        assert_eq!(files, 0);
        assert_eq!(bytes, 0);
        assert!(root.path().join("relay/session.log").exists());
        assert!(root.path().join("relay/upload.bin").exists());
    }

    #[test]
    fn diagnostic_cleanup_removes_exports_and_backup_directories() {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("backup-latest")).unwrap();
        fs::write(root.path().join("backup-latest/state.json"), b"backup").unwrap();
        fs::write(root.path().join("diagnostics.json"), b"diagnostic").unwrap();
        fs::write(root.path().join("runtime.log"), b"log").unwrap();
        fs::write(root.path().join("keep.txt"), b"keep").unwrap();
        fs::write(root.path().join("catalog.json"), b"catalog").unwrap();
        // The developer FPS HUD records its samples into the diagnostics
        // directory, so the same cleanup owns them.
        fs::create_dir_all(root.path().join("diagnostics")).unwrap();
        fs::write(
            root.path().join("diagnostics/fps-monitor.jsonl"),
            b"samples",
        )
        .unwrap();

        let (files, bytes) = clear_files(root.path(), FileCleanupKind::Diagnostics).unwrap();
        assert_eq!(files, 4);
        assert_eq!(bytes, 26);
        assert!(!root.path().join("backup-latest").exists());
        assert!(!root.path().join("diagnostics.json").exists());
        assert!(!root.path().join("runtime.log").exists());
        assert!(!root.path().join("diagnostics").exists());
        assert!(root.path().join("keep.txt").exists());
        assert!(root.path().join("catalog.json").exists());
    }

    #[test]
    fn storage_usage_buckets_runtime_files_and_skips_symlinks() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("vibex.db"), vec![0u8; 100]).unwrap();
        fs::create_dir_all(root.path().join("acp-agents/codex")).unwrap();
        fs::write(root.path().join("acp-agents/codex/bin"), vec![0u8; 50]).unwrap();
        fs::create_dir_all(root.path().join("clipboard-attachments")).unwrap();
        fs::write(
            root.path().join("clipboard-attachments/a.png"),
            vec![0u8; 25],
        )
        .unwrap();
        fs::create_dir_all(root.path().join("diagnostics")).unwrap();
        fs::write(root.path().join("diagnostics/d.log"), vec![0u8; 10]).unwrap();
        fs::write(root.path().join("other.json"), vec![0u8; 7]).unwrap();

        #[cfg(unix)]
        {
            let _ = std::os::unix::fs::symlink(
                root.path().join("vibex.db"),
                root.path().join("vibex.db.link"),
            );
        }

        let usage = storage_usage(root.path()).unwrap();
        assert_eq!(usage.database_bytes, 100);
        assert_eq!(usage.agent_installation_bytes, 50);
        assert_eq!(usage.attachment_bytes, 25);
        assert_eq!(usage.diagnostic_bytes, 10);
        assert_eq!(usage.other_bytes, 7);
        assert_eq!(usage.total_bytes(), 192);
        assert_eq!(
            storage_bucket(r"acp-agents\codex\bin"),
            StorageBucket::AgentInstallation
        );
    }
}
