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

#[cfg(any(target_os = "linux", target_os = "macos", test))]
const MAX_TRASH_COLLISION_ATTEMPTS: usize = 10_000;

#[cfg(any(target_os = "linux", target_os = "macos"))]
const TRASH_HELPER_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(any(target_os = "linux", target_os = "macos", all(unix, test)))]
fn kill_and_reap_trash_helper_child(child: &mut std::process::Child) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(pgid) = libc::pid_t::try_from(child.id())
            && pgid > 1
        {
            // SAFETY: `child` was placed in its own process group (`pgid == child.id()`)
            // via `CommandExt::process_group(0)` and has not been reaped yet, so `-pgid`
            // targets only this helper process group and `pgid > 1` never signals our
            // own group (`0`) or all processes (`-1`).
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Run an external Unix Trash helper (`gio trash` or `osascript`) in its own
/// process group with all stdio detached and a hard timeout so a stalled D-Bus,
/// `gvfsd-trash`, or Finder modal can never hang the desktop worker. Returns
/// `true` only when the helper spawns and exits successfully within `timeout`.
#[cfg(any(target_os = "linux", target_os = "macos", all(unix, test)))]
fn run_bounded_trash_helper_command(
    mut cmd: std::process::Command,
    timeout: std::time::Duration,
) -> bool {
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);

    let Ok(mut child) = cmd.spawn() else {
        return false;
    };

    let deadline = Instant::now() + timeout;
    let mut poll_delay = Duration::from_millis(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    kill_and_reap_trash_helper_child(&mut child);
                    return false;
                }
                let sleep_for = poll_delay.min(deadline.saturating_duration_since(now));
                std::thread::sleep(sleep_for);
                poll_delay = (poll_delay * 2).min(Duration::from_millis(20));
            }
            Err(_) => {
                kill_and_reap_trash_helper_child(&mut child);
                return false;
            }
        }
    }
}

/// Strip AppImage mount-local entries from GLib/GIO module variables (which
/// `sanitize_inherited_appimage_environment` does not cover) and clean up
/// AppImage-only environments when `APPIMAGE` is exported without an absolute
/// `APPDIR`.
#[cfg(any(target_os = "linux", test))]
fn sanitize_linux_gio_extra_appimage_environment(
    cmd: &mut std::process::Command,
    inherited_value: impl Fn(&str) -> Option<std::ffi::OsString>,
) {
    let app_dir = inherited_value("APPDIR")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_absolute());
    if let Some(ref app_dir) = app_dir {
        #[cfg(target_os = "linux")]
        for key in ["GIO_MODULE_DIR", "GIO_EXTRA_MODULES"] {
            let Some(value) = inherited_value(key) else {
                continue;
            };
            let Some(retained) =
                vibex_core::process_environment::retain_host_paths(&value, app_dir)
            else {
                continue;
            };
            if retained.is_empty() {
                cmd.env_remove(key);
            } else {
                cmd.env(key, retained);
            }
        }

        #[cfg(not(target_os = "linux"))]
        {
            let _ = app_dir;
            for key in [
                "APPDIR",
                "APPIMAGE",
                "ARGV0",
                "OWD",
                "LD_LIBRARY_PATH",
                "GIO_MODULE_DIR",
                "GIO_EXTRA_MODULES",
            ] {
                cmd.env_remove(key);
            }
        }
    } else if inherited_value("APPIMAGE").is_some() {
        for key in [
            "APPDIR",
            "APPIMAGE",
            "ARGV0",
            "OWD",
            "LD_LIBRARY_PATH",
            "GIO_MODULE_DIR",
            "GIO_EXTRA_MODULES",
        ] {
            cmd.env_remove(key);
        }
    }
}

/// Build an option-safe, AppImage-sanitized `gio trash -- <path>` command so
/// filenames starting with `-` (such as `--empty` or `-f`) can never be parsed
/// as `gio` flags and host `/usr/bin/gio` never loads AppImage GLib/GIO libs.
#[cfg(any(target_os = "linux", test))]
fn build_linux_gio_trash_command(abs_path: &Path) -> std::process::Command {
    use std::process::{Command, Stdio};

    let mut cmd = Command::new("gio");
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut cmd);
    sanitize_linux_gio_extra_appimage_environment(&mut cmd, |key| std::env::var_os(key));
    cmd.stdin(Stdio::null()).args(["trash", "--"]).arg(abs_path);
    cmd
}

#[cfg(target_os = "linux")]
fn move_to_linux_xdg_trash(path: &Path) -> Result<(), String> {
    use std::path::PathBuf;

    let abs_path = resolve_trash_target_path(path);

    // Prefer `gio trash` when installed since it handles cross-mount trash
    // directories cleanly per the FreeDesktop Trash specification, bounded so a
    // stalled `gvfsd-trash` / D-Bus call falls back promptly.
    if run_bounded_trash_helper_command(
        build_linux_gio_trash_command(&abs_path),
        TRASH_HELPER_COMMAND_TIMEOUT,
    ) {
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

    move_to_xdg_trash_dir(&abs_path, &trash_root)
}

#[cfg(target_os = "linux")]
fn move_to_xdg_trash_dir(path: &Path, trash_root: &Path) -> Result<(), String> {
    use std::fs::{self, OpenOptions};
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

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

    let encoded_path = percent_encode_trash_path(&abs_path.to_string_lossy());
    let deletion_date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let trash_info = format!("[Trash Info]\nPath={encoded_path}\nDeletionDate={deletion_date}\n");

    let mut reserved = None;
    for counter in 1usize..=MAX_TRASH_COLLISION_ATTEMPTS {
        let candidate_name = if counter == 1 {
            base_name.to_string()
        } else {
            format!("{base_name}.{counter}")
        };
        let target_path = files_dir.join(&candidate_name);
        if target_path.symlink_metadata().is_ok() {
            continue;
        }

        let info_path = info_dir.join(format!("{candidate_name}.trashinfo"));
        let mut info_file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&info_path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("Failed to write Trash metadata: {error}")),
        };

        if let Err(error) = info_file
            .write_all(trash_info.as_bytes())
            .and_then(|()| info_file.flush())
        {
            drop(info_file);
            let _ = fs::remove_file(&info_path);
            return Err(format!("Failed to write Trash metadata: {error}"));
        }
        drop(info_file);

        // Re-check `target_path` after acquiring the `.trashinfo` reservation so
        // `fs::rename` can never silently overwrite an orphan entry in `files/`
        // that lacked a matching `.trashinfo`.
        match fs::symlink_metadata(&target_path) {
            Ok(_) => {
                let _ = fs::remove_file(&info_path);
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                let _ = fs::remove_file(&info_path);
                return Err(format!("Failed to inspect Trash destination: {error}"));
            }
        }

        reserved = Some((info_path, target_path));
        break;
    }

    let Some((info_path, target_path)) = reserved else {
        return Err(format!(
            "Failed to reserve unique Trash entry for '{base_name}' after {MAX_TRASH_COLLISION_ATTEMPTS} attempts"
        ));
    };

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

#[cfg(any(target_os = "linux", target_os = "macos", all(unix, test)))]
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

/// Build an `osascript` command that passes `abs_path` as positional `argv`
/// rather than interpolating the filename into AppleScript source, preventing
/// control characters (`\r`, `\n`) or quotes from breaking out of string
/// literals.
#[cfg(any(target_os = "macos", test))]
fn build_macos_osascript_trash_command(abs_path: &Path) -> std::process::Command {
    use std::process::{Command, Stdio};

    let mut cmd = Command::new("osascript");
    cmd.stdin(Stdio::null())
        .args([
            "-e",
            "on run argv",
            "-e",
            "tell application \"Finder\" to delete POSIX file (item 1 of argv)",
            "-e",
            "end run",
            "--",
        ])
        .arg(abs_path);
    cmd
}

#[cfg(any(target_os = "macos", test))]
fn ensure_real_trash_dir(trash_dir: &Path) -> Result<(), String> {
    use std::fs;

    let verify_real_dir = |meta: &fs::Metadata| -> Result<(), String> {
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(format!(
                "Refusing to move item into non-directory or symlinked Trash path: {}",
                trash_dir.display()
            ));
        }
        Ok(())
    };

    match fs::symlink_metadata(trash_dir) {
        Ok(meta) => verify_real_dir(&meta),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(trash_dir)
                .map_err(|error| format!("Failed to prepare ~/.Trash: {error}"))?;
            let meta = fs::symlink_metadata(trash_dir)
                .map_err(|error| format!("Failed to inspect ~/.Trash: {error}"))?;
            verify_real_dir(&meta)
        }
        Err(error) => Err(format!("Failed to inspect ~/.Trash: {error}")),
    }
}

#[cfg(any(target_os = "macos", test))]
fn reserve_trash_file_placeholder(candidate: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(candidate)
}

#[cfg(any(target_os = "macos", test))]
fn move_to_macos_trash_dir(abs_path: &Path, trash_dir: &Path) -> Result<(), String> {
    use std::fs;

    let src_meta = fs::symlink_metadata(abs_path)
        .map_err(|error| format!("Failed to inspect path to trash: {error}"))?;
    ensure_real_trash_dir(trash_dir)?;

    let base_name = abs_path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .unwrap_or("item");

    for counter in 1usize..=MAX_TRASH_COLLISION_ATTEMPTS {
        let candidate_name = if counter == 1 {
            base_name.to_string()
        } else {
            format!("{base_name}.{counter}")
        };
        let candidate = trash_dir.join(&candidate_name);
        if fs::symlink_metadata(&candidate).is_ok() {
            continue;
        }

        if src_meta.file_type().is_file() {
            match fs::hard_link(abs_path, &candidate) {
                Ok(()) => {
                    if let Err(remove_error) = fs::remove_file(abs_path) {
                        let _ = fs::remove_file(&candidate);
                        return Err(format!(
                            "Failed to remove original after linking into ~/.Trash: {remove_error}"
                        ));
                    }
                    return Ok(());
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => {
                    let placeholder = match reserve_trash_file_placeholder(&candidate) {
                        Ok(file) => file,
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                            continue;
                        }
                        Err(error) => {
                            return Err(format!("Failed to reserve ~/.Trash entry: {error}"));
                        }
                    };
                    drop(placeholder);

                    #[cfg(unix)]
                    let rename_result = fs::rename(abs_path, &candidate);
                    #[cfg(not(unix))]
                    let rename_result: std::io::Result<()> = Err(std::io::Error::new(
                        std::io::ErrorKind::Unsupported,
                        "placeholder rename fallback",
                    ));

                    if let Err(rename_error) = rename_result {
                        if let Err(copy_error) = fs::copy(abs_path, &candidate) {
                            let _ = fs::remove_file(&candidate);
                            return Err(format!(
                                "Failed to move to ~/.Trash ({rename_error}; copy fallback: {copy_error})"
                            ));
                        }
                        fs::remove_file(abs_path).map_err(|remove_error| {
                            format!(
                                "Copied to ~/.Trash but failed to remove original: {remove_error}"
                            )
                        })?;
                    }
                    return Ok(());
                }
            }
        } else if src_meta.file_type().is_dir() {
            #[cfg(unix)]
            {
                match fs::create_dir(&candidate) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => {
                        return Err(format!("Failed to reserve ~/.Trash directory: {error}"));
                    }
                }
                if let Err(rename_error) = fs::rename(abs_path, &candidate) {
                    if let Err(copy_error) = copy_recursive(abs_path, &candidate) {
                        let _ = fs::remove_dir_all(&candidate);
                        return Err(format!(
                            "Failed to move directory to ~/.Trash ({rename_error}; copy fallback: {copy_error})"
                        ));
                    }
                    fs::remove_dir_all(abs_path).map_err(|remove_error| {
                        format!(
                            "Copied directory to ~/.Trash but failed to remove original: {remove_error}"
                        )
                    })?;
                }
                return Ok(());
            }
            #[cfg(not(unix))]
            {
                match fs::symlink_metadata(&candidate) {
                    Ok(_) => continue,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(format!("Failed to inspect ~/.Trash destination: {error}"));
                    }
                }
                fs::rename(abs_path, &candidate)
                    .map_err(|error| format!("Failed to move directory to ~/.Trash: {error}"))?;
                return Ok(());
            }
        } else {
            #[cfg(unix)]
            {
                let placeholder = match reserve_trash_file_placeholder(&candidate) {
                    Ok(file) => file,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => {
                        return Err(format!("Failed to reserve ~/.Trash entry: {error}"));
                    }
                };
                drop(placeholder);
                if let Err(rename_error) = fs::rename(abs_path, &candidate) {
                    if src_meta.file_type().is_symlink() {
                        let target = fs::read_link(abs_path).map_err(|read_error| {
                            let _ = fs::remove_file(&candidate);
                            format!("Failed to read symlink for ~/.Trash fallback: {read_error}")
                        })?;
                        let _ = fs::remove_file(&candidate);
                        match std::os::unix::fs::symlink(&target, &candidate) {
                            Ok(()) => {
                                fs::remove_file(abs_path).map_err(|remove_error| {
                                    format!(
                                        "Copied symlink to ~/.Trash but failed to remove original: {remove_error}"
                                    )
                                })?;
                                return Ok(());
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                                continue;
                            }
                            Err(copy_error) => {
                                return Err(format!(
                                    "Failed to move symlink to ~/.Trash ({rename_error}; copy fallback: {copy_error})"
                                ));
                            }
                        }
                    }
                    let _ = fs::remove_file(&candidate);
                    return Err(format!("Failed to move to ~/.Trash: {rename_error}"));
                }
                return Ok(());
            }
            #[cfg(not(unix))]
            {
                match fs::symlink_metadata(&candidate) {
                    Ok(_) => continue,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(format!("Failed to inspect ~/.Trash destination: {error}"));
                    }
                }
                fs::rename(abs_path, &candidate)
                    .map_err(|error| format!("Failed to move to ~/.Trash: {error}"))?;
                return Ok(());
            }
        }
    }

    Err(format!(
        "Failed to reserve unique Trash entry for '{base_name}' after {MAX_TRASH_COLLISION_ATTEMPTS} attempts"
    ))
}

#[cfg(target_os = "macos")]
fn move_to_macos_trash(path: &Path) -> Result<(), String> {
    let abs_path = resolve_trash_target_path(path);
    if run_bounded_trash_helper_command(
        build_macos_osascript_trash_command(&abs_path),
        TRASH_HELPER_COMMAND_TIMEOUT,
    ) {
        return Ok(());
    }
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Unable to determine macOS Trash directory".to_string())?;
    let trash_dir = std::path::PathBuf::from(home).join(".Trash");
    move_to_macos_trash_dir(&abs_path, &trash_dir)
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
    use std::collections::BTreeMap;
    use std::ffi::{OsStr, OsString};
    use std::path::Path;
    use std::process::Command;

    use super::{
        build_linux_gio_trash_command, build_macos_osascript_trash_command,
        normalize_windows_shell_path,
    };

    #[test]
    fn linux_gio_trash_command_places_end_of_options_before_dash_prefixed_paths() {
        for raw_path in ["/workspace/--empty", "--empty", "-f"] {
            let cmd = build_linux_gio_trash_command(Path::new(raw_path));
            assert_eq!(cmd.get_program(), OsStr::new("gio"));
            let args: Vec<&OsStr> = cmd.get_args().collect();
            assert_eq!(
                args,
                vec![OsStr::new("trash"), OsStr::new("--"), OsStr::new(raw_path)]
            );
        }
    }

    #[test]
    #[ignore = "invoked as a child process by linux_gio_trash_command_strips_appimage_environment"]
    fn linux_gio_trash_appimage_env_test_helper() {
        let Ok(mode) = std::env::var("VIBEX_TRASH_APPIMAGE_TEST_MODE") else {
            return;
        };
        let cmd = build_linux_gio_trash_command(Path::new("/workspace/--empty"));
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert_eq!(
            args,
            vec![
                OsStr::new("trash"),
                OsStr::new("--"),
                OsStr::new("/workspace/--empty")
            ]
        );
        let envs: BTreeMap<OsString, Option<OsString>> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_os_string(), v.map(OsStr::to_os_string)))
            .collect();

        match mode.as_str() {
            "appdir_full" => {
                for key in ["APPDIR", "APPIMAGE", "LD_LIBRARY_PATH", "GIO_MODULE_DIR"] {
                    assert_eq!(
                        envs.get(OsStr::new(key)),
                        Some(&None),
                        "{key} must be removed when wholly inside APPDIR"
                    );
                }
            }
            "appdir_mixed_ld" => {
                for key in ["APPDIR", "APPIMAGE", "GIO_MODULE_DIR"] {
                    assert_eq!(
                        envs.get(OsStr::new(key)),
                        Some(&None),
                        "{key} must be removed"
                    );
                }
                #[cfg(target_os = "linux")]
                assert_eq!(
                    envs.get(OsStr::new("LD_LIBRARY_PATH")),
                    Some(&Some(OsString::from("/usr/lib"))),
                    "host LD_LIBRARY_PATH entries must be retained"
                );
                #[cfg(not(target_os = "linux"))]
                assert_eq!(envs.get(OsStr::new("LD_LIBRARY_PATH")), Some(&None));
            }
            "appimage_only" => {
                for key in ["APPDIR", "APPIMAGE", "LD_LIBRARY_PATH", "GIO_MODULE_DIR"] {
                    assert_eq!(
                        envs.get(OsStr::new(key)),
                        Some(&None),
                        "{key} must be removed when APPIMAGE is set without APPDIR"
                    );
                }
            }
            other => panic!("unexpected VIBEX_TRASH_APPIMAGE_TEST_MODE: {other}"),
        }
    }

    #[test]
    fn linux_gio_trash_command_strips_appimage_environment() {
        let exe = std::env::current_exe().expect("current_exe");
        let base_args = [
            "--exact",
            "code_workbench::trash::tests::linux_gio_trash_appimage_env_test_helper",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ];

        let mount = if cfg!(windows) {
            r"C:\opt\vibex-mount-test"
        } else {
            "/opt/vibex-mount-test"
        };

        let out_full = Command::new(&exe)
            .args(base_args)
            .env("VIBEX_TRASH_APPIMAGE_TEST_MODE", "appdir_full")
            .env("APPDIR", mount)
            .env("APPIMAGE", "/opt/Vibex.AppImage")
            .env("LD_LIBRARY_PATH", format!("{mount}/usr/lib"))
            .env("GIO_MODULE_DIR", format!("{mount}/usr/lib/gio/modules"))
            .output()
            .expect("spawn appdir_full helper");
        assert!(
            out_full.status.success(),
            "appdir_full helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out_full.stdout),
            String::from_utf8_lossy(&out_full.stderr)
        );

        let out_mixed = Command::new(&exe)
            .args(base_args)
            .env("VIBEX_TRASH_APPIMAGE_TEST_MODE", "appdir_mixed_ld")
            .env("APPDIR", mount)
            .env("APPIMAGE", "/opt/Vibex.AppImage")
            .env("LD_LIBRARY_PATH", format!("{mount}/usr/lib:/usr/lib"))
            .env("GIO_MODULE_DIR", format!("{mount}/usr/lib/gio/modules"))
            .output()
            .expect("spawn appdir_mixed_ld helper");
        assert!(
            out_mixed.status.success(),
            "appdir_mixed_ld helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out_mixed.stdout),
            String::from_utf8_lossy(&out_mixed.stderr)
        );

        let out_appimage_only = Command::new(&exe)
            .args(base_args)
            .env("VIBEX_TRASH_APPIMAGE_TEST_MODE", "appimage_only")
            .env_remove("APPDIR")
            .env("APPIMAGE", "/opt/Vibex.AppImage")
            .env("LD_LIBRARY_PATH", "/opt/bundle/lib")
            .env("GIO_MODULE_DIR", "/opt/bundle/gio/modules")
            .output()
            .expect("spawn appimage_only helper");
        assert!(
            out_appimage_only.status.success(),
            "appimage_only helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out_appimage_only.stdout),
            String::from_utf8_lossy(&out_appimage_only.stderr)
        );
    }

    #[test]
    fn macos_osascript_trash_command_passes_literal_path_via_positional_argv() {
        let tricky_path = Path::new("/workspace/evil\"\\\r\n\"--file.txt");
        let cmd = build_macos_osascript_trash_command(tricky_path);
        assert_eq!(cmd.get_program(), OsStr::new("osascript"));
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert_eq!(
            args,
            vec![
                OsStr::new("-e"),
                OsStr::new("on run argv"),
                OsStr::new("-e"),
                OsStr::new("tell application \"Finder\" to delete POSIX file (item 1 of argv)"),
                OsStr::new("-e"),
                OsStr::new("end run"),
                OsStr::new("--"),
                tricky_path.as_os_str(),
            ]
        );
        for arg in &args[..args.len() - 1] {
            let text = arg.to_string_lossy();
            assert!(!text.contains("evil"));
            assert!(!text.contains('\r'));
            assert!(!text.contains('\n'));
        }
    }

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

    #[cfg(target_os = "linux")]
    #[test]
    fn xdg_trash_retries_past_preexisting_trashinfo_and_orphan_files() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let trash_root = dir.path().join("Trash");
        let files_dir = trash_root.join("files");
        let info_dir = trash_root.join("info");
        std::fs::create_dir_all(&files_dir).unwrap();
        std::fs::create_dir_all(&info_dir).unwrap();

        // Pre-existing `.trashinfo` without a matching entry in `files/` must
        // not be clobbered: atomic `create_new(true)` must advance to `.2`.
        let existing_info = info_dir.join("foo.txt.trashinfo");
        std::fs::write(&existing_info, "[Trash Info]\nPath=/existing\n").unwrap();
        let src_foo = dir.path().join("foo.txt");
        std::fs::write(&src_foo, "new-foo-payload").unwrap();

        super::move_to_xdg_trash_dir(&src_foo, &trash_root).unwrap();

        assert!(!src_foo.exists());
        assert_eq!(
            std::fs::read_to_string(&existing_info).unwrap(),
            "[Trash Info]\nPath=/existing\n"
        );
        assert!(!files_dir.join("foo.txt").exists());
        assert_eq!(
            std::fs::read_to_string(files_dir.join("foo.txt.2")).unwrap(),
            "new-foo-payload"
        );
        let foo_info_2 = info_dir.join("foo.txt.2.trashinfo");
        let info_2_contents = std::fs::read_to_string(&foo_info_2).unwrap();
        assert!(info_2_contents.starts_with("[Trash Info]\nPath="));
        let mode = std::fs::metadata(&foo_info_2).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // Pre-existing orphan in `files/` without a `.trashinfo` must not be
        // overwritten either: reservation must advance to `bar.txt.2`.
        let orphan_bar = files_dir.join("bar.txt");
        std::fs::write(&orphan_bar, "orphan-bar-payload").unwrap();
        let src_bar = dir.path().join("bar.txt");
        std::fs::write(&src_bar, "new-bar-payload").unwrap();

        super::move_to_xdg_trash_dir(&src_bar, &trash_root).unwrap();

        assert!(!src_bar.exists());
        assert_eq!(
            std::fs::read_to_string(&orphan_bar).unwrap(),
            "orphan-bar-payload"
        );
        assert!(!info_dir.join("bar.txt.trashinfo").exists());
        assert_eq!(
            std::fs::read_to_string(files_dir.join("bar.txt.2")).unwrap(),
            "new-bar-payload"
        );
        assert!(info_dir.join("bar.txt.2.trashinfo").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn xdg_trash_concurrent_same_basename_never_clobbers() {
        use std::collections::BTreeSet;
        use std::sync::{Arc, Barrier};

        let dir = tempfile::tempdir().unwrap();
        let trash_root = Arc::new(dir.path().join("Trash"));
        let worker_count = 8usize;
        let barrier = Arc::new(Barrier::new(worker_count));

        let mut handles = Vec::with_capacity(worker_count);
        for index in 0..worker_count {
            let src_dir = dir.path().join(format!("src-{index}"));
            std::fs::create_dir_all(&src_dir).unwrap();
            let src_file = src_dir.join("shared.txt");
            std::fs::write(&src_file, format!("payload-{index}")).unwrap();

            let trash_root = Arc::clone(&trash_root);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                super::move_to_xdg_trash_dir(&src_file, &trash_root)
            }));
        }

        for handle in handles {
            handle.join().unwrap().unwrap();
        }

        let files_dir = trash_root.join("files");
        let info_dir = trash_root.join("info");
        let mut payloads = BTreeSet::new();
        let mut info_count = 0usize;
        for entry in std::fs::read_dir(&files_dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(
                info_dir.join(format!("{name}.trashinfo")).exists(),
                "missing matching .trashinfo for {name}"
            );
            info_count += 1;
            payloads.insert(std::fs::read_to_string(entry.path()).unwrap());
        }

        assert_eq!(info_count, worker_count);
        assert_eq!(payloads.len(), worker_count);
        for index in 0..worker_count {
            assert!(payloads.contains(&format!("payload-{index}")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn bounded_trash_helper_times_out_reaps_process_group_and_allows_fallback() {
        use std::time::{Duration, Instant};

        // Non-existent helper binary returns false instead of panicking or aborting fallback.
        assert!(!super::run_bounded_trash_helper_command(
            Command::new("/nonexistent/vibex-missing-trash-helper"),
            Duration::from_secs(1),
        ));

        // Fast succeeding helper returns true.
        let mut ok_cmd = Command::new("/bin/sh");
        ok_cmd.args(["-c", "exit 0"]);
        assert!(super::run_bounded_trash_helper_command(
            ok_cmd,
            Duration::from_secs(2),
        ));

        // Failing helper returns false.
        let mut fail_cmd = Command::new("/bin/sh");
        fail_cmd.args(["-c", "exit 42"]);
        assert!(!super::run_bounded_trash_helper_command(
            fail_cmd,
            Duration::from_secs(2),
        ));

        // Hung helper with a background grandchild must time out promptly, reap its
        // process group, and allow direct Trash directory fallback to succeed.
        let dir = tempfile::tempdir().unwrap();
        let grandchild_pid_file = dir.path().join("grandchild.pid");
        let mut hang = Command::new("/bin/sh");
        hang.args([
            "-c",
            "sleep 30 & pid=$!; printf '%s' \"$pid\" > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; wait",
            "--",
            &grandchild_pid_file.to_string_lossy(),
        ]);
        let started = Instant::now();
        let succeeded = super::run_bounded_trash_helper_command(hang, Duration::from_millis(250));
        assert!(!succeeded, "hung helper command must time out");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "bounded helper must not stall past timeout"
        );

        #[cfg(target_os = "linux")]
        {
            let raw_pid = std::fs::read_to_string(&grandchild_pid_file)
                .expect("grandchild pid file should be written before timeout");
            let grandchild_pid = raw_pid
                .trim()
                .parse::<libc::pid_t>()
                .expect("valid grandchild pid");
            assert!(grandchild_pid > 1);
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut alive = true;
            while Instant::now() < deadline {
                // SAFETY: signal 0 only probes process existence.
                let rc = unsafe { libc::kill(grandchild_pid, 0) };
                if rc != 0 {
                    alive = false;
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(
                !alive,
                "timed-out grandchild {grandchild_pid} must be terminated by SIGKILL to -pgid"
            );
        }

        // Direct fallbacks succeed after helper timeout.
        let src_file = dir.path().join("after-timeout.txt");
        std::fs::write(&src_file, "fallback-payload").unwrap();
        let fallback_trash = dir.path().join("FallbackTrash");
        super::move_to_macos_trash_dir(&src_file, &fallback_trash).unwrap();
        assert!(!src_file.exists());
        assert_eq!(
            std::fs::read_to_string(fallback_trash.join("after-timeout.txt")).unwrap(),
            "fallback-payload"
        );

        #[cfg(target_os = "linux")]
        {
            let xdg_src = dir.path().join("after-timeout-xdg.txt");
            std::fs::write(&xdg_src, "xdg-fallback-payload").unwrap();
            let xdg_trash = dir.path().join("XdgTrash");
            super::move_to_xdg_trash_dir(&xdg_src, &xdg_trash).unwrap();
            assert!(!xdg_src.exists());
            assert_eq!(
                std::fs::read_to_string(xdg_trash.join("files").join("after-timeout-xdg.txt"))
                    .unwrap(),
                "xdg-fallback-payload"
            );
            assert!(
                xdg_trash
                    .join("info")
                    .join("after-timeout-xdg.txt.trashinfo")
                    .exists()
            );
        }
    }

    #[test]
    fn macos_trash_dir_creates_missing_dir_rejects_symlink_and_handles_collisions() {
        use std::collections::BTreeSet;
        use std::sync::{Arc, Barrier};

        let dir = tempfile::tempdir().unwrap();

        // 1. Creates missing `trash_dir` automatically.
        let trash_dir = dir.path().join("nested").join(".Trash");
        assert!(!trash_dir.exists());
        let first_file = dir.path().join("report.txt");
        std::fs::write(&first_file, "first-report").unwrap();
        super::move_to_macos_trash_dir(&first_file, &trash_dir).unwrap();
        assert!(trash_dir.is_dir());
        assert!(!first_file.exists());
        assert_eq!(
            std::fs::read_to_string(trash_dir.join("report.txt")).unwrap(),
            "first-report"
        );

        // 2. Handles filename collision without overwriting existing trashed file.
        let second_file = dir.path().join("report.txt");
        std::fs::write(&second_file, "second-report").unwrap();
        super::move_to_macos_trash_dir(&second_file, &trash_dir).unwrap();
        assert!(!second_file.exists());
        assert_eq!(
            std::fs::read_to_string(trash_dir.join("report.txt")).unwrap(),
            "first-report"
        );
        assert_eq!(
            std::fs::read_to_string(trash_dir.join("report.txt.2")).unwrap(),
            "second-report"
        );

        // 3. Handles directory trashing and directory collisions.
        let dir_a = dir.path().join("folder");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::write(dir_a.join("a.txt"), "dir-a").unwrap();
        super::move_to_macos_trash_dir(&dir_a, &trash_dir).unwrap();
        assert!(!dir_a.exists());
        assert_eq!(
            std::fs::read_to_string(trash_dir.join("folder").join("a.txt")).unwrap(),
            "dir-a"
        );

        let dir_b = dir.path().join("folder");
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::write(dir_b.join("b.txt"), "dir-b").unwrap();
        super::move_to_macos_trash_dir(&dir_b, &trash_dir).unwrap();
        assert!(!dir_b.exists());
        assert_eq!(
            std::fs::read_to_string(trash_dir.join("folder").join("a.txt")).unwrap(),
            "dir-a"
        );
        assert_eq!(
            std::fs::read_to_string(trash_dir.join("folder.2").join("b.txt")).unwrap(),
            "dir-b"
        );

        // 4. Rejects a non-directory regular file at `trash_dir`.
        let file_trash = dir.path().join("not-a-dir");
        std::fs::write(&file_trash, "nope").unwrap();
        let victim = dir.path().join("victim.txt");
        std::fs::write(&victim, "keep-me").unwrap();
        let err = super::move_to_macos_trash_dir(&victim, &file_trash).unwrap_err();
        assert!(
            err.contains("non-directory") || err.contains("symlinked"),
            "{err}"
        );
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep-me");

        // 5. Rejects symlinked `trash_dir` (both live directory symlink and dangling symlink)
        //    and avoids clobbering pre-existing dangling symlinks inside `trash_dir`.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let real_target = dir.path().join("real-target-dir");
            std::fs::create_dir_all(&real_target).unwrap();
            let symlink_trash = dir.path().join("symlink-trash");
            symlink(&real_target, &symlink_trash).unwrap();
            let err = super::move_to_macos_trash_dir(&victim, &symlink_trash).unwrap_err();
            assert!(err.contains("symlinked"), "{err}");
            assert!(victim.exists());

            let dangling_trash = dir.path().join("dangling-trash");
            symlink(dir.path().join("does-not-exist"), &dangling_trash).unwrap();
            let err = super::move_to_macos_trash_dir(&victim, &dangling_trash).unwrap_err();
            assert!(err.contains("symlinked"), "{err}");
            assert!(victim.exists());

            // Pre-existing dangling symlink inside `trash_dir` must cause collision skip.
            symlink(
                dir.path().join("missing-target"),
                trash_dir.join("victim.txt"),
            )
            .unwrap();
            super::move_to_macos_trash_dir(&victim, &trash_dir).unwrap();
            assert!(!victim.exists());
            assert!(
                std::fs::symlink_metadata(trash_dir.join("victim.txt"))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(
                std::fs::read_to_string(trash_dir.join("victim.txt.2")).unwrap(),
                "keep-me"
            );
        }

        // 6. Concurrent same-basename trashing never clobbers files.
        let concurrent_trash = Arc::new(dir.path().join("ConcurrentTrash"));
        let worker_count = 8usize;
        let barrier = Arc::new(Barrier::new(worker_count));
        let mut handles = Vec::with_capacity(worker_count);
        for index in 0..worker_count {
            let src_dir = dir.path().join(format!("macos-src-{index}"));
            std::fs::create_dir_all(&src_dir).unwrap();
            let src_file = src_dir.join("shared.txt");
            std::fs::write(&src_file, format!("macos-payload-{index}")).unwrap();

            let trash_ref = Arc::clone(&concurrent_trash);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                super::move_to_macos_trash_dir(&src_file, &trash_ref)
            }));
        }
        for handle in handles {
            handle.join().unwrap().unwrap();
        }
        let mut payloads = BTreeSet::new();
        for entry in std::fs::read_dir(concurrent_trash.as_ref()).unwrap() {
            let entry = entry.unwrap();
            payloads.insert(std::fs::read_to_string(entry.path()).unwrap());
        }
        assert_eq!(payloads.len(), worker_count);
        for index in 0..worker_count {
            assert!(payloads.contains(&format!("macos-payload-{index}")));
        }
    }
}
