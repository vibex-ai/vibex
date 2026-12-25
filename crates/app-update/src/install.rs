use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};

use crate::{AppUpdateError, AppUpdateResult, InstallMode, UpdateArtifact};

const PENDING_INSTALL_FILE: &str = "pending-install.json";

#[cfg(any(unix, test))]
const UNIX_RESTART_WAIT_SCRIPT: &str = "i=0; while kill -0 \"$1\" 2>/dev/null; do i=$((i + 1)); if [ \"$i\" -ge 300 ]; then exit 1; fi; sleep 0.1; done; exec \"$2\"";

#[cfg(any(target_os = "windows", test))]
const WINDOWS_RESTART_WAIT_SCRIPT: &str =
    "Wait-Process -Id $args[0] -Timeout 30 -ErrorAction Stop; Start-Process -FilePath $args[1]";

#[cfg(all(unix, not(target_os = "macos")))]
const APPIMAGE_PATH_LIST_KEYS: &[&str] = &[
    "PATH",
    "LD_LIBRARY_PATH",
    "GSETTINGS_SCHEMA_DIR",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
    "PERLLIB",
    "PYTHONHOME",
    "PYTHONPATH",
    "QT_PLUGIN_PATH",
    "XDG_DATA_DIRS",
];

#[cfg(all(unix, not(target_os = "macos")))]
const APPIMAGE_LAUNCHER_KEYS: &[&str] = &[
    "APPDIR",
    "APPIMAGE",
    "ARGV0",
    "OWD",
    "PYTHONDONTWRITEBYTECODE",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallationKind {
    AppImage,
    Deb,
    Rpm,
    Flatpak,
    /// Installed by a system or third-party package manager whose updates live
    /// outside Vibex's own release installers (for example Arch/AUR or Nix).
    ExternalPackage,
    MacApp,
    MacAppStore,
    WindowsInstaller,
    WindowsStore,
    /// A directly installed Android APK. The system package installer owns the
    /// replacement; Vibex only downloads and verifies the package and hands the
    /// staged file to the platform bridge.
    AndroidApk,
    Unmanaged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    pub kind: InstallationKind,
    pub package: String,
    pub target_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstallOutcome {
    RestartRequired,
    InstallerLaunched,
}

#[derive(Debug, Serialize, Deserialize)]
struct PendingInstall {
    version: String,
    target: PathBuf,
    backup: PathBuf,
}

#[derive(Debug, Clone, Copy, Default)]
#[cfg(any(target_os = "linux", test))]
struct LinuxSystemMarkers {
    debian: bool,
    arch_pacman: bool,
    rpm: bool,
}

#[cfg(target_os = "linux")]
impl LinuxSystemMarkers {
    fn probe() -> Self {
        Self {
            debian: Path::new("/etc/debian_version").exists(),
            arch_pacman: Path::new("/etc/arch-release").exists()
                || Path::new("/var/lib/pacman/local").exists(),
            rpm: Path::new("/usr/lib/sysimage/rpm").exists()
                || Path::new("/var/lib/rpm").exists()
                || Path::new("/etc/redhat-release").exists()
                || Path::new("/etc/fedora-release").exists()
                || Path::new("/etc/SuSE-release").exists()
                || Path::new("/etc/SUSE-brand").exists(),
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn detect_linux_system_installation(
    executable: Option<&Path>,
    markers: LinuxSystemMarkers,
) -> Option<(InstallationKind, &'static str)> {
    let path = executable?;
    if path.starts_with("/nix/store") {
        return Some((InstallationKind::ExternalPackage, "nix"));
    }
    if !path.starts_with("/usr") || path.starts_with("/usr/local") {
        return None;
    }
    if markers.debian {
        return Some((InstallationKind::Deb, "deb"));
    }
    if markers.arch_pacman {
        return Some((InstallationKind::ExternalPackage, "pacman"));
    }
    if markers.rpm {
        return Some((InstallationKind::Rpm, "rpm"));
    }
    None
}

impl Installation {
    pub fn detect() -> Self {
        if let Some(package) = std::env::var_os("VIBEX_INSTALL_PACKAGE") {
            return Self::from_package_override(package.to_string_lossy().as_ref());
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(path) = std::env::var_os("APPIMAGE") {
                return Self {
                    kind: InstallationKind::AppImage,
                    package: "appimage".to_string(),
                    target_path: Some(PathBuf::from(path)),
                };
            }
            if std::env::var_os("FLATPAK_ID").is_some() {
                return Self {
                    kind: InstallationKind::Flatpak,
                    package: "flatpak".to_string(),
                    target_path: None,
                };
            }
            let executable = std::env::current_exe().ok();
            if let Some((kind, package)) =
                detect_linux_system_installation(executable.as_deref(), LinuxSystemMarkers::probe())
            {
                return Self {
                    kind,
                    package: package.to_string(),
                    target_path: executable,
                };
            }
        }
        #[cfg(target_os = "macos")]
        {
            let executable = std::env::current_exe().ok();
            let app_root = executable.as_deref().and_then(mac_app_root);
            let store = app_root
                .as_deref()
                .is_some_and(|root| root.join("Contents/_MASReceipt/receipt").exists());
            Self {
                kind: if store {
                    InstallationKind::MacAppStore
                } else {
                    InstallationKind::MacApp
                },
                package: if store { "mac_app_store" } else { "app" }.to_string(),
                target_path: app_root,
            }
        }
        #[cfg(target_os = "windows")]
        {
            let store = std::env::var_os("APPX_PACKAGE_FAMILY_NAME").is_some();
            Self {
                kind: if store {
                    InstallationKind::WindowsStore
                } else {
                    InstallationKind::WindowsInstaller
                },
                package: if store { "windows_store" } else { "nsis" }.to_string(),
                target_path: std::env::current_exe().ok(),
            }
        }
        #[cfg(target_os = "android")]
        {
            // Vibex ships the Android build as a directly installed APK from the
            // signed GitHub Release, so the package format is the install
            // identity. A store-distributed build would need its own marker
            // here, and the store would own the replacement.
            Self {
                kind: InstallationKind::AndroidApk,
                package: "apk".to_string(),
                target_path: None,
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "android")))]
        {
            Self {
                kind: InstallationKind::Unmanaged,
                package: "unmanaged".to_string(),
                target_path: std::env::current_exe().ok(),
            }
        }
    }

    pub fn supports(&self, install_mode: InstallMode) -> bool {
        match install_mode {
            InstallMode::SelfReplace => self.kind == InstallationKind::AppImage,
            InstallMode::SystemInstaller => matches!(
                self.kind,
                InstallationKind::Deb
                    | InstallationKind::Rpm
                    | InstallationKind::MacApp
                    | InstallationKind::WindowsInstaller
                    | InstallationKind::AndroidApk
            ),
            InstallMode::Store | InstallMode::External => false,
        }
    }

    /// Whether updates for this installation are owned by an application store.
    pub fn is_store(&self) -> bool {
        matches!(
            self.kind,
            InstallationKind::MacAppStore | InstallationKind::WindowsStore
        )
    }

    /// Whether updates for this installation are owned by an external package
    /// manager or distribution channel such as AUR, Nix, or Flatpak.
    pub fn is_external_package_manager(&self) -> bool {
        matches!(
            self.kind,
            InstallationKind::Flatpak | InstallationKind::ExternalPackage
        )
    }

    /// Whether this installation hands the verified package to a platform
    /// bridge instead of launching it from this crate.
    ///
    /// Android's package installer can only be reached from the app's own JNI
    /// surface, so the mobile client calls `AppUpdateService::download` and
    /// hands the staged `UpdateState::Staged` path to that bridge itself.
    pub fn installs_via_platform_bridge(&self) -> bool {
        self.kind == InstallationKind::AndroidApk
    }

    pub(crate) fn install(
        &self,
        artifact: &UpdateArtifact,
        staged_path: &Path,
        version: &str,
        updates_dir: &Path,
    ) -> AppUpdateResult<InstallOutcome> {
        if !self.supports(artifact.install_mode) {
            return Err(AppUpdateError::new(
                "app_update_install_mode_unsupported",
                "this installation is managed by an external package source",
            ));
        }
        match artifact.install_mode {
            InstallMode::SelfReplace => {
                let target = self.target_path.as_deref().ok_or_else(|| {
                    AppUpdateError::new(
                        "app_update_install_target_missing",
                        "the current application package could not be located",
                    )
                })?;
                replace_appimage(target, staged_path, version, updates_dir)?;
                Ok(InstallOutcome::RestartRequired)
            }
            InstallMode::SystemInstaller => {
                if self.installs_via_platform_bridge() {
                    return Err(AppUpdateError::new(
                        "app_update_install_requires_platform_bridge",
                        "this installation hands the verified package to the platform installer",
                    ));
                }
                launch_system_installer(staged_path)?;
                Ok(InstallOutcome::InstallerLaunched)
            }
            InstallMode::Store | InstallMode::External => unreachable!("unsupported above"),
        }
    }

    pub(crate) fn restart(&self) -> AppUpdateResult<()> {
        let target = self.target_path.as_deref().ok_or_else(|| {
            AppUpdateError::new(
                "app_update_restart_target_missing",
                "the updated application could not be located",
            )
        })?;
        #[cfg(unix)]
        let result = Command::new("sh")
            .arg("-c")
            .arg(UNIX_RESTART_WAIT_SCRIPT)
            .arg("vibex-update-restart")
            .arg(std::process::id().to_string())
            .arg(target)
            .spawn();
        #[cfg(target_os = "windows")]
        let result = {
            use std::os::windows::process::CommandExt as _;

            // The helper must wait invisibly: a console window would stay on
            // screen for the whole `Wait-Process` duration of the restart.
            let mut command = Command::new("powershell.exe");
            command
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    WINDOWS_RESTART_WAIT_SCRIPT,
                ])
                .arg(std::process::id().to_string())
                .arg(target)
                .creation_flags(0x0800_0000);
            command.spawn()
        };
        #[cfg(not(any(unix, target_os = "windows")))]
        let result = Command::new(target).spawn();
        result.map(|_| ()).map_err(|_| {
            AppUpdateError::new(
                "app_update_restart_failed",
                "the updated application could not be started",
            )
        })
    }

    pub(crate) fn confirm_current_version(
        &self,
        current_version: &str,
        updates_dir: &Path,
    ) -> AppUpdateResult<()> {
        let marker_path = updates_dir.join(PENDING_INSTALL_FILE);
        let bytes = match fs::read(&marker_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => {
                return Err(AppUpdateError::new(
                    "app_update_install_marker_read_failed",
                    "the previous update marker could not be read",
                ));
            }
        };
        let marker: PendingInstall = serde_json::from_slice(&bytes).map_err(|_| {
            AppUpdateError::new(
                "app_update_install_marker_invalid",
                "the previous update marker is invalid",
            )
        })?;
        let target = self.target_path.as_deref().ok_or_else(|| {
            AppUpdateError::new(
                "app_update_install_marker_target_invalid",
                "the previous update marker does not match this installation",
            )
        })?;
        let expected_backup = appimage_backup_path(target)?;
        if marker.target != target || marker.backup != expected_backup {
            return Err(AppUpdateError::new(
                "app_update_install_marker_target_invalid",
                "the previous update marker does not match this installation",
            ));
        }
        if marker.version != current_version {
            if !marker.target.exists() && marker.backup.exists() {
                fs::rename(&marker.backup, &marker.target).map_err(|_| {
                    AppUpdateError::new(
                        "app_update_backup_restore_failed",
                        "the previous application backup could not be restored",
                    )
                })?;
                if let Some(parent) = marker.target.parent() {
                    sync_directory(parent)?;
                }
            } else if marker.backup.exists() {
                fs::remove_file(&marker.backup).map_err(|_| {
                    AppUpdateError::new(
                        "app_update_backup_cleanup_failed",
                        "the incomplete application backup could not be removed",
                    )
                })?;
            }
        }
        if marker.backup.exists() {
            fs::remove_file(&marker.backup).map_err(|_| {
                AppUpdateError::new(
                    "app_update_backup_cleanup_failed",
                    "the previous application backup could not be removed",
                )
            })?;
        }
        fs::remove_file(marker_path).map_err(|_| {
            AppUpdateError::new(
                "app_update_install_marker_cleanup_failed",
                "the completed update marker could not be removed",
            )
        })
    }

    fn from_package_override(package: &str) -> Self {
        let kind = match package {
            "appimage" => InstallationKind::AppImage,
            "deb" => InstallationKind::Deb,
            "rpm" => InstallationKind::Rpm,
            "flatpak" => InstallationKind::Flatpak,
            "aur" | "pacman" | "nix" => InstallationKind::ExternalPackage,
            "app" => InstallationKind::MacApp,
            "mac_app_store" => InstallationKind::MacAppStore,
            "nsis" | "msi" => InstallationKind::WindowsInstaller,
            "windows_store" => InstallationKind::WindowsStore,
            _ => InstallationKind::Unmanaged,
        };
        Self {
            kind,
            package: package.to_string(),
            target_path: std::env::current_exe().ok(),
        }
    }
}

fn replace_appimage(
    target: &Path,
    staged_path: &Path,
    version: &str,
    updates_dir: &Path,
) -> AppUpdateResult<()> {
    let parent = target.parent().ok_or_else(|| {
        AppUpdateError::new(
            "app_update_install_target_parent_missing",
            "the application package has no parent directory",
        )
    })?;
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            AppUpdateError::new(
                "app_update_install_target_invalid",
                "the application package path is invalid",
            )
        })?;
    let replacement = parent.join(format!(".{file_name}.vibex-update-{}", std::process::id()));
    let backup = appimage_backup_path(target)?;
    if backup.exists() {
        return Err(AppUpdateError::new(
            "app_update_backup_already_exists",
            "a previous application backup still requires recovery or cleanup",
        ));
    }
    fs::copy(staged_path, &replacement).map_err(|_| {
        AppUpdateError::new(
            "app_update_install_copy_failed",
            "the verified update could not be copied beside the application",
        )
    })?;
    fs::metadata(target)
        .and_then(|metadata| {
            let permissions = metadata.permissions();
            fs::set_permissions(&replacement, permissions)
        })
        .map_err(|_| {
            let _ = fs::remove_file(&replacement);
            AppUpdateError::new(
                "app_update_install_permissions_failed",
                "the updated application permissions could not be prepared",
            )
        })?;
    if let Err(error) = sync_file(&replacement) {
        let _ = fs::remove_file(&replacement);
        return Err(error);
    }
    if fs::hard_link(target, &backup).is_err() {
        fs::copy(target, &backup).map_err(|_| {
            let _ = fs::remove_file(&replacement);
            AppUpdateError::new(
                "app_update_install_backup_failed",
                "the current application could not be backed up",
            )
        })?;
        if let Err(error) = sync_file(&backup) {
            let _ = fs::remove_file(&backup);
            let _ = fs::remove_file(&replacement);
            return Err(error);
        }
    }
    if fs::create_dir_all(updates_dir).is_err() {
        let _ = fs::remove_file(&backup);
        let _ = fs::remove_file(&replacement);
        return Err(AppUpdateError::new(
            "app_update_install_marker_create_failed",
            "the update recovery marker directory could not be created",
        ));
    }
    let marker_path = updates_dir.join(PENDING_INSTALL_FILE);
    if let Err(error) = write_json_atomic(
        &marker_path,
        &PendingInstall {
            version: version.to_string(),
            target: target.to_path_buf(),
            backup: backup.clone(),
        },
    ) {
        let _ = fs::remove_file(&backup);
        let _ = fs::remove_file(&replacement);
        return Err(error);
    }
    if fs::rename(&replacement, target).is_err() {
        let _ = fs::remove_file(&marker_path);
        let _ = fs::remove_file(&backup);
        let _ = fs::remove_file(&replacement);
        return Err(AppUpdateError::new(
            "app_update_install_replace_failed",
            "the application could not be replaced; the previous version was preserved",
        ));
    }
    if let Err(error) = sync_directory(parent) {
        let restored = fs::rename(&backup, target).is_ok();
        let _ = sync_directory(parent);
        let _ = fs::remove_file(&marker_path);
        if restored {
            return Err(AppUpdateError::new(
                "app_update_install_sync_failed",
                "the application update was not committed to disk; the previous version was restored",
            ));
        }
        return Err(error);
    }
    Ok(())
}

fn appimage_backup_path(target: &Path) -> AppUpdateResult<PathBuf> {
    let parent = target.parent().ok_or_else(|| {
        AppUpdateError::new(
            "app_update_install_target_parent_missing",
            "the application package has no parent directory",
        )
    })?;
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            AppUpdateError::new(
                "app_update_install_target_invalid",
                "the application package path is invalid",
            )
        })?;
    Ok(parent.join(format!(".{file_name}.vibex-backup")))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn retain_host_paths(value: &std::ffi::OsStr, app_dir: &Path) -> Option<std::ffi::OsString> {
    let paths = std::env::split_paths(value).collect::<Vec<_>>();
    let retained = paths
        .iter()
        .filter(|path| !path.starts_with(app_dir))
        .cloned()
        .collect::<Vec<_>>();
    if retained.len() == paths.len() {
        return None;
    }
    match std::env::join_paths(retained) {
        Ok(joined) if !joined.is_empty() => Some(joined),
        _ => Some(std::ffi::OsString::new()),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn sanitize_appimage_env_with(
    cmd: &mut Command,
    app_dir: &Path,
    inherited_value: impl Fn(&str) -> Option<std::ffi::OsString>,
) {
    if !app_dir.is_absolute() {
        return;
    }
    for key in APPIMAGE_PATH_LIST_KEYS {
        let Some(value) = inherited_value(key) else {
            continue;
        };
        let Some(retained) = retain_host_paths(&value, app_dir) else {
            continue;
        };
        if retained.is_empty() {
            cmd.env_remove(key);
        } else {
            cmd.env(key, retained);
        }
    }
    for key in APPIMAGE_LAUNCHER_KEYS {
        cmd.env_remove(key);
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn sanitize_appimage_env_for_host_launcher(cmd: &mut Command) {
    let Some(app_dir) = std::env::var_os("APPDIR").map(PathBuf::from) else {
        return;
    };
    sanitize_appimage_env_with(cmd, &app_dir, |key| std::env::var_os(key));
}

#[cfg(unix)]
fn reap_detached_child(mut child: std::process::Child) {
    let _ = std::thread::Builder::new()
        .name("vibex-installer-reaper".to_string())
        .spawn(move || {
            let _ = child.wait();
        });
}

fn launch_system_installer(path: &Path) -> AppUpdateResult<()> {
    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let result = {
        use std::os::windows::process::CommandExt as _;

        // `start` launches the installer in its own window; the intermediate
        // cmd.exe only needs to run invisibly.
        let mut command = Command::new("cmd");
        command
            .args(["/C", "start", ""])
            .arg(path)
            .creation_flags(0x0800_0000);
        command.spawn()
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = {
        let mut command = Command::new("xdg-open");
        command.arg(path);
        sanitize_appimage_env_for_host_launcher(&mut command);
        command.spawn()
    };
    #[cfg(not(any(unix, target_os = "windows")))]
    let result: std::io::Result<std::process::Child> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "unsupported platform",
    ));
    match result {
        Ok(child) => {
            #[cfg(unix)]
            reap_detached_child(child);
            #[cfg(not(unix))]
            let _ = child;
            Ok(())
        }
        Err(_) => Err(AppUpdateError::new(
            "app_update_system_installer_launch_failed",
            "the system installer could not be opened",
        )),
    }
}

fn sync_file(path: &Path) -> AppUpdateResult<()> {
    OpenOptions::new()
        .read(true)
        .write(cfg!(windows))
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(|_| {
            AppUpdateError::new(
                "app_update_install_sync_failed",
                "the updated application could not be committed to disk",
            )
        })
}

fn sync_directory(path: &Path) -> AppUpdateResult<()> {
    #[cfg(not(unix))]
    let _ = path;
    #[cfg(unix)]
    {
        OpenOptions::new()
            .read(true)
            .open(path)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| {
                AppUpdateError::new(
                    "app_update_install_sync_failed",
                    "the application directory could not be committed to disk",
                )
            })?;
    }
    Ok(())
}

fn write_json_atomic(path: &Path, value: &impl Serialize) -> AppUpdateResult<()> {
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    let bytes = serde_json::to_vec(value).map_err(|_| {
        AppUpdateError::new(
            "app_update_install_marker_invalid",
            "the update recovery marker could not be encoded",
        )
    })?;
    fs::write(&temporary, bytes).map_err(|_| {
        AppUpdateError::new(
            "app_update_install_marker_write_failed",
            "the update recovery marker could not be written",
        )
    })?;
    sync_file(&temporary)?;
    fs::rename(&temporary, path).map_err(|_| {
        let _ = fs::remove_file(&temporary);
        AppUpdateError::new(
            "app_update_install_marker_replace_failed",
            "the update recovery marker could not be committed",
        )
    })?;
    if let Some(parent) = path.parent() {
        sync_directory(parent)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn mac_app_root(executable: &Path) -> Option<PathBuf> {
    executable
        .ancestors()
        .find(|ancestor| {
            ancestor
                .extension()
                .is_some_and(|extension| extension == "app")
        })
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    use tempfile::tempdir;

    use super::*;

    #[test]
    #[cfg(unix)]
    fn appimage_replacement_retains_backup_until_new_version_is_confirmed() {
        let directory = tempdir().unwrap();
        let target = directory.path().join("Vibex.AppImage");
        let staged = directory.path().join("download.AppImage");
        let updates = directory.path().join("updates");
        fs::write(&target, b"old").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(&staged, b"new").unwrap();

        replace_appimage(&target, &staged, "0.2.0", &updates).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        let backup = directory.path().join(".Vibex.AppImage.vibex-backup");
        assert_eq!(fs::read(&backup).unwrap(), b"old");

        let installation = Installation {
            kind: InstallationKind::AppImage,
            package: "appimage".to_string(),
            target_path: Some(target),
        };
        installation
            .confirm_current_version("0.2.0", &updates)
            .unwrap();
        assert!(!backup.exists());
        assert!(!updates.join(PENDING_INSTALL_FILE).exists());
    }

    #[test]
    fn incomplete_appimage_replacement_restores_the_previous_package() {
        let directory = tempdir().unwrap();
        let target = directory.path().join("Vibex.AppImage");
        let backup = appimage_backup_path(&target).unwrap();
        let updates = directory.path().join("updates");
        fs::create_dir_all(&updates).unwrap();
        fs::write(&backup, b"old").unwrap();
        write_json_atomic(
            &updates.join(PENDING_INSTALL_FILE),
            &PendingInstall {
                version: "0.2.0".to_string(),
                target: target.clone(),
                backup,
            },
        )
        .unwrap();

        let installation = Installation {
            kind: InstallationKind::AppImage,
            package: "appimage".to_string(),
            target_path: Some(target.clone()),
        };
        installation
            .confirm_current_version("0.1.0", &updates)
            .unwrap();

        assert_eq!(fs::read(target).unwrap(), b"old");
        assert!(!updates.join(PENDING_INSTALL_FILE).exists());
    }

    #[test]
    fn update_marker_cannot_redirect_backup_cleanup() {
        let directory = tempdir().unwrap();
        let target = directory.path().join("Vibex.AppImage");
        let unrelated = directory.path().join("unrelated");
        let updates = directory.path().join("updates");
        fs::create_dir_all(&updates).unwrap();
        fs::write(&target, b"new").unwrap();
        fs::write(&unrelated, b"keep").unwrap();
        write_json_atomic(
            &updates.join(PENDING_INSTALL_FILE),
            &PendingInstall {
                version: "0.2.0".to_string(),
                target: target.clone(),
                backup: unrelated.clone(),
            },
        )
        .unwrap();

        let installation = Installation {
            kind: InstallationKind::AppImage,
            package: "appimage".to_string(),
            target_path: Some(target),
        };
        let error = installation
            .confirm_current_version("0.2.0", &updates)
            .unwrap_err();

        assert_eq!(error.code, "app_update_install_marker_target_invalid");
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
    }

    #[test]
    fn android_apk_installation_supports_the_system_installer_only() {
        let installation = Installation {
            kind: InstallationKind::AndroidApk,
            package: "apk".to_string(),
            target_path: None,
        };

        assert!(installation.supports(InstallMode::SystemInstaller));
        assert!(!installation.supports(InstallMode::SelfReplace));
        assert!(!installation.supports(InstallMode::Store));
        assert!(!installation.supports(InstallMode::External));
        assert!(installation.installs_via_platform_bridge());
    }

    #[test]
    fn android_apk_install_is_left_to_the_platform_bridge() {
        let directory = tempdir().unwrap();
        let staged = directory.path().join("vibex-0.2.0-android-arm64.apk");
        fs::write(&staged, b"apk").unwrap();
        let installation = Installation {
            kind: InstallationKind::AndroidApk,
            package: "apk".to_string(),
            target_path: None,
        };
        let artifact = UpdateArtifact {
            os: "android".to_string(),
            arch: "arm64".to_string(),
            package: "apk".to_string(),
            install_mode: InstallMode::SystemInstaller,
            url: url::Url::parse(
                "https://github.com/vibex-ai/vibex/releases/download/v0.2.0/vibex-0.2.0-android-arm64.apk",
            )
            .unwrap(),
            size: 3,
            sha256: "0".repeat(64),
            sha512: None,
        };

        let error = installation
            .install(&artifact, &staged, "0.2.0", directory.path())
            .unwrap_err();

        assert_eq!(error.code, "app_update_install_requires_platform_bridge");
    }

    #[test]
    fn linux_detection_treats_arch_and_nix_as_external_and_never_defaults_unknown_to_rpm() {
        let usr_bin = Some(Path::new("/usr/bin/vibex-desktop"));
        assert_eq!(
            detect_linux_system_installation(
                usr_bin,
                LinuxSystemMarkers {
                    debian: true,
                    arch_pacman: false,
                    rpm: true,
                },
            ),
            Some((InstallationKind::Deb, "deb"))
        );
        assert_eq!(
            detect_linux_system_installation(
                usr_bin,
                LinuxSystemMarkers {
                    debian: false,
                    arch_pacman: true,
                    rpm: true,
                },
            ),
            Some((InstallationKind::ExternalPackage, "pacman"))
        );
        assert_eq!(
            detect_linux_system_installation(
                usr_bin,
                LinuxSystemMarkers {
                    debian: false,
                    arch_pacman: false,
                    rpm: true,
                },
            ),
            Some((InstallationKind::Rpm, "rpm"))
        );
        assert_eq!(
            detect_linux_system_installation(usr_bin, LinuxSystemMarkers::default()),
            None
        );
        assert_eq!(
            detect_linux_system_installation(
                Some(Path::new("/usr/local/bin/vibex-desktop")),
                LinuxSystemMarkers {
                    debian: true,
                    arch_pacman: false,
                    rpm: true,
                },
            ),
            None
        );
        assert_eq!(
            detect_linux_system_installation(
                Some(Path::new("/nix/store/abc-vibex/bin/vibex-desktop")),
                LinuxSystemMarkers::default(),
            ),
            Some((InstallationKind::ExternalPackage, "nix"))
        );
    }

    #[test]
    fn restart_wait_scripts_are_bounded_to_thirty_seconds() {
        assert!(UNIX_RESTART_WAIT_SCRIPT.contains("-ge 300"));
        assert!(UNIX_RESTART_WAIT_SCRIPT.contains("exit 1"));
        assert!(UNIX_RESTART_WAIT_SCRIPT.contains("exec \"$2\""));
        assert!(WINDOWS_RESTART_WAIT_SCRIPT.contains("-Timeout 30"));
        assert!(WINDOWS_RESTART_WAIT_SCRIPT.contains("-ErrorAction Stop"));
        assert!(WINDOWS_RESTART_WAIT_SCRIPT.contains("Start-Process -FilePath $args[1]"));
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn appimage_host_launcher_sanitization_strips_mount_entries_and_launcher_keys() {
        use std::collections::BTreeMap;
        use std::ffi::{OsStr, OsString};

        let app_dir = Path::new("/tmp/.mount_vibex-test");
        let inherited = BTreeMap::from([
            (
                "PATH",
                OsString::from("/tmp/.mount_vibex-test/usr/bin:/usr/local/bin:/usr/bin"),
            ),
            (
                "LD_LIBRARY_PATH",
                OsString::from("/tmp/.mount_vibex-test/usr/lib:/opt/host/lib"),
            ),
            (
                "GSETTINGS_SCHEMA_DIR",
                OsString::from("/tmp/.mount_vibex-test/usr/share/glib-2.0/schemas"),
            ),
            (
                "GST_PLUGIN_SYSTEM_PATH",
                OsString::from("/tmp/.mount_vibex-test/usr/lib/gstreamer:/usr/lib/gstreamer"),
            ),
            (
                "GST_PLUGIN_SYSTEM_PATH_1_0",
                OsString::from("/tmp/.mount_vibex-test/usr/lib/gstreamer-1.0"),
            ),
            (
                "QT_PLUGIN_PATH",
                OsString::from("/tmp/.mount_vibex-test/usr/plugins:/usr/lib/qt/plugins"),
            ),
            (
                "XDG_DATA_DIRS",
                OsString::from("/tmp/.mount_vibex-test/usr/share:/usr/local/share:/usr/share"),
            ),
            ("PYTHONPATH", OsString::from("/opt/host/python")),
            ("VIBEX_UNRELATED", OsString::from("keep-me")),
        ]);

        let mut command = Command::new("xdg-open");
        sanitize_appimage_env_with(&mut command, app_dir, |key| inherited.get(key).cloned());

        let overrides: BTreeMap<OsString, Option<OsString>> = command
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
            .collect();

        assert_eq!(
            overrides.get(OsStr::new("PATH")),
            Some(&Some(OsString::from("/usr/local/bin:/usr/bin")))
        );
        assert_eq!(
            overrides.get(OsStr::new("LD_LIBRARY_PATH")),
            Some(&Some(OsString::from("/opt/host/lib")))
        );
        assert_eq!(
            overrides.get(OsStr::new("GSETTINGS_SCHEMA_DIR")),
            Some(&None)
        );
        assert_eq!(
            overrides.get(OsStr::new("GST_PLUGIN_SYSTEM_PATH")),
            Some(&Some(OsString::from("/usr/lib/gstreamer")))
        );
        assert_eq!(
            overrides.get(OsStr::new("GST_PLUGIN_SYSTEM_PATH_1_0")),
            Some(&None)
        );
        assert_eq!(
            overrides.get(OsStr::new("QT_PLUGIN_PATH")),
            Some(&Some(OsString::from("/usr/lib/qt/plugins")))
        );
        assert_eq!(
            overrides.get(OsStr::new("XDG_DATA_DIRS")),
            Some(&Some(OsString::from("/usr/local/share:/usr/share")))
        );
        assert!(
            !overrides.contains_key(OsStr::new("PYTHONPATH")),
            "host-only path lists must not be rewritten"
        );
        assert!(!overrides.contains_key(OsStr::new("VIBEX_UNRELATED")));
        for key in [
            "APPDIR",
            "APPIMAGE",
            "ARGV0",
            "OWD",
            "PYTHONDONTWRITEBYTECODE",
        ] {
            assert_eq!(overrides.get(OsStr::new(key)), Some(&None), "{key}");
        }

        // Non-absolute APPDIR values are ignored safely.
        let mut relative_cmd = Command::new("xdg-open");
        sanitize_appimage_env_with(&mut relative_cmd, Path::new("relative/appdir"), |key| {
            inherited.get(key).cloned()
        });
        assert_eq!(relative_cmd.get_envs().count(), 0);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn reap_detached_child_does_not_leave_zombie_process() {
        let child = Command::new("sh")
            .args(["-c", "exit 0"])
            .spawn()
            .expect("spawn short-lived child");
        let pid = child.id();
        reap_detached_child(child);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut reaped = false;
        while std::time::Instant::now() < deadline {
            if fs::metadata(format!("/proc/{pid}"))
                .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
            {
                reaped = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(reaped, "child {pid} remained unreaped");
    }
}
