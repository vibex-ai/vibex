use std::{
    fs::{self, File, OpenOptions},
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};

use crate::{AppUpdateError, AppUpdateResult, InstallMode, UpdateArtifact};

const PENDING_INSTALL_FILE: &str = "pending-install.json";
const MAX_PENDING_INSTALL_MARKER_BYTES: usize = 64 * 1024;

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

fn read_pending_install_marker(path: &Path) -> AppUpdateResult<Option<Vec<u8>>> {
    let lstat = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(AppUpdateError::new(
                "app_update_install_marker_read_failed",
                "the previous update marker could not be read",
            ));
        }
    };
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(AppUpdateError::new(
            "app_update_install_marker_read_failed",
            "the previous update marker is not a regular file",
        ));
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(AppUpdateError::new(
                "app_update_install_marker_read_failed",
                "the previous update marker could not be read",
            ));
        }
    };

    let fstat = file.metadata().map_err(|_| {
        AppUpdateError::new(
            "app_update_install_marker_read_failed",
            "the previous update marker could not be read",
        )
    })?;
    if !fstat.is_file() {
        return Err(AppUpdateError::new(
            "app_update_install_marker_read_failed",
            "the previous update marker is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(AppUpdateError::new(
                "app_update_install_marker_read_failed",
                "the previous update marker changed while opening",
            ));
        }
    }
    if fstat.len() > MAX_PENDING_INSTALL_MARKER_BYTES as u64 {
        return Err(AppUpdateError::new(
            "app_update_install_marker_invalid",
            "the previous update marker exceeds the maximum allowed size",
        ));
    }

    let mut bytes =
        Vec::with_capacity((fstat.len() as usize).min(MAX_PENDING_INSTALL_MARKER_BYTES));
    file.take((MAX_PENDING_INSTALL_MARKER_BYTES as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| {
            AppUpdateError::new(
                "app_update_install_marker_read_failed",
                "the previous update marker could not be read",
            )
        })?;
    if bytes.len() > MAX_PENDING_INSTALL_MARKER_BYTES {
        return Err(AppUpdateError::new(
            "app_update_install_marker_invalid",
            "the previous update marker exceeds the maximum allowed size",
        ));
    }
    Ok(Some(bytes))
}

fn inspect_regular_backup(path: &Path) -> AppUpdateResult<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.file_type().is_file() => Ok(true),
        Ok(_) => Err(AppUpdateError::new(
            "app_update_backup_invalid",
            "the previous application backup is not a regular file",
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(AppUpdateError::new(
            "app_update_backup_cleanup_failed",
            "the previous application backup could not be inspected",
        )),
    }
}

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
        let Some(bytes) = read_pending_install_marker(&marker_path)? else {
            return Ok(());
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
        let mut backup_is_regular = inspect_regular_backup(&marker.backup)?;
        let target_missing = matches!(
            fs::symlink_metadata(&marker.target),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        if marker.version != current_version && backup_is_regular {
            if target_missing {
                fs::rename(&marker.backup, &marker.target).map_err(|_| {
                    AppUpdateError::new(
                        "app_update_backup_restore_failed",
                        "the previous application backup could not be restored",
                    )
                })?;
                if let Some(parent) = marker.target.parent() {
                    sync_directory(parent)?;
                }
            } else {
                fs::remove_file(&marker.backup).map_err(|_| {
                    AppUpdateError::new(
                        "app_update_backup_cleanup_failed",
                        "the incomplete application backup could not be removed",
                    )
                })?;
            }
            backup_is_regular = false;
        }
        if backup_is_regular {
            fs::remove_file(&marker.backup).map_err(|_| {
                AppUpdateError::new(
                    "app_update_backup_cleanup_failed",
                    "the previous application backup could not be removed",
                )
            })?;
        }
        if !fs::symlink_metadata(&marker_path)
            .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_file())
        {
            return Err(AppUpdateError::new(
                "app_update_install_marker_cleanup_failed",
                "the completed update marker is not a regular file",
            ));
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

#[cfg(any(target_os = "windows", test))]
const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn validate_installer_launch_path(path: &Path) -> AppUpdateResult<()> {
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.is_empty() || bytes.iter().any(u8::is_ascii_control) {
        return Err(AppUpdateError::new(
            "app_update_system_installer_launch_failed",
            "the system installer path is invalid",
        ));
    }
    Ok(())
}

fn configure_detached_stdio(command: &mut Command) {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
}

#[cfg(any(target_os = "macos", test))]
fn build_macos_system_installer_command(path: &Path) -> AppUpdateResult<Command> {
    validate_installer_launch_path(path)?;
    let mut command = Command::new("open");
    command.arg(path);
    configure_detached_stdio(&mut command);
    Ok(command)
}

#[cfg(any(target_os = "windows", test))]
fn build_windows_system_installer_command(path: &Path) -> AppUpdateResult<Command> {
    validate_installer_launch_path(path)?;
    // Invoke `rundll32.exe url.dll,FileProtocolHandler <path>` directly instead
    // of `cmd /C start "" <path>` so shell metacharacters (`&`, `|`, `^`,
    // `%VAR%`, spaces, parentheses) in installer paths are never interpreted by
    // `cmd.exe`.
    let mut command = Command::new("rundll32.exe");
    command.arg("url.dll,FileProtocolHandler").arg(path);
    configure_detached_stdio(&mut command);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(WINDOWS_CREATE_NO_WINDOW);
    }
    Ok(command)
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn build_unix_system_installer_command(path: &Path) -> AppUpdateResult<Command> {
    validate_installer_launch_path(path)?;
    let mut command = Command::new("xdg-open");
    command.arg(path);
    #[cfg(all(unix, not(target_os = "macos")))]
    sanitize_appimage_env_for_host_launcher(&mut command);
    configure_detached_stdio(&mut command);
    Ok(command)
}

fn launch_system_installer(path: &Path) -> AppUpdateResult<()> {
    #[cfg(target_os = "macos")]
    let mut command = build_macos_system_installer_command(path)?;
    #[cfg(target_os = "windows")]
    let mut command = build_windows_system_installer_command(path)?;
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = build_unix_system_installer_command(path)?;
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = path;
        return Err(AppUpdateError::new(
            "app_update_system_installer_launch_failed",
            "the system installer could not be opened",
        ));
    }
    match command.spawn() {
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

static INSTALL_MARKER_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn create_unique_marker_temp(path: &Path, file_name: &str) -> std::io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = INSTALL_MARKER_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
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
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary marker file for {}",
            path.display()
        ),
    ))
}

fn rename_marker_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_json_atomic(path: &Path, value: &impl Serialize) -> AppUpdateResult<()> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            AppUpdateError::new(
                "app_update_install_marker_write_failed",
                "the update recovery marker could not be written",
            )
        })?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|_| {
            AppUpdateError::new(
                "app_update_install_marker_write_failed",
                "the update recovery marker could not be written",
            )
        })?;
    }
    let bytes = serde_json::to_vec(value).map_err(|_| {
        AppUpdateError::new(
            "app_update_install_marker_invalid",
            "the update recovery marker could not be encoded",
        )
    })?;
    let (temporary, mut file) = create_unique_marker_temp(path, &file_name).map_err(|_| {
        AppUpdateError::new(
            "app_update_install_marker_write_failed",
            "the update recovery marker could not be written",
        )
    })?;
    if file.write_all(&bytes).is_err() {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(AppUpdateError::new(
            "app_update_install_marker_write_failed",
            "the update recovery marker could not be written",
        ));
    }
    if file.sync_all().is_err() {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(AppUpdateError::new(
            "app_update_install_sync_failed",
            "the updated application could not be committed to disk",
        ));
    }
    drop(file);
    rename_marker_replacing(&temporary, path).map_err(|_| {
        let _ = fs::remove_file(&temporary);
        AppUpdateError::new(
            "app_update_install_marker_replace_failed",
            "the update recovery marker could not be committed",
        )
    })?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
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

    fn marker_tmp_entries(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .expect("read marker dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(".tmp."))
            })
            .collect()
    }

    #[test]
    fn write_json_atomic_enforces_0600_overwrite_symlink_safety_and_cleanup() {
        let dir = tempdir().expect("tempdir");
        let marker_dir = dir.path().join("updates");
        let marker_path = marker_dir.join(PENDING_INSTALL_FILE);

        let first = PendingInstall {
            version: "0.2.0".to_string(),
            target: PathBuf::from("/opt/vibex/Vibex.AppImage"),
            backup: PathBuf::from("/opt/vibex/.Vibex.AppImage.vibex-backup"),
        };
        write_json_atomic(&marker_path, &first).expect("initial marker write");
        let decoded: PendingInstall =
            serde_json::from_slice(&fs::read(&marker_path).expect("read first marker"))
                .expect("decode first marker");
        assert_eq!(decoded.version, "0.2.0");
        assert!(marker_tmp_entries(&marker_dir).is_empty());
        #[cfg(unix)]
        {
            let mode = fs::metadata(&marker_path)
                .expect("first marker metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "marker file must have 0600 permissions");
        }

        // Atomic overwrite updates marker cleanly.
        let second = PendingInstall {
            version: "0.2.1".to_string(),
            target: first.target.clone(),
            backup: first.backup.clone(),
        };
        write_json_atomic(&marker_path, &second).expect("overwrite marker");
        let decoded: PendingInstall =
            serde_json::from_slice(&fs::read(&marker_path).expect("read second marker"))
                .expect("decode second marker");
        assert_eq!(decoded.version, "0.2.1");
        assert!(marker_tmp_entries(&marker_dir).is_empty());

        // Symlink at target is replaced without modifying the symlink target.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let sentinel = dir.path().join("sentinel.json");
            fs::write(&sentinel, b"sentinel-untouched").expect("write sentinel");
            fs::remove_file(&marker_path).expect("remove marker");
            symlink(&sentinel, &marker_path).expect("create symlink");

            write_json_atomic(&marker_path, &second).expect("atomic replace symlinked marker");
            assert_eq!(
                fs::read(&sentinel).expect("read sentinel"),
                b"sentinel-untouched"
            );
            let meta = fs::symlink_metadata(&marker_path).expect("symlink metadata");
            assert!(meta.file_type().is_file() && !meta.file_type().is_symlink());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        // Blocking directory at target triggers replace failure and cleans up sibling temp files.
        let blocking_dir = marker_dir.join("blocked-marker.json");
        fs::create_dir_all(&blocking_dir).expect("create blocking dir");
        let err = write_json_atomic(&blocking_dir, &second)
            .expect_err("renaming marker over directory must fail");
        assert_eq!(err.code, "app_update_install_marker_replace_failed");
        assert!(
            marker_tmp_entries(&marker_dir).is_empty(),
            "failed rename must clean up sibling .tmp. files"
        );
    }

    #[test]
    #[ignore = "invoked as an isolated subprocess by write_json_atomic_supports_bare_relative_filename"]
    fn write_json_atomic_bare_relative_helper() {
        if std::env::var_os("VIBEX_APP_UPDATE_BARE_RELATIVE_TEST").is_none() {
            return;
        }
        let path = Path::new("pending-install.json");
        assert_eq!(path.parent(), Some(Path::new("")));
        let marker = PendingInstall {
            version: "0.2.2".to_string(),
            target: PathBuf::from("Vibex.AppImage"),
            backup: PathBuf::from(".Vibex.AppImage.vibex-backup"),
        };
        write_json_atomic(path, &marker).expect("bare relative write_json_atomic must succeed");
    }

    #[test]
    fn write_json_atomic_supports_bare_relative_filename() {
        let dir = tempdir().expect("tempdir");
        let output = Command::new(std::env::current_exe().expect("current_exe"))
            .current_dir(dir.path())
            .args([
                "--exact",
                "install::tests::write_json_atomic_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_APP_UPDATE_BARE_RELATIVE_TEST", "1")
            .output()
            .expect("run bare relative helper");
        assert!(
            output.status.success(),
            "bare relative helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let written = dir.path().join("pending-install.json");
        let decoded: PendingInstall =
            serde_json::from_slice(&fs::read(&written).expect("read bare relative marker"))
                .expect("decode bare relative marker");
        assert_eq!(decoded.version, "0.2.2");
        #[cfg(unix)]
        {
            let mode = fs::metadata(&written)
                .expect("bare relative metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(
            marker_tmp_entries(dir.path()).is_empty(),
            "bare relative write must leave no sibling .tmp. files"
        );
    }

    #[test]
    fn windows_system_installer_command_uses_shell_free_rundll32_and_preserves_metacharacters() {
        use std::ffi::OsStr;

        let tricky = Path::new(r"C:\Users\Alice & Bob\%TEMP%\Vibex Setup (0.2.0) | ^installer.exe");
        let command = build_windows_system_installer_command(tricky)
            .expect("valid Windows installer path with shell metacharacters");
        assert_eq!(command.get_program(), OsStr::new("rundll32.exe"));
        let args: Vec<&OsStr> = command.get_args().collect();
        assert_eq!(
            args,
            vec![
                OsStr::new("url.dll,FileProtocolHandler"),
                tricky.as_os_str(),
            ]
        );
        assert_eq!(WINDOWS_CREATE_NO_WINDOW, 0x0800_0000);

        let macos = build_macos_system_installer_command(Path::new("/tmp/Vibex (0.2.0).dmg"))
            .expect("macOS installer command");
        assert_eq!(macos.get_program(), OsStr::new("open"));
        assert_eq!(
            macos.get_args().collect::<Vec<_>>(),
            vec![OsStr::new("/tmp/Vibex (0.2.0).dmg")]
        );

        let unix = build_unix_system_installer_command(Path::new("/tmp/Vibex & Setup.deb"))
            .expect("Unix installer command");
        assert_eq!(unix.get_program(), OsStr::new("xdg-open"));
        assert_eq!(
            unix.get_args().collect::<Vec<_>>(),
            vec![OsStr::new("/tmp/Vibex & Setup.deb")]
        );

        let source = include_str!("install.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("install.rs test module boundary");
        assert!(
            !production.contains("Command::new(\"cmd\")"),
            "Windows installer launcher must not invoke cmd.exe"
        );
    }

    #[test]
    fn system_installer_command_rejects_empty_and_control_char_paths() {
        for bad in [
            "",
            "C:\\Users\\Alice\\setup.exe\nwhoami",
            "C:\\Users\\Alice\\setup.exe\rwhoami",
            "C:\\Users\\Alice\\setup\0.exe",
            "/tmp/installer\x07.deb",
        ] {
            let path = Path::new(bad);
            assert_eq!(
                build_windows_system_installer_command(path)
                    .expect_err("Windows builder must reject invalid path")
                    .code,
                "app_update_system_installer_launch_failed"
            );
            assert_eq!(
                build_macos_system_installer_command(path)
                    .expect_err("macOS builder must reject invalid path")
                    .code,
                "app_update_system_installer_launch_failed"
            );
            assert_eq!(
                build_unix_system_installer_command(path)
                    .expect_err("Unix builder must reject invalid path")
                    .code,
                "app_update_system_installer_launch_failed"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn detached_installer_stdio_configures_null_stdin_stdout_stderr() {
        let dir = tempdir().expect("tempdir");
        let report = dir.path().join("stdio-report.txt");
        let mut command = Command::new("/bin/sh");
        #[cfg(target_os = "linux")]
        let script = format!(
            "printf '%s|%s|%s|%s\\n' \"$(readlink /proc/$$/fd/0)\" \"$(readlink /proc/$$/fd/1)\" \"$(readlink /proc/$$/fd/2)\" \"$(cat)\" > \"{}\"",
            report.display()
        );
        #[cfg(not(target_os = "linux"))]
        let script = format!("printf '%s' \"$(cat)\" > \"{}\"", report.display());
        command.args(["-c", &script]);
        configure_detached_stdio(&mut command);

        let status = command
            .spawn()
            .expect("spawn stdio probe")
            .wait()
            .expect("wait stdio probe");
        assert!(status.success());
        let recorded = fs::read_to_string(&report).expect("read stdio report");
        #[cfg(target_os = "linux")]
        assert_eq!(recorded.trim_end(), "/dev/null|/dev/null|/dev/null|");
        #[cfg(not(target_os = "linux"))]
        assert!(recorded.is_empty());
    }

    #[test]
    fn confirm_current_version_rejects_symlinks_non_regular_and_oversized_markers_and_backups() {
        let directory = tempdir().unwrap();
        let target = directory.path().join("Vibex.AppImage");
        let backup = appimage_backup_path(&target).unwrap();
        let updates = directory.path().join("updates");
        fs::create_dir_all(&updates).unwrap();
        let marker_path = updates.join(PENDING_INSTALL_FILE);
        let installation = Installation {
            kind: InstallationKind::AppImage,
            package: "appimage".to_string(),
            target_path: Some(target.clone()),
        };

        // 1. Directory at pending-install.json must be rejected.
        fs::create_dir_all(&marker_path).unwrap();
        let dir_err = installation
            .confirm_current_version("0.2.0", &updates)
            .unwrap_err();
        assert_eq!(dir_err.code, "app_update_install_marker_read_failed");
        fs::remove_dir(&marker_path).unwrap();

        // 2. Oversized pending-install.json (> 64 KiB) must be rejected without OOM.
        let oversized = File::create(&marker_path).unwrap();
        oversized
            .set_len((MAX_PENDING_INSTALL_MARKER_BYTES as u64) + 1)
            .unwrap();
        drop(oversized);
        let size_err = installation
            .confirm_current_version("0.2.0", &updates)
            .unwrap_err();
        assert_eq!(size_err.code, "app_update_install_marker_invalid");
        fs::remove_file(&marker_path).unwrap();

        // 3. Symlink at pending-install.json must be rejected.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let real_marker = directory.path().join("real-marker.json");
            write_json_atomic(
                &real_marker,
                &PendingInstall {
                    version: "0.2.0".to_string(),
                    target: target.clone(),
                    backup: backup.clone(),
                },
            )
            .unwrap();
            symlink(&real_marker, &marker_path).unwrap();
            let sym_err = installation
                .confirm_current_version("0.2.0", &updates)
                .unwrap_err();
            assert_eq!(sym_err.code, "app_update_install_marker_read_failed");
            fs::remove_file(&marker_path).unwrap();
        }

        // 4. Directory at backup path must be rejected before removal or restore.
        write_json_atomic(
            &marker_path,
            &PendingInstall {
                version: "0.2.0".to_string(),
                target: target.clone(),
                backup: backup.clone(),
            },
        )
        .unwrap();
        fs::create_dir_all(&backup).unwrap();
        let backup_dir_err = installation
            .confirm_current_version("0.2.0", &updates)
            .unwrap_err();
        assert_eq!(backup_dir_err.code, "app_update_backup_invalid");
        assert!(backup.is_dir());
        fs::remove_dir(&backup).unwrap();

        // 5. Symlink at backup path must be rejected without touching the symlink target
        //    in both cleanup (`version == current`) and restore (`version != current`) paths.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = directory.path().join("precious.bin");
            fs::write(&outside, b"keep-me").unwrap();
            symlink(&outside, &backup).unwrap();

            let cleanup_err = installation
                .confirm_current_version("0.2.0", &updates)
                .unwrap_err();
            assert_eq!(cleanup_err.code, "app_update_backup_invalid");
            assert_eq!(fs::read(&outside).unwrap(), b"keep-me");
            assert!(
                fs::symlink_metadata(&backup)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );

            let restore_err = installation
                .confirm_current_version("0.1.0", &updates)
                .unwrap_err();
            assert_eq!(restore_err.code, "app_update_backup_invalid");
            assert_eq!(fs::read(&outside).unwrap(), b"keep-me");
            assert!(
                fs::symlink_metadata(&target)
                    .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
            );
        }
    }
}
