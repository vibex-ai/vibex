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
const MAX_TRASH_COLLISION_ATTEMPTS: usize = 10_000;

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
    // directories cleanly per the FreeDesktop Trash specification.
    if let Ok(output) = build_linux_gio_trash_command(&abs_path).output()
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

#[cfg(target_os = "macos")]
fn move_to_macos_trash(path: &Path) -> Result<(), String> {
    let abs_path = resolve_trash_target_path(path);
    let output = build_macos_osascript_trash_command(&abs_path)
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
}
