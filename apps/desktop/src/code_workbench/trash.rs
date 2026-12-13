//! Cross-platform move-to-trash helper for local workspace files.
//!
//! Keeps deleted workspace files recoverable via the OS Trash / Recycle Bin
//! instead of permanently unlinking them when the user performs a standard
//! delete in the File panel.

use std::path::Path;

pub fn move_path_to_trash(path: &Path) -> Result<(), String> {
    if !path.exists() && path.symlink_metadata().is_err() {
        return Err(format!("Path does not exist: {}", path.display()));
    }

    #[cfg(target_os = "linux")]
    {
        move_to_linux_xdg_trash(path)
    }

    #[cfg(target_os = "macos")]
    {
        move_to_macos_trash(path)
    }

    #[cfg(target_os = "windows")]
    {
        move_to_windows_recycle_bin(path)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = path;
        Err("Trash is not supported on this operating system".to_string())
    }
}

/// Resolve `path` to an absolute path without following a symlink at the final
/// component, so trashing a symlink removes the link itself instead of its target.
fn resolve_trash_target_path(path: &Path) -> std::path::PathBuf {
    if path
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            let abs_parent = parent
                .canonicalize()
                .unwrap_or_else(|_| parent.to_path_buf());
            return abs_parent.join(name);
        }
        return path.to_path_buf();
    }
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(target_os = "linux")]
fn move_to_linux_xdg_trash(path: &Path) -> Result<(), String> {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    // Prefer `gio trash` when installed since it handles cross-mount trash
    // directories cleanly per the FreeDesktop Trash specification.
    if let Ok(output) = Command::new("gio").arg("trash").arg(path).output()
        && output.status.success()
    {
        return Ok(());
    }

    let trash_root = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local").join("share"))
        })
        .ok_or_else(|| "Unable to determine user Trash directory".to_string())?
        .join("Trash");

    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    fs::create_dir_all(&files_dir).map_err(|error| format!("Failed to prepare Trash: {error}"))?;
    fs::create_dir_all(&info_dir)
        .map_err(|error| format!("Failed to prepare Trash metadata: {error}"))?;

    let abs_path = resolve_trash_target_path(path);
    let base_name = abs_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("item");

    let mut candidate_name = base_name.to_string();
    let mut counter = 1usize;
    while files_dir.join(&candidate_name).exists()
        || files_dir.join(&candidate_name).symlink_metadata().is_ok()
        || info_dir
            .join(format!("{candidate_name}.trashinfo"))
            .exists()
    {
        counter += 1;
        candidate_name = format!("{base_name}.{counter}");
    }

    let encoded_path = percent_encode_trash_path(&abs_path.to_string_lossy());
    let deletion_date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let trash_info = format!("[Trash Info]\nPath={encoded_path}\nDeletionDate={deletion_date}\n");
    let info_path = info_dir.join(format!("{candidate_name}.trashinfo"));
    fs::write(&info_path, trash_info)
        .map_err(|error| format!("Failed to write Trash metadata: {error}"))?;

    let target_path = files_dir.join(&candidate_name);
    if let Err(rename_error) = fs::rename(&abs_path, &target_path) {
        // Cross-device rename fallback: copy then remove original.
        if let Err(copy_error) = copy_recursive(&abs_path, &target_path) {
            let _ = fs::remove_file(&info_path);
            return Err(format!(
                "Failed to move to Trash ({rename_error}; copy fallback: {copy_error})"
            ));
        }
        let is_real_dir = fs::symlink_metadata(&abs_path)
            .map(|meta| meta.file_type().is_dir())
            .unwrap_or(false);
        let remove_result = if is_real_dir {
            fs::remove_dir_all(&abs_path)
        } else {
            fs::remove_file(&abs_path)
        };
        if let Err(remove_error) = remove_result {
            return Err(format!(
                "Copied to Trash but failed to remove original: {remove_error}"
            ));
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn percent_encode_trash_path(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            other => {
                encoded.push_str(&format!("%{other:02X}"));
            }
        }
    }
    encoded
}

#[cfg(target_os = "linux")]
fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::fs;
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        std::os::unix::fs::symlink(target, dst)?;
    } else if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        fs::copy(src, dst)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn move_to_macos_trash(path: &Path) -> Result<(), String> {
    use std::process::Command;

    let abs_path = resolve_trash_target_path(path);
    let escaped = abs_path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let script = format!("tell application \"Finder\" to delete POSIX file \"{escaped}\"");
    let output = Command::new("osascript")
        .args(["-e", &script])
        .output()
        .map_err(|error| format!("Failed to invoke Finder Trash: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| "Unable to determine macOS Trash directory".to_string())?;
    let trash_dir = std::path::PathBuf::from(home).join(".Trash");
    let base_name = abs_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("item");
    let mut candidate = trash_dir.join(base_name);
    let mut counter = 1usize;
    while candidate.exists() || candidate.symlink_metadata().is_ok() {
        counter += 1;
        candidate = trash_dir.join(format!("{base_name}.{counter}"));
    }
    std::fs::rename(&abs_path, &candidate)
        .map_err(|error| format!("Failed to move to ~/.Trash: {error}"))
}

/// Strip `\\?\` verbatim prefixes emitted by `Path::canonicalize` on Windows
/// and normalize separators to backslashes for Shell APIs (`SHFileOperationW`).
#[cfg(any(target_os = "windows", test))]
fn normalize_windows_shell_path(raw: &str) -> String {
    let stripped = if let Some(unc) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    };
    let normalized = stripped.replace('/', r"\");
    if normalized.len() > 3 {
        normalized.trim_end_matches('\\').to_string()
    } else {
        normalized
    }
}

#[cfg(target_os = "windows")]
fn move_to_windows_recycle_bin(path: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };

    let abs_path = resolve_trash_target_path(path);
    let shell_path = normalize_windows_shell_path(&abs_path.to_string_lossy());
    let wide: Vec<u16> = OsStr::new(&shell_path)
        .encode_wide()
        .chain([0u16, 0u16])
        .collect();
    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: wide.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    // SAFETY: `wide` outlives the synchronous `SHFileOperationW` call and is
    // double-NUL-terminated as required by `SHFILEOPSTRUCTW::pFrom`.
    let status = unsafe { SHFileOperationW(&mut op) };
    if status == 0 && op.fAnyOperationsAborted == 0 {
        Ok(())
    } else if op.fAnyOperationsAborted != 0 {
        Err("Move to Recycle Bin was aborted".to_string())
    } else {
        Err(format!(
            "Failed to move item to Recycle Bin (SHFileOperationW error {status})"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_windows_shell_path;

    #[test]
    fn normalize_windows_shell_path_strips_verbatim_prefixes() {
        assert_eq!(
            normalize_windows_shell_path(r"\\?\C:\Users\runner\AppData\Local\Temp\renamed.txt"),
            r"C:\Users\runner\AppData\Local\Temp\renamed.txt"
        );
        assert_eq!(
            normalize_windows_shell_path(r"\\?\UNC\server\share\dir\file.txt"),
            r"\\server\share\dir\file.txt"
        );
        assert_eq!(
            normalize_windows_shell_path("C:/Users/runner/dir/"),
            r"C:\Users\runner\dir"
        );
    }
}
