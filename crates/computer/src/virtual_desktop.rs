//! Isolated virtual desktop hosting for computer use.
//!
//! When enabled, the computer-use helper runs its desktop driver inside a
//! dedicated virtual display/desktop instead of the user's active desktop:
//!
//! * **Linux**: spawns a headless `Xvfb` display (default `1280×800×24`), sets
//!   a neutral backdrop when `xsetroot` is available, starts a lightweight
//!   window manager if one is installed, and binds a private `cua-driver`
//!   daemon socket to that `DISPLAY`. Every app the Agent launches stays inside
//!   that virtual display and never steals focus or clutters the user's screen.
//! * **Windows**: creates a dedicated Win32 desktop (`WinSta0\VibexAgentDesktop`)
//!   via `CreateDesktopW`, starts `explorer.exe` and `cua-driver serve` on that
//!   desktop, and provides `PrintWindow`-based desktop compositing and
//!   `PostMessageW` input fallbacks for the non-active desktop.
//! * **Other platforms (macOS)**: returns `Ok(None)` so the helper falls back
//!   cleanly to the host desktop's non-focus-stealing background delivery.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use vibex_core::{ComputerApplication, ComputerScreenshot};

use crate::driver::CuaDriverCli;
use crate::engine::{
    ComputerEngine, EngineActionResult, EngineAgentCursorCommand, EngineAppState,
    EngineCapabilities, EngineClick, EngineCursorHit, EngineDiffObservation, EngineDiffRequest,
    EngineDrag, EnginePressKey, EngineProbe, EngineScroll, EngineSetValue, EngineStateRequest,
    EngineTypeText, EngineVerifyRequest, EngineVerifyResult, EngineZoomRequest,
};
use crate::error::ComputerResult;

/// Default width of the Agent's virtual desktop in pixels.
pub const VIRTUAL_DESKTOP_WIDTH: u32 = 1280;
/// Default height of the Agent's virtual desktop in pixels.
pub const VIRTUAL_DESKTOP_HEIGHT: u32 = 800;

/// Environment variable that asks `--computer-helper` to host an isolated
/// virtual desktop when the platform supports one.
pub const HELPER_VIRTUAL_DESKTOP_ENV: &str = "VIBEX_COMPUTER_VIRTUAL_DESKTOP";
/// Environment variable carrying the directory for the virtual desktop's
/// private driver socket and state files.
pub const HELPER_VIRTUAL_DESKTOP_DIR_ENV: &str = "VIBEX_COMPUTER_VIRTUAL_DESKTOP_DIR";

/// Tag appended to `EngineProbe::engine` when the driver is running inside an
/// isolated virtual desktop so the desktop UI can reflect it cleanly.
pub const VIRTUAL_DESKTOP_ENGINE_TAG: &str = "virtual desktop";

/// An isolated virtual desktop owned by the computer-use helper.
#[derive(Debug)]
pub struct VirtualDesktop {
    label: String,
    socket_path: PathBuf,
    profile_dir: Option<PathBuf>,
    env_overrides: Vec<(String, String)>,
    env_removals: Vec<&'static str>,
    windows_desktop_name: Option<String>,
    #[cfg(target_os = "linux")]
    xvfb: Option<std::process::Child>,
    #[cfg(target_os = "linux")]
    wm: Option<std::process::Child>,
    #[cfg(windows)]
    win32: Option<windows_impl::Win32Desktop>,
}

impl VirtualDesktop {
    /// Starts an isolated virtual desktop for this helper process.
    ///
    /// Returns `Ok(None)` when the current platform or host lacks the required
    /// virtual-display backend so the caller can fall back cleanly to the host
    /// desktop.
    pub fn start(state_dir: &Path) -> Result<Option<Self>, String> {
        #[cfg(target_os = "linux")]
        {
            linux_impl::start(state_dir)
        }
        #[cfg(windows)]
        {
            windows_impl::start(state_dir)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = state_dir;
            Ok(None)
        }
    }

    /// Human-readable display identifier (for diagnostics, e.g. `:97`).
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Private `cua-driver` daemon socket scoped to this virtual desktop.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Isolated profile root for browsers launched inside this virtual desktop.
    pub fn profile_dir(&self) -> Option<&Path> {
        self.profile_dir.as_deref()
    }

    /// Environment variables to inject into `cua-driver`.
    pub fn env_overrides(&self) -> &[(String, String)] {
        &self.env_overrides
    }

    /// Host environment variables to strip before running `cua-driver`.
    pub fn env_removals(&self) -> &[&'static str] {
        &self.env_removals
    }

    /// Win32 desktop name (`WinSta0\...`) when running inside an isolated
    /// Windows desktop.
    pub fn windows_desktop_name(&self) -> Option<&str> {
        self.windows_desktop_name.as_deref()
    }

    /// Applies this virtual desktop's display environment and private socket
    /// to a `CuaDriverCli` instance.
    pub fn configure_driver(&self, mut driver: CuaDriverCli) -> CuaDriverCli {
        driver = driver.with_socket(self.socket_path.clone());
        for key in &self.env_removals {
            driver = driver.without_env(*key);
        }
        for (key, value) in &self.env_overrides {
            driver = driver.with_env(key.clone(), value.clone());
        }
        if let Some(desktop_name) = &self.windows_desktop_name {
            driver = driver.with_windows_desktop(desktop_name.clone());
        }
        driver
    }
}

impl Drop for VirtualDesktop {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        {
            if let Some(mut wm) = self.wm.take() {
                let _ = wm.kill();
                let _ = wm.wait();
            }
            if let Some(mut xvfb) = self.xvfb.take() {
                let _ = xvfb.kill();
                let _ = xvfb.wait();
            }
        }
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

/// Wraps a [`CuaDriverCli`] bound to a [`VirtualDesktop`] so the virtual
/// display stays alive for the lifetime of the engine and Windows gets
/// `PrintWindow` / `PostMessageW` fallbacks on the non-active desktop.
pub struct VirtualDesktopEngine {
    inner: CuaDriverCli,
    desktop: Arc<VirtualDesktop>,
}

impl VirtualDesktopEngine {
    pub fn new(driver: CuaDriverCli, desktop: VirtualDesktop) -> Self {
        let configured = desktop.configure_driver(driver);
        Self {
            inner: configured,
            desktop: Arc::new(desktop),
        }
    }

    pub fn desktop(&self) -> &VirtualDesktop {
        &self.desktop
    }
}

#[async_trait]
impl ComputerEngine for VirtualDesktopEngine {
    async fn probe(&self) -> ComputerResult<EngineProbe> {
        let mut probe = self.inner.probe().await?;
        let tag = format!("{VIRTUAL_DESKTOP_ENGINE_TAG} {}", self.desktop.label());
        probe.engine = Some(match probe.engine {
            Some(existing) if !existing.is_empty() => format!("{existing} · {tag}"),
            _ => tag,
        });
        // On a Linux virtual Xvfb display, the driver is speaking X11 directly
        // even if the user's host desktop is Wayland.
        #[cfg(target_os = "linux")]
        {
            probe.platform = vibex_core::ComputerPlatform::LinuxX11;
        }
        Ok(probe)
    }

    async fn list_apps(&self) -> ComputerResult<Vec<ComputerApplication>> {
        self.inner.list_apps().await
    }

    async fn get_app_state(&self, request: EngineStateRequest) -> ComputerResult<EngineAppState> {
        self.inner.get_app_state(request).await
    }

    async fn click(&self, request: EngineClick) -> ComputerResult<EngineActionResult> {
        let fallback_point = if request.app_id.trim().is_empty() {
            request.point
        } else {
            None
        };
        let button = request.button.clone();
        let click_count = request.click_count;
        match self.inner.click(request).await {
            Ok(result) => Ok(result),
            Err(error) => {
                #[cfg(windows)]
                if let (Some((x, y)), Some(win32)) = (fallback_point, self.desktop.win32.as_ref())
                    && win32.dispatch_click(x, y, &button, click_count)
                {
                    return Ok(EngineActionResult::unverified(
                        vibex_core::ComputerUnverifiedReason::SyntheticInput,
                    ));
                }
                let _ = (fallback_point, button, click_count);
                Err(error)
            }
        }
    }

    async fn type_text(&self, request: EngineTypeText) -> ComputerResult<EngineActionResult> {
        let is_desktop = request.app_id.trim().is_empty();
        let text = request.text.clone();
        match self.inner.type_text(request).await {
            Ok(result) => Ok(result),
            Err(error) => {
                #[cfg(windows)]
                if is_desktop
                    && let Some(win32) = self.desktop.win32.as_ref()
                    && win32.dispatch_text(&text)
                {
                    return Ok(EngineActionResult::unverified(
                        vibex_core::ComputerUnverifiedReason::SyntheticInput,
                    ));
                }
                let _ = (is_desktop, text);
                Err(error)
            }
        }
    }

    async fn set_value(&self, request: EngineSetValue) -> ComputerResult<EngineActionResult> {
        self.inner.set_value(request).await
    }

    async fn press_key(&self, request: EnginePressKey) -> ComputerResult<EngineActionResult> {
        let is_desktop = request.app_id.trim().is_empty();
        let key = request.key.clone();
        match self.inner.press_key(request).await {
            Ok(result) => Ok(result),
            Err(error) => {
                #[cfg(windows)]
                if is_desktop
                    && let Some(win32) = self.desktop.win32.as_ref()
                    && win32.dispatch_key(&key)
                {
                    return Ok(EngineActionResult::unverified(
                        vibex_core::ComputerUnverifiedReason::SyntheticInput,
                    ));
                }
                let _ = (is_desktop, key);
                Err(error)
            }
        }
    }

    async fn scroll(&self, request: EngineScroll) -> ComputerResult<EngineActionResult> {
        let fallback_point = if request.app_id.trim().is_empty() {
            request.point
        } else {
            None
        };
        let delta_y = request.delta_y;
        match self.inner.scroll(request).await {
            Ok(result) => Ok(result),
            Err(error) => {
                #[cfg(windows)]
                if let (Some((x, y)), Some(win32)) = (fallback_point, self.desktop.win32.as_ref())
                    && win32.dispatch_scroll(x, y, delta_y)
                {
                    return Ok(EngineActionResult::unverified(
                        vibex_core::ComputerUnverifiedReason::SyntheticInput,
                    ));
                }
                let _ = (fallback_point, delta_y);
                Err(error)
            }
        }
    }

    async fn screenshot(
        &self,
        app_id: Option<&str>,
        window_id: Option<&str>,
    ) -> ComputerResult<Option<ComputerScreenshot>> {
        let result = self.inner.screenshot(app_id, window_id).await;
        #[cfg(windows)]
        if app_id.is_none()
            && matches!(&result, Ok(None) | Err(_))
            && let Some(win32) = self.desktop.win32.as_ref()
            && let Some(shot) = win32.capture_desktop()
        {
            return Ok(Some(shot));
        }
        result
    }

    async fn release_all_keys(&self) -> ComputerResult<()> {
        self.inner.release_all_keys().await
    }

    async fn user_activity_age_ms(&self) -> ComputerResult<Option<i64>> {
        self.inner.user_activity_age_ms().await
    }

    async fn launch_app(&self, app_id: &str) -> ComputerResult<ComputerApplication> {
        #[cfg(target_os = "linux")]
        let app = {
            let app = self
                .inner
                .launch_app_in_virtual_desktop(
                    app_id,
                    self.desktop.profile_dir(),
                    VIRTUAL_DESKTOP_WIDTH,
                    VIRTUAL_DESKTOP_HEIGHT,
                )
                .await?;
            self.inner
                .fit_window_to_desktop(app.pid, VIRTUAL_DESKTOP_WIDTH, VIRTUAL_DESKTOP_HEIGHT)
                .await;
            app
        };
        #[cfg(windows)]
        let app = self
            .inner
            .launch_app_in_virtual_desktop(
                app_id,
                self.desktop.profile_dir(),
                VIRTUAL_DESKTOP_WIDTH,
                VIRTUAL_DESKTOP_HEIGHT,
            )
            .await?;
        #[cfg(not(any(target_os = "linux", windows)))]
        let app = self.inner.launch_app(app_id).await?;
        Ok(app)
    }

    async fn kill_app(&self, app_id: &str) -> ComputerResult<()> {
        self.inner.kill_app(app_id).await
    }

    async fn release_idle_resources(&self) -> ComputerResult<bool> {
        self.inner.release_idle_resources().await
    }

    async fn capabilities(&self) -> EngineCapabilities {
        self.inner.capabilities().await
    }

    async fn drag(&self, request: EngineDrag) -> ComputerResult<EngineActionResult> {
        self.inner.drag(request).await
    }

    async fn zoom_region(
        &self,
        request: EngineZoomRequest,
    ) -> ComputerResult<Option<ComputerScreenshot>> {
        self.inner.zoom_region(request).await
    }

    async fn observe_diff(
        &self,
        request: EngineDiffRequest,
    ) -> ComputerResult<EngineDiffObservation> {
        self.inner.observe_diff(request).await
    }

    async fn cursor_position(&self) -> ComputerResult<Option<(f64, f64)>> {
        self.inner.cursor_position().await
    }

    async fn ax_hit_test(&self, point: (f64, f64)) -> ComputerResult<EngineCursorHit> {
        self.inner.ax_hit_test(point).await
    }

    async fn set_agent_cursor(&self, command: EngineAgentCursorCommand) -> ComputerResult<()> {
        self.inner.set_agent_cursor(command).await
    }

    async fn verify_state(
        &self,
        request: EngineVerifyRequest,
    ) -> ComputerResult<EngineVerifyResult> {
        self.inner.verify_state(request).await
    }
}

#[allow(dead_code)]
fn bmp_layout(width: u32, height: u32) -> (usize, usize, usize, u32, u32) {
    let row_stride = ((width as usize).saturating_mul(3).saturating_add(3)) & !3;
    let pixel_bytes = row_stride.saturating_mul(height as usize);
    let file_size = 54usize.saturating_add(pixel_bytes);
    let file_size_u32 = u32::try_from(file_size).unwrap_or(u32::MAX);
    let pixel_bytes_u32 = u32::try_from(pixel_bytes).unwrap_or(u32::MAX);
    (
        row_stride,
        pixel_bytes,
        file_size,
        file_size_u32,
        pixel_bytes_u32,
    )
}

/// Encodes bottom-up 24-bit BGR pixel rows (each row padded to a 4-byte
/// stride) into an uncompressed Windows BMP container (`image/bmp`).
#[allow(dead_code)]
pub(crate) fn encode_bgr24_bmp(width: u32, height: u32, padded_bgr_rows: &[u8]) -> Vec<u8> {
    let (_row_stride, pixel_bytes, file_size, file_size_u32, pixel_bytes_u32) =
        bmp_layout(width, height);
    let mut out = Vec::with_capacity(file_size);
    // BITMAPFILEHEADER (14 bytes)
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_size_u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    // BITMAPINFOHEADER (40 bytes)
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&24u16.to_le_bytes()); // bpp
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&pixel_bytes_u32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes()); // ~72 DPI
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    let copy_len = padded_bgr_rows.len().min(pixel_bytes);
    out.extend_from_slice(&padded_bgr_rows[..copy_len]);
    if copy_len < pixel_bytes {
        out.resize(file_size, 0);
    }
    out
}

#[cfg(target_os = "linux")]
mod linux_impl {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const DISPLAY_START: u32 = 89;
    const DISPLAY_END: u32 = 120;
    const MAX_XVFB_BIND_ATTEMPTS: usize = 4;
    const XSETROOT_TIMEOUT: Duration = Duration::from_secs(2);
    const LIGHTWEIGHT_WMS: &[&str] = &[
        "openbox",
        "fluxbox",
        "xfwm4",
        "metacity",
        "icewm",
        "matchbox-window-manager",
    ];

    pub(super) fn build_xvfb_command(xvfb_path: &Path, display: &str, screen: &str) -> Command {
        let mut xvfb_command = Command::new(xvfb_path);
        vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut xvfb_command);
        xvfb_command
            .args([
                display,
                "-screen",
                "0",
                screen,
                "-ac",
                "+extension",
                "GLX",
                "+render",
                "-noreset",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        xvfb_command
    }

    pub(super) fn build_xsetroot_command(xsetroot_path: &Path, display: &str) -> Command {
        let mut xsetroot_command = Command::new(xsetroot_path);
        vibex_core::process_environment::sanitize_inherited_appimage_environment(
            &mut xsetroot_command,
        );
        xsetroot_command
            .args(["-solid", "#18181b"])
            .env("DISPLAY", display)
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        xsetroot_command
    }

    pub(super) fn build_wm_command(wm_path: &Path, display: &str) -> Command {
        let mut wm_command = Command::new(wm_path);
        vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut wm_command);
        wm_command
            .env("DISPLAY", display)
            .env("XDG_SESSION_TYPE", "x11")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        wm_command
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_xvfb_on_free_display<FSpawn, FReady>(
        start: u32,
        end: u32,
        max_attempts: usize,
        is_free: impl Fn(u32) -> bool,
        mut spawn_xvfb: FSpawn,
        mut is_ready: FReady,
        ready_timeout: Duration,
        poll_interval: Duration,
    ) -> Result<(u32, std::process::Child), String>
    where
        FSpawn: FnMut(u32) -> Result<std::process::Child, String>,
        FReady: FnMut(u32) -> bool,
    {
        let mut last_error: Option<String> = None;
        for display_num in (start..=end)
            .filter(|&display_num| is_free(display_num))
            .take(max_attempts)
        {
            let display = format!(":{display_num}");
            let mut xvfb = spawn_xvfb(display_num)?;
            let deadline = Instant::now() + ready_timeout;
            let mut early_exit_error = None;
            loop {
                if let Ok(Some(status)) = xvfb.try_wait() {
                    let _ = xvfb.wait();
                    early_exit_error = Some(format!("Xvfb exited early on {display} ({status})"));
                    break;
                }
                if is_ready(display_num) {
                    if let Ok(Some(status)) = xvfb.try_wait() {
                        let _ = xvfb.wait();
                        early_exit_error =
                            Some(format!("Xvfb exited early on {display} ({status})"));
                    }
                    break;
                }
                if Instant::now() >= deadline {
                    let _ = xvfb.kill();
                    let _ = xvfb.wait();
                    return Err(format!("timed out waiting for Xvfb socket on {display}"));
                }
                std::thread::sleep(poll_interval);
            }
            if let Some(error) = early_exit_error {
                last_error = Some(error);
                continue;
            }
            return Ok((display_num, xvfb));
        }

        Err(last_error.unwrap_or_else(|| "no free X11 display number found for Xvfb".to_string()))
    }

    pub(super) fn prepare_private_state_dir(state_dir: &Path) -> Result<(), String> {
        use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};

        // SAFETY: `geteuid` has no preconditions and returns the effective UID.
        let euid = unsafe { libc::geteuid() };

        match std::fs::symlink_metadata(state_dir) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "refusing to use symlinked virtual desktop directory: {}",
                        state_dir.display()
                    ));
                }
                if !meta.is_dir() {
                    return Err(format!(
                        "virtual desktop state path is not a directory: {}",
                        state_dir.display()
                    ));
                }
                if meta.uid() != euid {
                    return Err(format!(
                        "refusing to use virtual desktop directory owned by uid {} (expected {}): {}",
                        meta.uid(),
                        euid,
                        state_dir.display()
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                builder.recursive(true).mode(0o700);
                builder.create(state_dir).map_err(|error| {
                    format!("failed to prepare virtual desktop directory: {error}")
                })?;
            }
            Err(error) => {
                return Err(format!(
                    "failed to inspect virtual desktop directory: {error}"
                ));
            }
        }

        let meta = std::fs::symlink_metadata(state_dir)
            .map_err(|error| format!("failed to verify virtual desktop directory: {error}"))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to use symlinked virtual desktop directory: {}",
                state_dir.display()
            ));
        }
        if !meta.is_dir() {
            return Err(format!(
                "virtual desktop state path is not a directory: {}",
                state_dir.display()
            ));
        }
        if meta.uid() != euid {
            return Err(format!(
                "refusing to use virtual desktop directory owned by uid {} (expected {}): {}",
                meta.uid(),
                euid,
                state_dir.display()
            ));
        }
        std::fs::set_permissions(state_dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("failed to secure virtual desktop directory: {error}"))?;
        Ok(())
    }

    pub(super) fn run_command_bounded(
        mut command: Command,
        timeout: Duration,
    ) -> Option<std::process::ExitStatus> {
        let mut child = command.spawn().ok()?;
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }

    pub(super) fn start(state_dir: &Path) -> Result<Option<VirtualDesktop>, String> {
        let Some(xvfb_path) = lookup_on_path("Xvfb") else {
            return Ok(None);
        };
        prepare_private_state_dir(state_dir)?;
        let screen = format!("{VIRTUAL_DESKTOP_WIDTH}x{VIRTUAL_DESKTOP_HEIGHT}x24");
        let (display_num, xvfb) = start_xvfb_on_free_display(
            DISPLAY_START,
            DISPLAY_END,
            MAX_XVFB_BIND_ATTEMPTS,
            is_display_free,
            |display_num| {
                let display = format!(":{display_num}");
                let xvfb_command = build_xvfb_command(&xvfb_path, &display, &screen);
                vibex_core::process_environment::spawn_std_command_with_parent_death_signal(
                    xvfb_command,
                )
                .map_err(|error| format!("failed to start Xvfb on {display}: {error}"))
            },
            |display_num| Path::new(&format!("/tmp/.X11-unix/X{display_num}")).exists(),
            Duration::from_secs(3),
            Duration::from_millis(40),
        )?;
        let display = format!(":{display_num}");

        // Paint a clean dark slate backdrop so an empty virtual desktop looks
        // intentional inside the preview window.
        if let Some(xsetroot) = lookup_on_path("xsetroot") {
            let _ = run_command_bounded(
                build_xsetroot_command(&xsetroot, &display),
                XSETROOT_TIMEOUT,
            );
        }

        // Start a lightweight window manager when one is installed so launched
        // apps get decorations, stacking, and EWMH active-window tracking.
        let wm = LIGHTWEIGHT_WMS.iter().find_map(|name| {
            let path = lookup_on_path(name)?;
            let wm_command = build_wm_command(&path, &display);
            vibex_core::process_environment::spawn_std_command_with_parent_death_signal(wm_command)
                .ok()
        });

        let socket_path = state_dir.join(format!("cua-vdesk-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket_path);
        let profile_dir = state_dir.join("profiles");

        Ok(Some(VirtualDesktop {
            label: display.clone(),
            socket_path,
            profile_dir: Some(profile_dir),
            env_overrides: vec![
                ("DISPLAY".to_string(), display),
                ("XDG_SESSION_TYPE".to_string(), "x11".to_string()),
                ("GDK_BACKEND".to_string(), "x11".to_string()),
                ("QT_QPA_PLATFORM".to_string(), "xcb".to_string()),
                (
                    "ELECTRON_OZONE_PLATFORM_HINT".to_string(),
                    "x11".to_string(),
                ),
                ("OZONE_PLATFORM".to_string(), "x11".to_string()),
                ("MOZ_ENABLE_WAYLAND".to_string(), "0".to_string()),
                ("MOZ_NO_REMOTE".to_string(), "1".to_string()),
            ],
            env_removals: vec![
                "WAYLAND_DISPLAY",
                vibex_core::ComputerPlatform::wayland_opt_in_variable(),
            ],
            windows_desktop_name: None,
            xvfb: Some(xvfb),
            wm,
        }))
    }

    fn is_display_free(display_num: u32) -> bool {
        !Path::new(&format!("/tmp/.X11-unix/X{display_num}")).exists()
            && !Path::new(&format!("/tmp/.X{display_num}-lock")).exists()
    }

    fn lookup_on_path(command: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join(command))
            .find(|candidate| candidate.is_file())
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use base64::Engine as _;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    const DESKTOP_SHORT_NAME: &str = "VibexAgentDesktop";
    const DESKTOP_FULL_NAME: &str = "WinSta0\\VibexAgentDesktop";
    const GENERIC_ALL: u32 = 0x1000_0000;
    const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
    const DIB_RGB_COLORS: u32 = 0;
    const SRCCOPY: u32 = 0x00CC_0020;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_RBUTTONDOWN: u32 = 0x0204;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_MBUTTONDOWN: u32 = 0x0207;
    const WM_MBUTTONUP: u32 = 0x0208;
    const WM_MOUSEWHEEL: u32 = 0x020A;
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const WM_CHAR: u32 = 0x0102;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct StartupInfoW {
        cb: u32,
        lp_reserved: *mut u16,
        lp_desktop: *mut u16,
        lp_title: *mut u16,
        dw_x: u32,
        dw_y: u32,
        dw_x_size: u32,
        dw_y_size: u32,
        dw_x_count_chars: u32,
        dw_y_count_chars: u32,
        dw_fill_attribute: u32,
        dw_flags: u32,
        w_show_window: u16,
        cb_reserved2: u16,
        lp_reserved2: *mut u8,
        h_std_input: Handle,
        h_std_output: Handle,
        h_std_error: Handle,
    }

    #[repr(C)]
    struct ProcessInformation {
        h_process: Handle,
        h_thread: Handle,
        dw_process_id: u32,
        dw_thread_id: u32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateDesktopW(
            lpsz_desktop: *const u16,
            lpsz_device: *const u16,
            p_devmode: *const c_void,
            dw_flags: u32,
            dw_desired_access: u32,
            lpsa: *const c_void,
        ) -> Handle;
        fn CloseDesktop(h_desktop: Handle) -> i32;
        fn SetThreadDesktop(h_desktop: Handle) -> i32;
        fn EnumDesktopWindows(
            h_desktop: Handle,
            lpfn: unsafe extern "system" fn(Handle, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn IsWindowVisible(h_wnd: Handle) -> i32;
        fn IsIconic(h_wnd: Handle) -> i32;
        fn GetWindowRect(h_wnd: Handle, lp_rect: *mut Rect) -> i32;
        fn PrintWindow(h_wnd: Handle, hdc_blt: Handle, n_flags: u32) -> i32;
        fn GetDC(h_wnd: Handle) -> Handle;
        fn ReleaseDC(h_wnd: Handle, hdc: Handle) -> i32;
        fn FillRect(hdc: Handle, lprc: *const Rect, hbr: Handle) -> i32;
        fn WindowFromPoint(point: Point) -> Handle;
        fn ScreenToClient(h_wnd: Handle, lp_point: *mut Point) -> i32;
        fn PostMessageW(h_wnd: Handle, msg: u32, w_param: usize, l_param: isize) -> i32;
        fn GetForegroundWindow() -> Handle;
        fn SetForegroundWindow(h_wnd: Handle) -> i32;
        fn GetSystemMetrics(n_index: i32) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: Handle) -> Handle;
        fn CreateCompatibleBitmap(hdc: Handle, cx: i32, cy: i32) -> Handle;
        fn SelectObject(hdc: Handle, h: Handle) -> Handle;
        fn DeleteObject(ho: Handle) -> i32;
        fn DeleteDC(hdc: Handle) -> i32;
        fn BitBlt(
            hdc: Handle,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            hdc_src: Handle,
            x1: i32,
            y1: i32,
            rop: u32,
        ) -> i32;
        fn CreateSolidBrush(color: u32) -> Handle;
        fn GetDIBits(
            hdc: Handle,
            hbm: Handle,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut c_void,
            lpbmi: *mut BitmapInfoHeader,
            usage: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateProcessW(
            lp_application_name: *const u16,
            lp_command_line: *mut u16,
            lp_process_attributes: *const c_void,
            lp_thread_attributes: *const c_void,
            b_inherit_handles: i32,
            dw_creation_flags: u32,
            lp_environment: *const c_void,
            lp_current_directory: *const u16,
            lp_startup_info: *const StartupInfoW,
            lp_process_information: *mut ProcessInformation,
        ) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
    }

    #[derive(Debug)]
    pub(super) struct Win32Desktop {
        handle: usize,
        width: u32,
        height: u32,
    }

    impl Drop for Win32Desktop {
        fn drop(&mut self) {
            if self.handle != 0 {
                unsafe {
                    CloseDesktop(self.handle as Handle);
                }
            }
        }
    }

    fn wide_null(text: &str) -> Vec<u16> {
        std::ffi::OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub(crate) fn spawn_on_desktop(
        desktop_name: &str,
        command_line: &str,
        hide_console: bool,
    ) -> Option<u32> {
        let mut desktop_w = wide_null(desktop_name);
        let mut cmd_w = wide_null(command_line);
        let si = StartupInfoW {
            cb: std::mem::size_of::<StartupInfoW>() as u32,
            lp_reserved: std::ptr::null_mut(),
            lp_desktop: desktop_w.as_mut_ptr(),
            lp_title: std::ptr::null_mut(),
            dw_x: 0,
            dw_y: 0,
            dw_x_size: 0,
            dw_y_size: 0,
            dw_x_count_chars: 0,
            dw_y_count_chars: 0,
            dw_fill_attribute: 0,
            dw_flags: 0,
            w_show_window: 0,
            cb_reserved2: 0,
            lp_reserved2: std::ptr::null_mut(),
            h_std_input: std::ptr::null_mut(),
            h_std_output: std::ptr::null_mut(),
            h_std_error: std::ptr::null_mut(),
        };
        let mut pi = ProcessInformation {
            h_process: std::ptr::null_mut(),
            h_thread: std::ptr::null_mut(),
            dw_process_id: 0,
            dw_thread_id: 0,
        };
        let flags = if hide_console { CREATE_NO_WINDOW } else { 0 };
        let ok = unsafe {
            CreateProcessW(
                std::ptr::null(),
                cmd_w.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                flags,
                std::ptr::null(),
                std::ptr::null(),
                &si,
                &mut pi,
            )
        };
        if ok == 0 {
            return None;
        }
        let pid = pi.dw_process_id;
        unsafe {
            if !pi.h_thread.is_null() {
                CloseHandle(pi.h_thread);
            }
            if !pi.h_process.is_null() {
                CloseHandle(pi.h_process);
            }
        }
        Some(pid)
    }

    pub(super) fn start(state_dir: &Path) -> Result<Option<VirtualDesktop>, String> {
        std::fs::create_dir_all(state_dir)
            .map_err(|error| format!("failed to prepare virtual desktop directory: {error}"))?;
        let name_w = wide_null(DESKTOP_SHORT_NAME);
        let hdesk = unsafe {
            CreateDesktopW(
                name_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                GENERIC_ALL,
                std::ptr::null(),
            )
        };
        if hdesk.is_null() {
            return Ok(None);
        }

        // Launch explorer.exe on the isolated desktop so it has its own shell,
        // wallpaper, icons, and taskbar without touching the user's desktop.
        let _ = spawn_on_desktop(DESKTOP_FULL_NAME, "explorer.exe", false);

        let width = unsafe { GetSystemMetrics(0) }.max(VIRTUAL_DESKTOP_WIDTH as i32) as u32;
        let height = unsafe { GetSystemMetrics(1) }.max(VIRTUAL_DESKTOP_HEIGHT as i32) as u32;
        let socket_path = state_dir.join(format!("cua-vdesk-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket_path);
        let profile_dir = state_dir.join("profiles");

        Ok(Some(VirtualDesktop {
            label: DESKTOP_SHORT_NAME.to_string(),
            socket_path,
            profile_dir: Some(profile_dir),
            env_overrides: Vec::new(),
            env_removals: Vec::new(),
            windows_desktop_name: Some(DESKTOP_FULL_NAME.to_string()),
            win32: Some(Win32Desktop {
                handle: hdesk as usize,
                width,
                height,
            }),
        }))
    }

    unsafe extern "system" fn collect_windows(hwnd: Handle, l_param: isize) -> i32 {
        let list = unsafe { &mut *(l_param as *mut Vec<Handle>) };
        if unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 } {
            list.push(hwnd);
        }
        1
    }

    impl Win32Desktop {
        pub(super) fn capture_desktop(&self) -> Option<ComputerScreenshot> {
            let hdesk = self.handle;
            let width = self.width;
            let height = self.height;
            std::thread::spawn(move || capture_on_thread(hdesk as Handle, width, height))
                .join()
                .ok()
                .flatten()
        }

        pub(super) fn dispatch_click(
            &self,
            x: f64,
            y: f64,
            button: &str,
            click_count: u32,
        ) -> bool {
            let hdesk = self.handle;
            let button = button.to_string();
            let px = x.round() as i32;
            let py = y.round() as i32;
            std::thread::spawn(move || unsafe {
                if SetThreadDesktop(hdesk as Handle) == 0 {
                    return false;
                }
                let pt = Point { x: px, y: py };
                let hwnd = WindowFromPoint(pt);
                if hwnd.is_null() {
                    return false;
                }
                SetForegroundWindow(hwnd);
                let mut client = pt;
                ScreenToClient(hwnd, &mut client);
                let lparam =
                    ((client.y as u16 as usize) << 16 | (client.x as u16 as usize)) as isize;
                let (down, up, dbl) = match button.as_str() {
                    "right" => (WM_RBUTTONDOWN, WM_RBUTTONUP, WM_RBUTTONDOWN),
                    "middle" => (WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MBUTTONDOWN),
                    _ => (WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK),
                };
                PostMessageW(hwnd, down, 1, lparam);
                PostMessageW(hwnd, up, 0, lparam);
                if click_count >= 2 {
                    PostMessageW(hwnd, dbl, 1, lparam);
                    PostMessageW(hwnd, up, 0, lparam);
                }
                true
            })
            .join()
            .unwrap_or(false)
        }

        pub(super) fn dispatch_scroll(&self, x: f64, y: f64, delta_y: f64) -> bool {
            let hdesk = self.handle;
            let px = x.round() as i32;
            let py = y.round() as i32;
            std::thread::spawn(move || unsafe {
                if SetThreadDesktop(hdesk as Handle) == 0 {
                    return false;
                }
                let pt = Point { x: px, y: py };
                let hwnd = WindowFromPoint(pt);
                if hwnd.is_null() {
                    return false;
                }
                let wheel = if delta_y >= 0.0 { -120i16 } else { 120i16 };
                let wparam = (wheel as u16 as usize) << 16;
                let lparam = ((py as u16 as usize) << 16 | (px as u16 as usize)) as isize;
                PostMessageW(hwnd, WM_MOUSEWHEEL, wparam, lparam);
                true
            })
            .join()
            .unwrap_or(false)
        }

        pub(super) fn dispatch_text(&self, text: &str) -> bool {
            let hdesk = self.handle;
            let chars: Vec<u16> = text.encode_utf16().collect();
            std::thread::spawn(move || unsafe {
                if SetThreadDesktop(hdesk as Handle) == 0 {
                    return false;
                }
                let hwnd = GetForegroundWindow();
                if hwnd.is_null() {
                    return false;
                }
                for unit in chars {
                    PostMessageW(hwnd, WM_CHAR, unit as usize, 0);
                }
                true
            })
            .join()
            .unwrap_or(false)
        }

        pub(super) fn dispatch_key(&self, key: &str) -> bool {
            let Some(vk) = win32_vk(key) else {
                return false;
            };
            let hdesk = self.handle;
            std::thread::spawn(move || unsafe {
                if SetThreadDesktop(hdesk as Handle) == 0 {
                    return false;
                }
                let hwnd = GetForegroundWindow();
                if hwnd.is_null() {
                    return false;
                }
                PostMessageW(hwnd, WM_KEYDOWN, vk as usize, 0);
                PostMessageW(hwnd, WM_KEYUP, vk as usize, 0);
                true
            })
            .join()
            .unwrap_or(false)
        }
    }

    fn win32_vk(key: &str) -> Option<u16> {
        Some(match key.to_ascii_lowercase().as_str() {
            "enter" | "return" => 0x0D,
            "tab" => 0x09,
            "escape" | "esc" => 0x1B,
            "space" => 0x20,
            "backspace" => 0x08,
            "delete" => 0x2E,
            "left" => 0x25,
            "up" => 0x26,
            "right" => 0x27,
            "down" => 0x28,
            "home" => 0x24,
            "end" => 0x23,
            "pageup" | "page_up" => 0x21,
            "pagedown" | "page_down" => 0x22,
            _ => return None,
        })
    }

    fn capture_on_thread(hdesk: Handle, width: u32, height: u32) -> Option<ComputerScreenshot> {
        unsafe {
            if SetThreadDesktop(hdesk) == 0 {
                return None;
            }
            let mut windows: Vec<Handle> = Vec::new();
            EnumDesktopWindows(
                hdesk,
                collect_windows,
                (&mut windows as *mut Vec<Handle>) as isize,
            );
            let screen_dc = GetDC(std::ptr::null_mut());
            if screen_dc.is_null() {
                return None;
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmp = CreateCompatibleBitmap(screen_dc, width as i32, height as i32);
            let old = SelectObject(mem_dc, bmp);

            // Fill dark slate backdrop.
            let bg_rect = Rect {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            let brush = CreateSolidBrush(0x001b1818);
            FillRect(mem_dc, &bg_rect, brush);
            DeleteObject(brush);

            // Paint bottom-to-top so frontmost windows sit on top.
            for &hwnd in windows.iter().rev() {
                let mut rect = Rect::default();
                if GetWindowRect(hwnd, &mut rect) == 0 {
                    continue;
                }
                let w = rect.right - rect.left;
                let h = rect.bottom - rect.top;
                if w <= 0 || h <= 0 {
                    continue;
                }
                let win_dc = CreateCompatibleDC(screen_dc);
                let win_bmp = CreateCompatibleBitmap(screen_dc, w, h);
                let win_old = SelectObject(win_dc, win_bmp);
                if PrintWindow(hwnd, win_dc, PW_RENDERFULLCONTENT) != 0 {
                    BitBlt(mem_dc, rect.left, rect.top, w, h, win_dc, 0, 0, SRCCOPY);
                }
                SelectObject(win_dc, win_old);
                DeleteObject(win_bmp);
                DeleteDC(win_dc);
            }

            let row_stride = ((width as usize).saturating_mul(3).saturating_add(3)) & !3;
            let mut buffer = vec![0u8; row_stride.saturating_mul(height as usize)];
            let mut bmi = BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: width as i32,
                bi_height: height as i32,
                bi_planes: 1,
                bi_bit_count: 24,
                bi_compression: 0,
                bi_size_image: u32::try_from(buffer.len()).unwrap_or(u32::MAX),
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            };
            let lines = GetDIBits(
                mem_dc,
                bmp,
                0,
                height,
                buffer.as_mut_ptr() as *mut c_void,
                &mut bmi,
                DIB_RGB_COLORS,
            );

            SelectObject(mem_dc, old);
            DeleteObject(bmp);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);

            if lines == 0 {
                return None;
            }
            let bmp_bytes = encode_bgr24_bmp(width, height, &buffer);
            Some(ComputerScreenshot {
                mime_type: "image/bmp".to_string(),
                base64: base64::engine::general_purpose::STANDARD.encode(bmp_bytes),
                width,
                height,
                scale: 1.0,
            })
        }
    }
}

#[cfg(windows)]
pub(crate) fn spawn_windows_daemon_on_desktop(
    desktop_name: &str,
    command_line: &str,
) -> Option<u32> {
    windows_impl::spawn_on_desktop(desktop_name, command_line, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgr24_bmp_header_encodes_valid_dimensions_and_size() {
        // 2x2 image: 2*3=6 bytes/row -> padded to 8 bytes/row => 16 pixel bytes.
        let pixels = vec![0x11u8; 16];
        let bmp = encode_bgr24_bmp(2, 2, &pixels);
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(bmp.len(), 54 + 16);
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()), 70);
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(bmp[28..30].try_into().unwrap()), 24);
    }

    #[test]
    fn bgr24_bmp_avoids_u32_overflow_and_saturates_header_fields() {
        // Widths that overflow `width * 3` in u32 must not panic or wrap when height == 0.
        for width in [u32::MAX, (u32::MAX / 3) + 1] {
            let bmp = encode_bgr24_bmp(width, 0, &[]);
            assert_eq!(bmp.len(), 54);
            assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()), 54);
            assert_eq!(u32::from_le_bytes(bmp[34..38].try_into().unwrap()), 0);
        }

        // Dimensions whose byte count exceeds u32::MAX clamp header fields to u32::MAX.
        let (_stride, pixel_bytes, file_size, file_size_u32, pixel_bytes_u32) =
            bmp_layout(65_536, 65_536);
        assert!(pixel_bytes > u32::MAX as usize);
        assert!(file_size > u32::MAX as usize);
        assert_eq!(file_size_u32, u32::MAX);
        assert_eq!(pixel_bytes_u32, u32::MAX);
    }

    #[test]
    fn linux_virtual_desktop_sanitizes_appimage_env_for_xvfb_xsetroot_and_wm() {
        let source = include_str!("virtual_desktop.rs");
        let prod_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            prod_source
                .matches("sanitize_inherited_appimage_environment")
                .count()
                >= 3,
            "Xvfb, xsetroot, and window manager builders must all sanitize AppImage env"
        );

        #[cfg(target_os = "linux")]
        {
            let xvfb =
                linux_impl::build_xvfb_command(Path::new("/usr/bin/Xvfb"), ":99", "1280x800x24");
            let xsetroot =
                linux_impl::build_xsetroot_command(Path::new("/usr/bin/xsetroot"), ":99");
            let wm = linux_impl::build_wm_command(Path::new("/usr/bin/openbox"), ":99");
            assert_eq!(xvfb.get_program(), "/usr/bin/Xvfb");
            assert_eq!(xsetroot.get_program(), "/usr/bin/xsetroot");
            assert_eq!(wm.get_program(), "/usr/bin/openbox");
            assert!(
                wm.get_envs()
                    .any(|(k, v)| k == "DISPLAY" && v == Some(std::ffi::OsStr::new(":99")))
            );
            assert!(
                wm.get_envs()
                    .any(|(k, v)| k == "WAYLAND_DISPLAY" && v.is_none())
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn xvfb_retries_subsequent_free_display_after_early_exit() {
        use std::process::{Command, Stdio};
        use std::time::Duration;

        let mut attempted = Vec::new();
        let (display_num, mut child) = linux_impl::start_xvfb_on_free_display(
            89,
            95,
            4,
            |d| d != 90,
            |d| {
                attempted.push(d);
                let script = if d == 89 { "exit 1" } else { "sleep 30" };
                Command::new("/bin/sh")
                    .args(["-c", script])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|err| err.to_string())
            },
            |d| d == 91,
            Duration::from_secs(2),
            Duration::from_millis(10),
        )
        .expect("should recover on second free display");

        assert_eq!(attempted, vec![89, 91]);
        assert_eq!(display_num, 91);
        let _ = child.kill();
        let _ = child.wait();

        // Exhausting all attempts reports the early exit error.
        let mut failed_attempts = Vec::new();
        let exhausted = linux_impl::start_xvfb_on_free_display(
            89,
            95,
            4,
            |_| true,
            |d| {
                failed_attempts.push(d);
                Command::new("/bin/sh")
                    .args(["-c", "exit 1"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|err| err.to_string())
            },
            |_| false,
            Duration::from_secs(1),
            Duration::from_millis(10),
        )
        .expect_err("exhausted bind attempts must fail");
        assert_eq!(failed_attempts, vec![89, 90, 91, 92]);
        assert!(exhausted.contains("Xvfb exited early"), "{exhausted}");

        // No free display returns a clear error.
        let no_display = linux_impl::start_xvfb_on_free_display(
            89,
            90,
            4,
            |_| false,
            |_| unreachable!("must not spawn when no display is free"),
            |_| false,
            Duration::from_secs(1),
            Duration::from_millis(10),
        )
        .expect_err("no free display must fail");
        assert!(no_display.contains("no free X11 display"), "{no_display}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_virtual_desktop_starts_and_cleans_up_when_xvfb_is_installed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let desktop = VirtualDesktop::start(dir.path()).expect("start should not fail");
        let Some(desktop) = desktop else {
            return;
        };
        assert!(desktop.label().starts_with(':'));
        assert!(
            desktop
                .env_overrides()
                .iter()
                .any(|(k, v)| k == "DISPLAY" && v == desktop.label())
        );
        assert!(desktop.env_removals().contains(&"WAYLAND_DISPLAY"));
        let display_num = desktop.label().trim_start_matches(':');
        assert!(Path::new(&format!("/tmp/.X11-unix/X{display_num}")).exists());
        drop(desktop);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn prepare_private_state_dir_enforces_0700_and_rejects_symlinks_and_foreign_uid() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let root = tempfile::tempdir().unwrap();

        // 1. Creates a missing directory with 0700 permissions.
        let created = root.path().join("fresh-vdesk");
        linux_impl::prepare_private_state_dir(&created).unwrap();
        let mode = std::fs::symlink_metadata(&created)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);

        // 2. Tightens an existing 0755 directory to 0700.
        let wide = root.path().join("wide-vdesk");
        std::fs::create_dir_all(&wide).unwrap();
        std::fs::set_permissions(&wide, std::fs::Permissions::from_mode(0o755)).unwrap();
        linux_impl::prepare_private_state_dir(&wide).unwrap();
        let tightened = std::fs::symlink_metadata(&wide)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(tightened, 0o700);

        // 3. Rejects symlinks (both live and dangling) and regular files.
        let live_link = root.path().join("live-link");
        symlink(&created, &live_link).unwrap();
        let err = linux_impl::prepare_private_state_dir(&live_link).unwrap_err();
        assert!(
            err.contains("symlink"),
            "expected live symlink rejection error"
        );

        let dangling_link = root.path().join("dangling-link");
        symlink(root.path().join("does-not-exist"), &dangling_link).unwrap();
        let err = linux_impl::prepare_private_state_dir(&dangling_link).unwrap_err();
        assert!(
            err.contains("symlink"),
            "expected dangling symlink rejection error"
        );

        let file_path = root.path().join("not-a-dir");
        std::fs::write(&file_path, b"x").unwrap();
        let err = linux_impl::prepare_private_state_dir(&file_path).unwrap_err();
        assert!(
            err.contains("not a directory"),
            "expected non-directory rejection error"
        );

        // 4. Rejects a foreign-UID directory when running as non-root.
        if unsafe { libc::geteuid() } != 0 {
            let err = linux_impl::prepare_private_state_dir(Path::new("/")).unwrap_err();
            assert!(err.contains("uid"), "expected foreign-uid rejection error");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn run_command_bounded_kills_hung_xsetroot_helper_within_timeout() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let mut fast = Command::new("/bin/sh");
        fast.args(["-c", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let status = linux_impl::run_command_bounded(fast, Duration::from_secs(2))
            .expect("fast command should return exit status");
        assert!(status.success());

        let mut hung = Command::new("/bin/sh");
        hung.args(["-c", "exec sleep 10"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let started = Instant::now();
        let outcome = linux_impl::run_command_bounded(hung, Duration::from_millis(120));
        assert!(outcome.is_none(), "hung command must time out");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "bounded helper took too long: {:?}",
            started.elapsed()
        );
    }
}
