//! Click-through desktop annotation overlay (`BotLiveOverlaySurface`) and
//! Target-Anchored Confirm Pill for Vibex Bot Live Co-Pilot (M2).
//!
//! Renders strictly restrained primitives using GPUI `canvas` + semantic theme
//! tokens (zero raw hex literals):
//! 1. Subtle 2 px shared boundary rim while the live session is active;
//! 2. `live_draw` Guide annotations (`Box`, `Arrow`, `Step`, `Label`);
//! 3. Human laser-circle dashed highlight with 1.5 s fade-out tag;
//! 4. Target-Anchored Confirm Pill positioned 8 px below (or flipped 8 px above)
//!    the target element and strictly clamped inside the display work area.
//!
//! Platform boundaries:
//! - macOS applies `NSWindow::setIgnoresMouseEvents:` for click-through and
//!   `NSWindow::setSharingType: NSWindowSharingNone` so `ScreenCaptureKit` /
//!   `cua-driver` captures never include Vibex HUD surfaces.
//! - Linux X11 applies X SHAPE `ShapeInput` click-through dynamically via
//!   `libX11.so.6` + `libXext.so.6` (zero extra link dependencies; degrades
//!   silently when absent).
//! - Linux Wayland requests `WindowKind::LayerShell(Layer::Overlay)` with
//!   `KeyboardInteractivity::None`; compositors lacking `zwlr_layer_shell_v1`
//!   (such as stock GNOME Mutter) degrade gracefully without error spam.
//! - Windows uses `WindowKind::PopUp` (`WS_EX_TOOLWINDOW | WS_EX_TOPMOST`),
//!   applies `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE` paired with
//!   `SetLayeredWindowAttributes(..., 255, LWA_ALPHA)` so DirectComposition
//!   stays visible while passing clicks through, and keeps
//!   `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` opt-in via
//!   `VIBEX_BOT_LIVE_EXCLUDE_CAPTURE=1` so remote-desktop viewers (ToDesk,
//!   RustDesk, Parsec, RDP) never hide the HUD from the user.

use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use gpui::{
    Bounds, Context, EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, PathBuilder, Render,
    StatefulInteractiveElement as _, Styled as _, Task, Window, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowKind, WindowOptions, canvas, div, fill, outline, point,
    prelude::FluentBuilder as _, px, size,
};
use gpui_component::{ActiveTheme as _, StyledExt as _};
use vibex_backend::BackendFacade;
use vibex_bot_ui::BotSpaceLocale;
use vibex_core::{
    BotAvatarColor, BotId, BotLiveCoPilotEvent, BotLiveCoPilotEventKind, BotLiveCoPilotPhase,
    BotLiveCoPilotSnapshot, BotLiveConfirmRequest, BotLiveConfirmSource, BotLiveOverlayShape,
    BotLivePointerGesture, ComputerRect, ComputerRiskClass, unix_timestamp_ms,
};

pub use vibex_bot_ui::live_pill::{
    CONFIRM_PILL_GAP_PX, CONFIRM_PILL_HEIGHT_PX, CONFIRM_PILL_MARGIN_PX, CONFIRM_PILL_WIDTH_PX,
    compute_confirm_pill_bounds,
};

/// Duration (ms) before the human laser-circle feedback tag fades out cleanly.
pub const CIRCLE_FEEDBACK_DURATION_MS: u64 = 1_500;
/// Default confirm countdown total window (ms) when calculating bar ratio.
const CONFIRM_DEFAULT_DURATION_MS: i64 = 15_000;

#[cfg(target_os = "linux")]
const HYPRCTL_TIMEOUT: Duration = Duration::from_millis(500);
#[cfg(target_os = "linux")]
const MAX_HYPRCTL_STDOUT_BYTES: usize = 2 * 1024 * 1024;
#[cfg(target_os = "linux")]
const HYPRCTL_POLL_INTERVAL: Duration = Duration::from_millis(5);

#[cfg(target_os = "linux")]
fn run_command_bounded(
    program: &std::ffi::OsStr,
    args: &[&str],
    timeout: Duration,
    max_stdout: usize,
) -> Option<Vec<u8>> {
    use std::io::Read as _;
    use std::process::{Command, Stdio};

    let mut command = Command::new(program);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child =
        vibex_core::process_environment::spawn_std_command_with_parent_death_signal(command)
            .ok()?;

    let stdout_reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut captured = Vec::new();
            let _ = (&mut stdout)
                .take(max_stdout as u64)
                .read_to_end(&mut captured);
            // Drain any remaining bytes so large IPC responses never deadlock
            // the child on a full pipe before exiting.
            let _ = std::io::copy(&mut stdout, &mut std::io::sink());
            captured
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(reader) = stdout_reader {
                        let _ = reader.join();
                    }
                    return None;
                }
                let remaining = deadline.saturating_duration_since(now);
                std::thread::sleep(remaining.min(HYPRCTL_POLL_INTERVAL));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(reader) = stdout_reader {
                    let _ = reader.join();
                }
                return None;
            }
        }
    };

    let stdout = stdout_reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if !status.success() {
        return None;
    }
    Some(stdout)
}

#[cfg(target_os = "linux")]
fn run_hyprctl_bounded(args: &[&str], timeout: Duration) -> Option<String> {
    let stdout = run_command_bounded(
        std::ffi::OsStr::new("hyprctl"),
        args,
        timeout,
        MAX_HYPRCTL_STDOUT_BYTES,
    )?;
    String::from_utf8(stdout).ok()
}

/// Returns `true` when running inside a Linux Wayland session.
pub fn is_wayland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var("WAYLAND_DISPLAY")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
            || std::env::var("XDG_SESSION_TYPE")
                .map(|v| v.eq_ignore_ascii_case("wayland"))
                .unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Registers `blur = false, ignore_alpha = 0, no_anim = true` for Vibex's
/// Wayland LayerShell namespaces (`vibex-bot-live-pill`, `vibex-bot-live-overlay`)
/// when running under Hyprland so global wildcard `layerrule = blur` themes
/// never turn transparent full-screen overlays into blurred glass walls.
pub fn ensure_hyprland_layer_rules() {
    #[cfg(target_os = "linux")]
    {
        if !is_wayland_session() {
            return;
        }
        let has_hyprland = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        if !has_hyprland {
            return;
        }
        static APPLIED: std::sync::Once = std::sync::Once::new();
        APPLIED.call_once(|| {
            // Hyprland 0.57+ Lua config runtime (`hyprctl eval`).
            let lua_rule = r#"hl.layer_rule({ match = { namespace = "^vibex-bot-live-(pill|overlay)$" }, blur = false, ignore_alpha = 0, no_anim = true })"#;
            let lua_ok = run_hyprctl_bounded(&["eval", lua_rule], HYPRCTL_TIMEOUT)
                .is_some_and(|stdout| stdout.trim().eq_ignore_ascii_case("ok"));
            if !lua_ok {
                // Classic Hyprland (< 0.57) keyword runtime fallback.
                let _ = run_hyprctl_bounded(
                    &[
                        "--batch",
                        "keyword layerrule unset,^vibex-bot-live-pill$ ; keyword layerrule unset,^vibex-bot-live-overlay$ ; keyword layerrule noanim,^vibex-bot-live-pill$ ; keyword layerrule noanim,^vibex-bot-live-overlay$",
                    ],
                    HYPRCTL_TIMEOUT,
                );
            }
        });
    }
}

/// Exact compositor placement of the current process's main window on Hyprland,
/// used to align Wayland LayerShell SayGo flight animations with the Bot chat
/// header avatar slot across multi-monitor and reserved-bar (Waybar) layouts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HyprlandWindowPlacement {
    /// Main window top-left in monitor-local logical coordinates (`client.at - monitor.origin`).
    pub monitor_local_origin: (f32, f32),
    /// Monitor reserved insets `(left, top, right, bottom)` in logical px.
    pub monitor_reserved: (f32, f32, f32, f32),
    /// Monitor logical size `(width, height)` after scale & rotation transform.
    pub monitor_logical_size: (f32, f32),
    /// Exact `(win_x - layer_x, win_y - layer_y)` when the `vibex-bot-live-pill`
    /// LayerShell surface is already mapped on the same monitor.
    pub layer_relative_origin: Option<(f32, f32)>,
}

impl HyprlandWindowPlacement {
    /// Resolves the main window's top-left origin inside the `vibex-bot-live-pill`
    /// LayerShell surface's local logical coordinate space.
    pub fn resolve_in_layer_surface(&self, surface_size: (f32, f32)) -> (f32, f32) {
        if let Some(exact) = self.layer_relative_origin {
            return exact;
        }
        let (rx, ry, rr, rb) = self.monitor_reserved;
        let (mw, mh) = self.monitor_logical_size;
        let work_w = (mw - rx - rr).max(1.0);
        let work_h = (mh - ry - rb).max(1.0);
        let uses_work_area_x =
            (rx > 0.5 || rr > 0.5) && (surface_size.0 - work_w).abs() < (surface_size.0 - mw).abs();
        let uses_work_area_y =
            (ry > 0.5 || rb > 0.5) && (surface_size.1 - work_h).abs() < (surface_size.1 - mh).abs();
        (
            self.monitor_local_origin.0 - if uses_work_area_x { rx } else { 0.0 },
            self.monitor_local_origin.1 - if uses_work_area_y { ry } else { 0.0 },
        )
    }
}

/// Pure parser for `hyprctl -j clients`, `hyprctl -j monitors`, and optional
/// `hyprctl -j layers` outputs to locate the largest mapped window owned by `pid`.
pub fn parse_hyprland_window_placement(
    clients_json: &str,
    monitors_json: &str,
    layers_json: Option<&str>,
    pid: u32,
) -> Option<HyprlandWindowPlacement> {
    let clients: Vec<serde_json::Value> = serde_json::from_str(clients_json).ok()?;
    let monitors: Vec<serde_json::Value> = serde_json::from_str(monitors_json).ok()?;

    let mut best_client: Option<(&serde_json::Value, f64)> = None;
    for client in &clients {
        let c_pid = client.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if c_pid != pid {
            continue;
        }
        if client.get("mapped").and_then(|v| v.as_bool()) == Some(false)
            || client.get("hidden").and_then(|v| v.as_bool()) == Some(true)
        {
            continue;
        }
        let sw = client
            .get("size")
            .and_then(|v| v.get(0))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let sh = client
            .get("size")
            .and_then(|v| v.get(1))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let area = sw * sh;
        if best_client.is_none_or(|(_, best_area)| area > best_area) {
            best_client = Some((client, area));
        }
    }
    let (client, _) = best_client?;

    let cx = client
        .get("at")
        .and_then(|v| v.get(0))
        .and_then(|v| v.as_f64())? as f32;
    let cy = client
        .get("at")
        .and_then(|v| v.get(1))
        .and_then(|v| v.as_f64())? as f32;
    let client_mon_id = client.get("monitor").and_then(|v| v.as_i64());

    let monitor = client_mon_id
        .and_then(|mid| {
            monitors
                .iter()
                .find(|m| m.get("id").and_then(|v| v.as_i64()) == Some(mid))
        })
        .or_else(|| {
            monitors
                .iter()
                .find(|m| m.get("focused").and_then(|v| v.as_bool()) == Some(true))
        })
        .or_else(|| monitors.first())?;

    let mx = monitor.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let my = monitor.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let raw_w = monitor
        .get("width")
        .and_then(|v| v.as_f64())
        .unwrap_or(1920.0) as f32;
    let raw_h = monitor
        .get("height")
        .and_then(|v| v.as_f64())
        .unwrap_or(1080.0) as f32;
    let scale = (monitor.get("scale").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32).max(0.1);
    let transform = monitor
        .get("transform")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let (rot_w, rot_h) = if transform % 2 == 1 {
        (raw_h, raw_w)
    } else {
        (raw_w, raw_h)
    };
    let monitor_logical_size = (rot_w / scale, rot_h / scale);
    let reserved = monitor.get("reserved");
    let monitor_reserved = (
        reserved
            .and_then(|r| r.get(0))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32,
        reserved
            .and_then(|r| r.get(1))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32,
        reserved
            .and_then(|r| r.get(2))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32,
        reserved
            .and_then(|r| r.get(3))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32,
    );

    let monitor_name = monitor.get("name").and_then(|v| v.as_str());
    let layer_relative_origin = layers_json
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|root| {
            let mon_entry = monitor_name.and_then(|name| root.get(name))?;
            let levels = mon_entry.get("levels")?.as_object()?;
            let mut matched: Option<(f32, f32, bool)> = None;
            for surfaces in levels.values() {
                let Some(arr) = surfaces.as_array() else {
                    continue;
                };
                for surface in arr {
                    let ns = surface
                        .get("namespace")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if ns != "vibex-bot-live-pill" {
                        continue;
                    }
                    let lx = surface.get("x").and_then(|v| v.as_f64())? as f32;
                    let ly = surface.get("y").and_then(|v| v.as_f64())? as f32;
                    let same_pid =
                        surface.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32 == pid;
                    if matched.is_none() || same_pid {
                        matched = Some((cx - lx, cy - ly, same_pid));
                    }
                }
            }
            matched.map(|(x, y, _)| (x, y))
        });

    Some(HyprlandWindowPlacement {
        monitor_local_origin: (cx - mx, cy - my),
        monitor_reserved,
        monitor_logical_size,
        layer_relative_origin,
    })
}

/// Queries Hyprland for the current Vibex process's main window placement when
/// running inside a Hyprland Wayland session (`None` on other compositors/OSes).
pub fn hyprland_process_window_placement() -> Option<HyprlandWindowPlacement> {
    #[cfg(target_os = "linux")]
    {
        if !is_wayland_session() {
            return None;
        }
        let has_hyprland = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        if !has_hyprland {
            return None;
        }
        let clients_str = run_hyprctl_bounded(&["-j", "clients"], HYPRCTL_TIMEOUT)?;
        let monitors_str = run_hyprctl_bounded(&["-j", "monitors"], HYPRCTL_TIMEOUT)?;
        let layers_str = run_hyprctl_bounded(&["-j", "layers"], HYPRCTL_TIMEOUT);
        parse_hyprland_window_placement(
            &clients_str,
            &monitors_str,
            layers_str.as_deref(),
            std::process::id(),
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Builds platform-appropriate [`WindowOptions`] for the transparent,
/// non-focus-stealing live overlay window.
pub fn overlay_window_options(app_id: Option<String>, cx: &gpui::App) -> WindowOptions {
    let primary_bounds = cx
        .primary_display()
        .map(|d| d.bounds())
        .unwrap_or_else(|| Bounds::new(point(px(0.0), px(0.0)), size(px(1440.0), px(900.0))));

    #[cfg(target_os = "linux")]
    let is_wayland = is_wayland_session();
    #[cfg(not(target_os = "linux"))]
    let is_wayland = false;

    if is_wayland {
        ensure_hyprland_layer_rules();
    }

    #[cfg(target_os = "linux")]
    let kind = {
        if is_wayland {
            // Place the full-screen overlay on `Layer::Top` so the interactive
            // Companion Bot Mascot on `Layer::Overlay` always stays strictly above it.
            WindowKind::LayerShell(gpui::layer_shell::LayerShellOptions {
                namespace: "vibex-bot-live-overlay".to_string(),
                layer: gpui::layer_shell::Layer::Top,
                anchor: gpui::layer_shell::Anchor::TOP
                    | gpui::layer_shell::Anchor::BOTTOM
                    | gpui::layer_shell::Anchor::LEFT
                    | gpui::layer_shell::Anchor::RIGHT,
                exclusive_zone: None,
                exclusive_edge: None,
                margin: None,
                keyboard_interactivity: gpui::layer_shell::KeyboardInteractivity::None,
            })
        } else {
            WindowKind::Floating
        }
    };

    #[cfg(target_os = "windows")]
    let kind = WindowKind::PopUp;

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let kind = WindowKind::Floating;

    // Per `zwlr_layer_shell_v1`, full-edge anchored surfaces must pass `(0, 0)`
    // so the compositor configures them to the exact active monitor geometry
    // (including rotated portrait and HiDPI displays).
    let window_bounds = if is_wayland {
        Bounds::new(point(px(0.0), px(0.0)), size(px(0.0), px(0.0)))
    } else {
        primary_bounds
    };

    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(window_bounds)),
        kind,
        titlebar: None,
        window_decorations: Some(WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Transparent,
        focus: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        app_id,
        ..Default::default()
    }
}

/// Whether Vibex should call `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`
/// on Windows Live Co-Pilot HUD surfaces.
///
/// Kept off by default on Windows because `WDA_EXCLUDEFROMCAPTURE` also hides
/// the window from remote-desktop viewers (ToDesk, RustDesk, Parsec, AnyDesk,
/// Sunshine, RDP) and screen recorders, leaving remote users looking at
/// invisible Companion Pill / Confirm Gate windows. Set
/// `VIBEX_BOT_LIVE_EXCLUDE_CAPTURE=1` on a physical local display to opt in.
#[cfg(target_os = "windows")]
fn windows_exclude_capture_opted_in() -> bool {
    std::env::var("VIBEX_BOT_LIVE_EXCLUDE_CAPTURE")
        .ok()
        .is_some_and(|v| {
            let t = v.trim();
            t.eq_ignore_ascii_case("1") || t.eq_ignore_ascii_case("true")
        })
}

/// Excludes a Vibex floating HUD or overlay window from OS screen capture where
/// supported so `cua-driver` never captures Vibex's own UI.
pub fn exclude_window_from_capture(window: &Window) {
    #[cfg(target_os = "windows")]
    {
        if !windows_exclude_capture_opted_in() {
            return;
        }
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
        };

        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
            // SAFETY: valid HWND borrowed from the active GPUI window.
            unsafe {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        macos_native::exclude_ns_window_from_capture(window);
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = window;
    }
}

/// Removes native rectangular window borders, DWM non-client frames, and OS
/// rectangular drop shadows from transparent floating HUD surfaces.
///
/// On Windows 10 (build < 22000) and Windows 11, `gpui-fast-windows` creates
/// `WindowKind::PopUp` with `WS_CAPTION | WS_EX_WINDOWEDGE` (adding
/// `SM_CXFIXEDFRAME` borders on left/right/bottom) and sets
/// `ACCENT_ENABLE_TRANSPARENTGRADIENT` for `Transparent` windows, which leaves
/// a faint 1 px rectangular outline and rectangular DWM shadow around floating
/// mascots and rounded capsules. Converting the HWND to pure `WS_POPUP`,
/// resizing/repositioning the outer HWND to match the exact pre-strip client
/// rect (so the client area does not silently expand by `2 * SM_CXFIXEDFRAME`
/// beyond the fixed `SetWindowRgn` / layout bounds), disabling DWM non-client
/// rendering (`DWMNCRP_DISABLED`), and clearing the accent policy when
/// DirectComposition (`WS_EX_NOREDIRECTIONBITMAP`) is active yields clean
/// per-pixel alpha transparency with zero rectangular box or right-edge clip.
pub fn configure_frameless_transparent_window(window: &Window) {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::{c_char, c_void};

        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::{HWND, POINT, RECT};
        use windows::Win32::Graphics::Dwm::{
            DWMNCRP_DISABLED, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DONOTROUND, DwmSetWindowAttribute,
        };
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetWindowLongPtrW, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
            WS_BORDER, WS_CAPTION, WS_CLIPSIBLINGS, WS_DLGFRAME, WS_EX_CLIENTEDGE,
            WS_EX_DLGMODALFRAME, WS_EX_NOREDIRECTIONBITMAP, WS_EX_STATICEDGE, WS_EX_WINDOWEDGE,
            WS_POPUP, WS_THICKFRAME,
        };

        #[repr(C)]
        struct AccentPolicy {
            accent_state: u32,
            accent_flags: u32,
            gradient_color: u32,
            animation_id: u32,
        }

        #[repr(C)]
        struct WindowCompositionAttribData {
            attrib: u32,
            pv_data: *mut c_void,
            cb_data: usize,
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleHandleA(module_name: *const c_char) -> *mut c_void;
            fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *mut c_void;
        }

        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            let hwnd = HWND(win32.hwnd.get() as *mut c_void);
            // SAFETY: valid HWND borrowed from the active GPUI window.
            unsafe {
                // Capture the exact pre-strip client area & screen origin so
                // stripping `WS_CAPTION | WS_EX_WINDOWEDGE` does not grow the
                // client area by `2 * SM_CXFIXEDFRAME` horizontally and
                // `SM_CYFIXEDFRAME` vertically.
                let mut client_rect = RECT::default();
                let mut client_origin = POINT::default();
                let preserved_client_bounds = GetClientRect(hwnd, &mut client_rect).is_ok()
                    && ClientToScreen(hwnd, &mut client_origin).as_bool()
                    && (client_rect.right - client_rect.left) > 0
                    && (client_rect.bottom - client_rect.top) > 0;

                let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                let frame_bits =
                    (WS_CAPTION.0 | WS_THICKFRAME.0 | WS_BORDER.0 | WS_DLGFRAME.0) as isize;
                let next_style = (style & !frame_bits) | (WS_POPUP.0 | WS_CLIPSIBLINGS.0) as isize;
                if next_style != style {
                    let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, next_style);
                }

                let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let edge_bits = (WS_EX_WINDOWEDGE.0
                    | WS_EX_DLGMODALFRAME.0
                    | WS_EX_CLIENTEDGE.0
                    | WS_EX_STATICEDGE.0) as isize;
                let next_ex = ex_style & !edge_bits;
                if next_ex != ex_style {
                    let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_ex);
                }

                let policy = DWMNCRP_DISABLED;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_NCRENDERING_POLICY,
                    (&raw const policy).cast(),
                    std::mem::size_of_val(&policy) as u32,
                );

                let corner = DWMWCP_DONOTROUND;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&raw const corner).cast(),
                    std::mem::size_of_val(&corner) as u32,
                );

                // DirectComposition (`WS_EX_NOREDIRECTIONBITMAP`) already handles
                // premultiplied per-pixel alpha natively; reset any Win10
                // `ACCENT_ENABLE_TRANSPARENTGRADIENT` policy that would otherwise
                // outline the rectangular HWND bounds.
                if (next_ex & (WS_EX_NOREDIRECTIONBITMAP.0 as isize)) != 0 {
                    let user32 = GetModuleHandleA(c"user32.dll".as_ptr());
                    if !user32.is_null() {
                        let proc_ptr =
                            GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr());
                        if !proc_ptr.is_null() {
                            let set_wca: unsafe extern "system" fn(
                                HWND,
                                *mut WindowCompositionAttribData,
                            )
                                -> i32 = std::mem::transmute(proc_ptr);
                            let mut accent = AccentPolicy {
                                accent_state: 0,
                                accent_flags: 0,
                                gradient_color: 0,
                                animation_id: 0,
                            };
                            let mut data = WindowCompositionAttribData {
                                attrib: 0x13,
                                pv_data: (&raw mut accent).cast(),
                                cb_data: std::mem::size_of::<AccentPolicy>(),
                            };
                            let _ = set_wca(hwnd, &raw mut data);
                        }
                    }
                }

                if preserved_client_bounds {
                    let width = client_rect.right - client_rect.left;
                    let height = client_rect.bottom - client_rect.top;
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        client_origin.x,
                        client_origin.y,
                        width,
                        height,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                } else {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        macos_native::set_ns_window_has_shadow(window, false);
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = window;
    }
}

/// Shapes the interactive hit-test & clip region of a fixed-size floating
/// companion window on Windows (`SetWindowRgn`) and Linux Wayland
/// (`wl_surface::set_input_region`) without ever resizing the surface,
/// eliminating resize flashes while making surrounding transparent wings
/// cross-process click-through to desktop apps underneath.
///
/// Pass `Some((x, y, width, height))` in logical pixels to restrict clicks to
/// the active floating silhouette, or `None` to expose the full window bounds.
pub fn set_floating_window_active_region(
    window: &Window,
    logical_rect: Option<(f32, f32, f32, f32)>,
) {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, SetWindowRgn};

        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
            let scale = window.scale_factor();
            // SAFETY: valid HWND borrowed from the active GPUI window. On success
            // `SetWindowRgn` takes ownership of the `HRGN`; on failure we free it.
            unsafe {
                match logical_rect {
                    Some((x, y, w, h)) => {
                        let x1 = (x * scale).floor().max(0.0) as i32;
                        let y1 = (y * scale).floor().max(0.0) as i32;
                        let x2 = (((x + w) * scale).ceil() as i32).max(x1);
                        let y2 = (((y + h) * scale).ceil() as i32).max(y1);
                        let region = CreateRectRgn(x1, y1, x2, y2);
                        if SetWindowRgn(hwnd, Some(region), false) == 0 {
                            let _ = DeleteObject(region.into());
                        }
                    }
                    None => {
                        let _ = SetWindowRgn(hwnd, None, false);
                    }
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        if is_wayland_session() {
            match logical_rect {
                Some((x, y, w, h)) => {
                    let rect = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
                    window.set_input_region(Some(&[rect]));
                }
                None => {
                    window.set_input_region(None);
                }
            }
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (window, logical_rect);
    }
}

/// Returns the current global screen cursor position in physical device pixels on Windows.
#[cfg(target_os = "windows")]
pub fn windows_cursor_screen_pos() -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut pt = POINT::default();
    // SAFETY: valid stack `POINT` output pointer.
    unsafe { GetCursorPos(&mut pt).ok()? };
    Some((pt.x, pt.y))
}

/// Physical-pixel window origin, size, and containing monitor work area on Windows.
#[cfg(target_os = "windows")]
#[derive(Debug, Clone, Copy)]
pub struct WindowsWindowWorkArea {
    pub win_left: i32,
    pub win_top: i32,
    pub win_width: i32,
    pub work_left: i32,
    pub work_top: i32,
    pub work_right: i32,
    pub work_bottom: i32,
}

/// Returns the current top-left window position `(left, top)` in physical device
/// pixels on Windows without requiring monitor enumeration to succeed.
#[cfg(target_os = "windows")]
pub fn windows_window_pos(window: &Window) -> Option<(i32, i32)> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return None;
    };
    let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
    let mut rect = RECT::default();
    // SAFETY: valid HWND borrowed from the active GPUI window.
    unsafe { GetWindowRect(hwnd, &mut rect).ok()? };
    Some((rect.left, rect.top))
}

/// Returns the window origin and containing monitor work area in physical device
/// pixels for `window` on Windows, falling back cleanly to primary screen
/// metrics if monitor info is unavailable on virtual/remote displays.
#[cfg(target_os = "windows")]
pub fn windows_window_pos_and_work_area(window: &Window) -> Option<WindowsWindowWorkArea> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, GetWindowRect, SM_CXSCREEN, SM_CYSCREEN,
    };

    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return None;
    };
    let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
    let mut rect = RECT::default();
    // SAFETY: valid HWND borrowed from the active GPUI window.
    unsafe {
        GetWindowRect(hwnd, &mut rect).ok()?;
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut mi).as_bool() {
            let w = mi.rcWork;
            return Some(WindowsWindowWorkArea {
                win_left: rect.left,
                win_top: rect.top,
                win_width: (rect.right - rect.left).max(1),
                work_left: w.left,
                work_top: w.top,
                work_right: w.right,
                work_bottom: w.bottom,
            });
        }
        let sw = GetSystemMetrics(SM_CXSCREEN).max(640);
        let sh = GetSystemMetrics(SM_CYSCREEN).max(480);
        Some(WindowsWindowWorkArea {
            win_left: rect.left,
            win_top: rect.top,
            win_width: (rect.right - rect.left).max(1),
            work_left: 0,
            work_top: 0,
            work_right: sw,
            work_bottom: sh,
        })
    }
}

/// Resizes a frameless `WS_POPUP` HWND on Windows directly to exact physical
/// dimensions `(width_px, height_px)` on the UI foreground executor (outside
/// any active GPUI `App` borrow) without re-adding `gpui-fast-windows`'s
/// cached pre-strip `WindowBorderOffset`.
#[cfg(target_os = "windows")]
pub fn windows_resize_frameless_window_async(
    window: &Window,
    width_px: i32,
    height_px: i32,
    cx: &gpui::App,
) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindow, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
    };

    if width_px <= 0 || height_px <= 0 {
        return;
    }
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        let hwnd_raw = win32.hwnd.get() as usize;
        cx.foreground_executor()
            .spawn(async move {
                let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
                // SAFETY: runs on the Win32 UI thread; `IsWindow` guards
                // against the window closing before this task runs.
                unsafe {
                    if !IsWindow(Some(hwnd)).as_bool() {
                        return;
                    }
                    if let Err(err) = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        width_px,
                        height_px,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    ) {
                        tracing::warn!(
                            "SetWindowPos resize failed on live companion window: {err}"
                        );
                    }
                }
            })
            .detach();
    }
}

/// Moves a floating Windows HWND synchronously without changing its size
/// (`SWP_NOSIZE`), avoiding `WM_SIZE` / DirectComposition `ResizeBuffers` flashes.
#[cfg(target_os = "windows")]
pub fn windows_move_window(window: &Window, x: i32, y: i32) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };

    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
        // SAFETY: valid HWND borrowed from the active GPUI window; `SWP_NOSIZE`
        // only updates position (`WM_MOVE` does not re-enter GPUI `App` borrows).
        unsafe {
            if let Err(err) = SetWindowPos(
                hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            ) {
                tracing::warn!("SetWindowPos move failed on live companion window: {err}");
            }
        }
    }
}

/// Applies or clears OS-level click-through transparency on the overlay window.
pub fn apply_overlay_click_through(window: &Window, click_through: bool) {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::{COLORREF, HWND};
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE,
            SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes, SetWindowLongPtrW,
            SetWindowPos, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
        };

        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
            // SAFETY: valid HWND borrowed from the active GPUI window.
            // A Win32 `WS_EX_LAYERED` window stays completely invisible (alpha 0)
            // until `SetLayeredWindowAttributes(..., 255, LWA_ALPHA)` is called.
            unsafe {
                let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let click_flags = (WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0) as isize;
                let next_style = if click_through {
                    ex_style | (WS_EX_LAYERED.0 as isize) | click_flags
                } else {
                    (ex_style | (WS_EX_LAYERED.0 as isize)) & !click_flags
                };
                if next_style != ex_style {
                    let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_style);
                }
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        macos_native::set_ns_window_ignores_mouse_events(window, click_through);
    }

    #[cfg(target_os = "linux")]
    {
        if is_wayland_session() {
            if click_through {
                window.set_input_region(Some(&[]));
            } else {
                window.set_input_region(None);
            }
        } else {
            linux_x11_shape::apply_x11_input_click_through(window, click_through);
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (window, click_through);
    }
}

#[cfg(target_os = "macos")]
mod macos_native {
    use std::ffi::{c_char, c_void};

    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "objc")]
    unsafe extern "C" {
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    unsafe fn ns_window_from_gpui(window: &Window) -> Option<*mut c_void> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };
        let ns_view = appkit.ns_view.as_ptr();
        if ns_view.is_null() {
            return None;
        }
        // SAFETY: exact non-variadic cast of `objc_msgSend` required on Apple Silicon & x86_64.
        let sel = unsafe { sel_registerName(c"window".as_ptr()) };
        let send: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let ns_window = unsafe { send(ns_view, sel) };
        (!ns_window.is_null()).then_some(ns_window)
    }

    pub(super) fn exclude_ns_window_from_capture(window: &Window) {
        // SAFETY: `NSWindowSharingNone = 0` prevents ScreenCaptureKit / CGWindowList capture.
        unsafe {
            let Some(ns_window) = ns_window_from_gpui(window) else {
                return;
            };
            let sel = sel_registerName(c"setSharingType:".as_ptr());
            let send: unsafe extern "C" fn(*mut c_void, *mut c_void, u64) =
                std::mem::transmute(objc_msgSend as *const ());
            send(ns_window, sel, 0u64);
        }
    }

    pub(super) fn set_ns_window_ignores_mouse_events(window: &Window, click_through: bool) {
        // SAFETY: `setIgnoresMouseEvents:` takes Objective-C `BOOL` (`i8`).
        unsafe {
            let Some(ns_window) = ns_window_from_gpui(window) else {
                return;
            };
            let sel = sel_registerName(c"setIgnoresMouseEvents:".as_ptr());
            let send: unsafe extern "C" fn(*mut c_void, *mut c_void, i8) =
                std::mem::transmute(objc_msgSend as *const ());
            send(ns_window, sel, i8::from(click_through));
        }
    }

    pub(super) fn set_ns_window_has_shadow(window: &Window, has_shadow: bool) {
        // SAFETY: `setHasShadow:` takes Objective-C `BOOL` (`i8`).
        unsafe {
            let Some(ns_window) = ns_window_from_gpui(window) else {
                return;
            };
            let sel = sel_registerName(c"setHasShadow:".as_ptr());
            let send: unsafe extern "C" fn(*mut c_void, *mut c_void, i8) =
                std::mem::transmute(objc_msgSend as *const ());
            send(ns_window, sel, i8::from(has_shadow));
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_x11_shape {
    use std::ffi::{c_char, c_int, c_ulong, c_void};
    use std::sync::OnceLock;

    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const SHAPE_SET: c_int = 0;
    const SHAPE_INPUT: c_int = 2;
    const UNSORTED: c_int = 0;

    type XOpenDisplayFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type XFlushFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type XCloseDisplayFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type XShapeCombineRectanglesFn = unsafe extern "C" fn(
        display: *mut c_void,
        dest: c_ulong,
        dest_kind: c_int,
        x_off: c_int,
        y_off: c_int,
        rectangles: *const c_void,
        n_rects: c_int,
        op: c_int,
        ordering: c_int,
    );
    type XShapeCombineMaskFn = unsafe extern "C" fn(
        display: *mut c_void,
        dest: c_ulong,
        dest_kind: c_int,
        x_off: c_int,
        y_off: c_int,
        src: c_ulong,
        op: c_int,
    );

    struct X11ShapeApi {
        open_display: XOpenDisplayFn,
        flush: XFlushFn,
        close_display: XCloseDisplayFn,
        combine_rectangles: XShapeCombineRectanglesFn,
        combine_mask: XShapeCombineMaskFn,
    }

    static X11_SHAPE_API: OnceLock<Option<X11ShapeApi>> = OnceLock::new();

    fn load_x11_shape_api() -> Option<&'static X11ShapeApi> {
        X11_SHAPE_API
            .get_or_init(|| unsafe {
                let flags = libc::RTLD_LAZY | libc::RTLD_LOCAL;
                let lib_x11 = libc::dlopen(c"libX11.so.6".as_ptr(), flags);
                let lib_xext = libc::dlopen(c"libXext.so.6".as_ptr(), flags);
                if lib_x11.is_null() || lib_xext.is_null() {
                    if !lib_x11.is_null() {
                        libc::dlclose(lib_x11);
                    }
                    if !lib_xext.is_null() {
                        libc::dlclose(lib_xext);
                    }
                    return None;
                }

                let open_ptr = libc::dlsym(lib_x11, c"XOpenDisplay".as_ptr());
                let flush_ptr = libc::dlsym(lib_x11, c"XFlush".as_ptr());
                let close_ptr = libc::dlsym(lib_x11, c"XCloseDisplay".as_ptr());
                let rects_ptr = libc::dlsym(lib_xext, c"XShapeCombineRectangles".as_ptr());
                let mask_ptr = libc::dlsym(lib_xext, c"XShapeCombineMask".as_ptr());
                if open_ptr.is_null()
                    || flush_ptr.is_null()
                    || close_ptr.is_null()
                    || rects_ptr.is_null()
                    || mask_ptr.is_null()
                {
                    return None;
                }

                Some(X11ShapeApi {
                    open_display: std::mem::transmute::<*mut c_void, XOpenDisplayFn>(open_ptr),
                    flush: std::mem::transmute::<*mut c_void, XFlushFn>(flush_ptr),
                    close_display: std::mem::transmute::<*mut c_void, XCloseDisplayFn>(close_ptr),
                    combine_rectangles: std::mem::transmute::<
                        *mut c_void,
                        XShapeCombineRectanglesFn,
                    >(rects_ptr),
                    combine_mask: std::mem::transmute::<*mut c_void, XShapeCombineMaskFn>(mask_ptr),
                })
            })
            .as_ref()
    }

    pub(super) fn apply_x11_input_click_through(window: &Window, click_through: bool) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let xid: c_ulong = match handle.as_raw() {
            RawWindowHandle::Xcb(xcb) => c_ulong::from(xcb.window.get()),
            RawWindowHandle::Xlib(xlib) => xlib.window as c_ulong,
            _ => return,
        };
        let Some(api) = load_x11_shape_api() else {
            return;
        };
        // SAFETY: opens a transient connection to the active X11 display and updates
        // the server-side `ShapeInput` region of `xid` (empty = click-through,
        // `None` mask = full window input).
        unsafe {
            let dpy = (api.open_display)(std::ptr::null());
            if dpy.is_null() {
                return;
            }
            if click_through {
                (api.combine_rectangles)(
                    dpy,
                    xid,
                    SHAPE_INPUT,
                    0,
                    0,
                    std::ptr::null(),
                    0,
                    SHAPE_SET,
                    UNSORTED,
                );
            } else {
                (api.combine_mask)(dpy, xid, SHAPE_INPUT, 0, 0, 0, SHAPE_SET);
            }
            let _ = (api.flush)(dpy);
            let _ = (api.close_display)(dpy);
        }
    }
}

/// Events emitted by [`BotLiveOverlaySurface`] back to `VibexWorkbench`.
#[derive(Debug, Clone)]
pub enum BotLiveOverlaySurfaceEvent {
    Closed,
}

#[derive(Debug, Clone)]
struct CircleFeedbackState {
    rect: ComputerRect,
    created_at: Instant,
}

/// Transparent full-screen overlay view rendering `live_draw` shapes, laser-circle
/// feedback, shared-boundary rim, and the Target-Anchored Confirm Pill.
pub struct BotLiveOverlaySurface {
    backend: BackendFacade,
    tokio: tokio::runtime::Handle,
    bot_id: BotId,
    bot_name: String,
    bot_color: BotAvatarColor,
    phase: BotLiveCoPilotPhase,
    overlay_shapes: Vec<BotLiveOverlayShape>,
    circle_modifier_active: bool,
    circle_drag_preview: Option<ComputerRect>,
    circle_feedback: Option<CircleFeedbackState>,
    pending_confirm: Option<BotLiveConfirmRequest>,
    confirm_hovered: bool,
    confirm_paused_remaining_ms: Option<i64>,
    click_through_active: bool,
    focus_handle: FocusHandle,
    _event_task: Task<()>,
    fade_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
}

impl EventEmitter<BotLiveOverlaySurfaceEvent> for BotLiveOverlaySurface {}

impl Focusable for BotLiveOverlaySurface {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BotLiveOverlaySurface {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        backend: BackendFacade,
        tokio: tokio::runtime::Handle,
        bot_id: BotId,
        bot_name: String,
        bot_color: BotAvatarColor,
        initial_live: Option<BotLiveCoPilotSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        configure_frameless_transparent_window(window);
        exclude_window_from_capture(window);
        let initial_confirm = initial_live
            .as_ref()
            .and_then(|s| s.pending_confirm.clone());
        let click_through = initial_confirm.is_none();
        apply_overlay_click_through(window, click_through);

        let event_backend = backend.clone();
        let event_tokio = tokio.clone();
        let event_task = cx.spawn_in(window, async move |this, cx| {
            let (tx, mut rx) = futures_channel::mpsc::unbounded::<BotLiveCoPilotEvent>();
            let pump_handle = event_tokio.spawn(async move {
                let Ok(mut sub) = event_backend.bot().subscribe_bot_live_events() else {
                    return;
                };
                while let Ok(Some(ev)) = sub.next().await {
                    if tx.unbounded_send(ev).is_err() {
                        break;
                    }
                }
            });

            while let Some(ev) = rx.next().await {
                let updated = this.update_in(cx, |this, window, cx| {
                    this.apply_live_event(ev, window, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
            pump_handle.abort();
        });

        Self {
            backend,
            tokio,
            bot_id,
            bot_name,
            bot_color,
            phase: initial_live
                .as_ref()
                .map(|s| s.phase)
                .unwrap_or(BotLiveCoPilotPhase::Listening),
            overlay_shapes: initial_live
                .as_ref()
                .map(|s| s.overlay_shapes.clone())
                .unwrap_or_default(),
            circle_modifier_active: false,
            circle_drag_preview: None,
            circle_feedback: None,
            pending_confirm: initial_confirm,
            confirm_hovered: false,
            confirm_paused_remaining_ms: None,
            click_through_active: click_through,
            focus_handle: cx.focus_handle(),
            _event_task: event_task,
            fade_task: None,
            action_task: None,
        }
    }

    fn sync_click_through(&mut self, window: &Window) {
        let want_click_through = self.pending_confirm.is_none() && !self.circle_modifier_active;
        if want_click_through != self.click_through_active {
            self.click_through_active = want_click_through;
            apply_overlay_click_through(window, want_click_through);
        }
    }

    fn sync_confirm_hover(&self, hovered: bool) {
        let backend = self.backend.clone();
        self.tokio.spawn(async move {
            let _ = backend.bot().set_bot_live_confirm_hover(hovered).await;
        });
    }

    fn apply_live_event(
        &mut self,
        event: BotLiveCoPilotEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.bot_id != self.bot_id {
            return;
        }
        match event.kind {
            BotLiveCoPilotEventKind::PhaseChanged { phase, .. } => {
                self.phase = phase;
                if matches!(
                    phase,
                    BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
                ) {
                    self.circle_modifier_active = false;
                    self.circle_drag_preview = None;
                }
                if phase == BotLiveCoPilotPhase::Stopped {
                    self.overlay_shapes.clear();
                    self.pending_confirm = None;
                    self.circle_feedback = None;
                }
            }
            BotLiveCoPilotEventKind::CircleModifierChanged { active } => {
                self.circle_modifier_active = active;
                if !active {
                    self.circle_drag_preview = None;
                }
            }
            BotLiveCoPilotEventKind::CircleDragPreview { rect } => {
                self.circle_drag_preview = rect;
            }
            BotLiveCoPilotEventKind::OverlayShapesUpdated { shapes } => {
                self.overlay_shapes = shapes;
            }
            BotLiveCoPilotEventKind::PointerAnchorUpdated { context } => {
                if context.gesture == BotLivePointerGesture::CircleRegion
                    && let Some(rect) = context.bounds
                {
                    self.circle_drag_preview = None;
                    self.circle_feedback = Some(CircleFeedbackState {
                        rect,
                        created_at: Instant::now(),
                    });
                    self.schedule_circle_fade(cx);
                }
            }
            BotLiveCoPilotEventKind::ConfirmRequested { request } => {
                self.pending_confirm = Some(request);
                self.confirm_hovered = false;
                self.confirm_paused_remaining_ms = None;
            }
            BotLiveCoPilotEventKind::ConfirmResolved { .. } => {
                self.pending_confirm = None;
                self.confirm_hovered = false;
                self.confirm_paused_remaining_ms = None;
            }
            BotLiveCoPilotEventKind::SessionEnded { .. } => {
                self.phase = BotLiveCoPilotPhase::Stopped;
                self.overlay_shapes.clear();
                self.pending_confirm = None;
                self.circle_modifier_active = false;
                self.circle_drag_preview = None;
                self.circle_feedback = None;
                cx.emit(BotLiveOverlaySurfaceEvent::Closed);
            }
            BotLiveCoPilotEventKind::TranscriptDelta { .. }
            | BotLiveCoPilotEventKind::WorkerStatusLinked { .. }
            | BotLiveCoPilotEventKind::CapabilitiesDegraded { .. }
            | BotLiveCoPilotEventKind::CaptureScopeChanged { .. }
            | BotLiveCoPilotEventKind::DemoRecordingUpdated { .. }
            | BotLiveCoPilotEventKind::SttModelDownloadStateChanged { .. } => {}
        }
        self.sync_click_through(window);
        cx.notify();
    }

    fn schedule_circle_fade(&mut self, cx: &mut Context<Self>) {
        self.fade_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(CIRCLE_FEEDBACK_DURATION_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.circle_feedback.as_ref().is_some_and(|fb| {
                    fb.created_at.elapsed() >= Duration::from_millis(CIRCLE_FEEDBACK_DURATION_MS)
                }) {
                    this.circle_feedback = None;
                    cx.notify();
                }
            });
        }));
    }

    fn resolve_confirm(
        &mut self,
        request_id: String,
        approved: bool,
        source: BotLiveConfirmSource,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_confirm = None;
        self.confirm_hovered = false;
        self.confirm_paused_remaining_ms = None;
        self.sync_click_through(window);
        cx.notify();

        let backend = self.backend.clone();
        let join = self.tokio.spawn(async move {
            let _ = backend
                .bot()
                .resolve_bot_live_confirm(request_id, approved, source)
                .await;
        });
        self.action_task = Some(cx.spawn(async move |_this, _cx| {
            let _ = join.await;
        }));
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(confirm) = self.pending_confirm.clone() else {
            return;
        };
        if event.keystroke.key == "enter" {
            self.resolve_confirm(
                confirm.request_id,
                true,
                BotLiveConfirmSource::PhysicalKeyboard,
                window,
                cx,
            );
        } else if event.keystroke.key == "escape" {
            self.resolve_confirm(
                confirm.request_id,
                false,
                BotLiveConfirmSource::PhysicalKeyboard,
                window,
                cx,
            );
        }
    }

    fn bot_accent_hsla(&self, cx: &gpui::App) -> Hsla {
        let dark = cx.theme().is_dark();
        let pal = vibex_bot_ui::theme::bot_palette(self.bot_color, dark);
        Hsla {
            h: pal.accent.h,
            s: pal.accent.s,
            l: pal.accent.l,
            a: pal.accent.a,
        }
    }
}

fn risk_label(risk: ComputerRiskClass, locale: BotSpaceLocale) -> &'static str {
    match risk {
        ComputerRiskClass::CredentialTarget => locale.tr("Sensitive", "敏感边界", "敏感邊界"),
        ComputerRiskClass::ClipboardRead => locale.tr("Read clipboard", "读取剪贴板", "讀取剪貼簿"),
        ComputerRiskClass::ClipboardWrite => {
            locale.tr("Write clipboard", "写入剪贴板", "寫入剪貼簿")
        }
        ComputerRiskClass::DestructiveClick => locale.tr("Destructive", "高风险操作", "高風險操作"),
        ComputerRiskClass::FileDeletionOrShare => {
            locale.tr("Delete or share", "删除或外发", "刪除或外發")
        }
        ComputerRiskClass::LaunchApp => locale.tr("Launch app", "启动应用", "啟動應用"),
        ComputerRiskClass::KillApp => locale.tr("Quit app", "关闭应用", "關閉應用"),
        ComputerRiskClass::SelfTarget => locale.tr("Vibex window", "Vibex 窗口", "Vibex 視窗"),
        ComputerRiskClass::ConcurrentUserActivity => {
            locale.tr("Shared activity", "并发操作", "並發操作")
        }
        ComputerRiskClass::ForegroundEscalation => {
            locale.tr("Switch focus", "切换前台", "切換前景")
        }
        ComputerRiskClass::Ordinary => locale.tr("Action", "常规操作", "常規操作"),
    }
}

fn paint_arrow(from: (f32, f32), to: (f32, f32), color: Hsla, window: &mut Window) {
    let mut shaft = PathBuilder::stroke(px(2.5));
    shaft.move_to(point(px(from.0), px(from.1)));
    shaft.line_to(point(px(to.0), px(to.1)));
    if let Ok(path) = shaft.build() {
        window.paint_path(path, color);
    }

    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 6.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head_len = 10.0_f32;
    let head_w = 5.5_f32;
    let base_x = to.0 - ux * head_len;
    let base_y = to.1 - uy * head_len;
    let left = (base_x - uy * head_w, base_y + ux * head_w);
    let right = (base_x + uy * head_w, base_y - ux * head_w);

    let mut head = PathBuilder::fill();
    head.move_to(point(px(to.0), px(to.1)));
    head.line_to(point(px(left.0), px(left.1)));
    head.line_to(point(px(right.0), px(right.1)));
    head.close();
    if let Ok(path) = head.build() {
        window.paint_path(path, color);
    }
}

fn paint_dashed_rect(rect: ComputerRect, color: Hsla, window: &mut Window) {
    let x0 = rect.x as f32;
    let y0 = rect.y as f32;
    let x1 = (rect.x + rect.width) as f32;
    let y1 = (rect.y + rect.height) as f32;
    let mut path = PathBuilder::stroke(px(2.0)).dash_array(&[px(6.0), px(4.0)]);
    path.move_to(point(px(x0), px(y0)));
    path.line_to(point(px(x1), px(y0)));
    path.line_to(point(px(x1), px(y1)));
    path.line_to(point(px(x0), px(y1)));
    path.close();
    if let Ok(built) = path.build() {
        window.paint_path(built, color);
    }
}

impl Render for BotLiveOverlaySurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = BotSpaceLocale::from_shared(crate::locale::shared_locale());
        let theme = cx.theme().clone();
        let accent = self.bot_accent_hsla(cx);
        let rim_color = match self.phase {
            BotLiveCoPilotPhase::Stopped => Hsla::transparent_black(),
            BotLiveCoPilotPhase::Watching | BotLiveCoPilotPhase::Paused => Hsla {
                a: 0.35,
                ..theme.muted_foreground
            },
            BotLiveCoPilotPhase::AwaitingConfirm => Hsla {
                a: 0.72,
                ..theme.warning
            },
            _ => Hsla { a: 0.65, ..accent },
        };

        let shapes = self.overlay_shapes.clone();
        let circle_rect = self
            .circle_drag_preview
            .or_else(|| self.circle_feedback.as_ref().map(|c| c.rect));
        let draw_shapes = shapes.clone();
        let paint_accent = accent;

        let vector_layer = canvas(
            |_bounds, _window, _cx| {},
            move |bounds, (), window, _cx| {
                // 1. Subtle 2 px shared-boundary rim
                if rim_color.a > 0.01 {
                    window.paint_quad(outline(bounds, rim_color, gpui::BorderStyle::Solid));
                }

                // 2. Guide overlay vector primitives (`Box`, `Arrow`)
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                for shape in &draw_shapes {
                    match shape {
                        BotLiveOverlayShape::Box { rect, .. } => {
                            let box_bounds = Bounds::new(
                                point(px(ox + rect.x as f32), px(oy + rect.y as f32)),
                                size(
                                    px(rect.width.max(2.0) as f32),
                                    px(rect.height.max(2.0) as f32),
                                ),
                            );
                            window.paint_quad(
                                fill(
                                    box_bounds,
                                    Hsla {
                                        a: 0.08,
                                        ..paint_accent
                                    },
                                )
                                .corner_radii(px(6.0)),
                            );
                            window.paint_quad(
                                outline(box_bounds, paint_accent, gpui::BorderStyle::Solid)
                                    .corner_radii(px(6.0)),
                            );
                        }
                        BotLiveOverlayShape::Arrow { from, to, .. } => {
                            paint_arrow(
                                (ox + from.0 as f32, oy + from.1 as f32),
                                (ox + to.0 as f32, oy + to.1 as f32),
                                paint_accent,
                                window,
                            );
                        }
                        BotLiveOverlayShape::Step { .. } | BotLiveOverlayShape::Label { .. } => {}
                    }
                }

                // 3. Human laser-circle dashed highlight
                if let Some(rect) = circle_rect {
                    let translated = ComputerRect {
                        x: f64::from(ox) + rect.x,
                        y: f64::from(oy) + rect.y,
                        width: rect.width,
                        height: rect.height,
                    };
                    paint_dashed_rect(translated, paint_accent, window);
                }
            },
        )
        .size_full()
        .absolute()
        .top_0()
        .left_0();

        let mut root = div()
            .relative()
            .size_full()
            .when(self.circle_modifier_active, |el| el.cursor_crosshair())
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(vector_layer);

        if let Some(preview_rect) = self.circle_drag_preview {
            root = root.child(
                div()
                    .absolute()
                    .left(px(preview_rect.x as f32))
                    .top(px((preview_rect.y - 24.0).max(4.0) as f32))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(accent)
                    .text_xs()
                    .text_color(theme.primary_foreground)
                    .child(locale.tr("Circle to Bot", "圈选发给 Bot", "圈選發給 Bot")),
            );
        }

        // Text / badge primitives for Guide annotations (`Box` labels, `Step` badges, `Label` tags)
        for shape in &shapes {
            match shape {
                BotLiveOverlayShape::Box {
                    rect,
                    label: Some(lbl),
                } if !lbl.trim().is_empty() => {
                    root = root.child(
                        div()
                            .absolute()
                            .left(px(rect.x as f32))
                            .top(px((rect.y - 24.0).max(4.0) as f32))
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(accent)
                            .text_color(theme.background)
                            .text_xs()
                            .child(lbl.clone()),
                    );
                }
                BotLiveOverlayShape::Arrow {
                    from,
                    to,
                    label: Some(lbl),
                } if !lbl.trim().is_empty() => {
                    let mid_x = ((from.0 + to.0) * 0.5) as f32;
                    let mid_y = ((from.1 + to.1) * 0.5 - 18.0).max(4.0) as f32;
                    root = root.child(
                        div()
                            .absolute()
                            .left(px(mid_x))
                            .top(px(mid_y))
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(theme.background)
                            .border_1()
                            .border_color(accent)
                            .text_color(theme.foreground)
                            .text_xs()
                            .child(lbl.clone()),
                    );
                }
                BotLiveOverlayShape::Step {
                    index,
                    point: pt,
                    label,
                } => {
                    let mut step_row = div()
                        .absolute()
                        .left(px((pt.0 - 11.0).max(4.0) as f32))
                        .top(px((pt.1 - 11.0).max(4.0) as f32))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded_full()
                                .bg(accent)
                                .text_color(theme.background)
                                .text_xs()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(index.to_string()),
                        );
                    if let Some(lbl) = label.as_deref().filter(|s| !s.trim().is_empty()) {
                        step_row = step_row.child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .bg(theme.background)
                                .border_1()
                                .border_color(theme.border)
                                .text_color(theme.foreground)
                                .text_xs()
                                .child(lbl.to_string()),
                        );
                    }
                    root = root.child(step_row);
                }
                BotLiveOverlayShape::Label { point: pt, text } if !text.trim().is_empty() => {
                    root = root.child(
                        div()
                            .absolute()
                            .left(px(pt.0.max(4.0) as f32))
                            .top(px(pt.1.max(4.0) as f32))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .bg(theme.background)
                            .border_1()
                            .border_color(accent)
                            .text_color(theme.foreground)
                            .text_xs()
                            .child(text.clone()),
                    );
                }
                _ => {}
            }
        }

        // Laser-circle feedback tag ("Sent to Bot")
        if let Some(rect) = circle_rect {
            root = root.child(
                div()
                    .absolute()
                    .left(px(rect.x.max(4.0) as f32))
                    .top(px((rect.y - 24.0).max(4.0) as f32))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(accent)
                    .text_color(theme.background)
                    .text_xs()
                    .child(locale.tr("Sent to Bot", "已发给 Bot", "已傳給 Bot")),
            );
        }

        // 4. Target-Anchored Confirm Pill (Surface Spec §5.2)
        if let Some(confirm) = self.pending_confirm.clone() {
            let viewport = window.viewport_size();
            let work_area = ComputerRect {
                x: 0.0,
                y: 0.0,
                width: f64::from(f32::from(viewport.width)).max(400.0),
                height: f64::from(f32::from(viewport.height)).max(300.0),
            };
            let pill_rect = compute_confirm_pill_bounds(
                confirm.target_bounds,
                None,
                work_area,
                (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
            );
            let now_ms = unix_timestamp_ms();
            let remaining_ms = if self.confirm_hovered {
                self.confirm_paused_remaining_ms
                    .unwrap_or_else(|| (confirm.expires_at_ms - now_ms).max(0))
            } else {
                (confirm.expires_at_ms - now_ms).max(0)
            };
            let progress_ratio =
                (remaining_ms as f32 / CONFIRM_DEFAULT_DURATION_MS as f32).clamp(0.0, 1.0);
            let is_destructive = matches!(
                confirm.risk_class,
                ComputerRiskClass::DestructiveClick
                    | ComputerRiskClass::CredentialTarget
                    | ComputerRiskClass::FileDeletionOrShare
                    | ComputerRiskClass::KillApp
            );
            let approve_bg = if is_destructive { theme.danger } else { accent };

            let req_id_deny = confirm.request_id.clone();
            let req_id_allow = confirm.request_id.clone();
            let expires_at_hover = confirm.expires_at_ms;
            let risk_text = risk_label(confirm.risk_class, locale);
            let hint_text = locale.tr(
                "Enter or say allow",
                "按 Enter 或说“允许”",
                "按 Enter 或說「允許」",
            );

            root = root.child(
                div()
                    .id("bot-live-target-confirm-pill")
                    .absolute()
                    .left(px(pill_rect.x as f32))
                    .top(px(pill_rect.y as f32))
                    .w(px(pill_rect.width as f32))
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(theme.background)
                    .border_1()
                    .border_color(if is_destructive {
                        theme.danger
                    } else {
                        theme.border
                    })
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .on_hover(cx.listener(move |this, hovered: &bool, _window, cx| {
                        this.confirm_hovered = *hovered;
                        if *hovered {
                            this.confirm_paused_remaining_ms =
                                Some((expires_at_hover - unix_timestamp_ms()).max(0));
                        } else {
                            this.confirm_paused_remaining_ms = None;
                        }
                        this.sync_confirm_hover(*hovered);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(accent))
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(confirm.summary.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(if is_destructive {
                                        Hsla {
                                            a: 0.14,
                                            ..theme.danger
                                        }
                                    } else {
                                        Hsla {
                                            a: 0.14,
                                            ..theme.warning
                                        }
                                    })
                                    .text_xs()
                                    .text_color(if is_destructive {
                                        theme.danger
                                    } else {
                                        theme.warning
                                    })
                                    .child(risk_text),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(format!("{} · {}", self.bot_name, confirm.target_app)),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(3.0))
                            .rounded_full()
                            .bg(theme.border)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(px((pill_rect.width as f32 - 24.0) * progress_ratio))
                                    .bg(approve_bg),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(hint_text),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("bot-live-confirm-cancel")
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(8.0))
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_xs()
                                            .text_color(theme.foreground)
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _ev, window, cx| {
                                                this.resolve_confirm(
                                                    req_id_deny.clone(),
                                                    false,
                                                    BotLiveConfirmSource::PhysicalClick,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(locale.tr("Cancel", "取消", "取消")),
                                    )
                                    .child(
                                        div()
                                            .id("bot-live-confirm-allow")
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(8.0))
                                            .bg(approve_bg)
                                            .text_xs()
                                            .text_color(theme.background)
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _ev, window, cx| {
                                                this.resolve_confirm(
                                                    req_id_allow.clone(),
                                                    true,
                                                    BotLiveConfirmSource::PhysicalClick,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .when(is_destructive, |d| d.font_semibold())
                                            .child(locale.tr("Allow", "允许", "允許")),
                                    ),
                            ),
                    ),
            );
        }

        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> ComputerRect {
        ComputerRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn confirm_pill_places_below_target_when_clearance_allows() {
        let work = rect(0.0, 0.0, 1920.0, 1080.0);
        let target = rect(500.0, 300.0, 120.0, 36.0);
        let placed = compute_confirm_pill_bounds(
            Some(target),
            None,
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert_eq!(placed.y, target.y + target.height + CONFIRM_PILL_GAP_PX);
        assert_eq!(placed.x, 500.0 + (120.0 - CONFIRM_PILL_WIDTH_PX) * 0.5);
    }

    #[test]
    fn confirm_pill_flips_above_near_bottom_edge() {
        let work = rect(0.0, 0.0, 1920.0, 1080.0);
        let target = rect(800.0, 1000.0, 140.0, 40.0);
        let placed = compute_confirm_pill_bounds(
            Some(target),
            None,
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert_eq!(
            placed.y,
            target.y - CONFIRM_PILL_HEIGHT_PX - CONFIRM_PILL_GAP_PX
        );
    }

    #[test]
    fn confirm_pill_clamps_inside_negative_multimonitor_bounds() {
        // Left secondary display at x = -1920..0
        let work = rect(-1920.0, 0.0, 1920.0, 1080.0);
        let target = rect(-1915.0, 200.0, 40.0, 30.0);
        let placed = compute_confirm_pill_bounds(
            Some(target),
            None,
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert!(placed.x >= work.x + CONFIRM_PILL_MARGIN_PX);
        assert!(placed.x + placed.width <= work.x + work.width - CONFIRM_PILL_MARGIN_PX);
        assert!(placed.y >= work.y + CONFIRM_PILL_MARGIN_PX);
        assert!(placed.y + placed.height <= work.y + work.height - CONFIRM_PILL_MARGIN_PX);
    }

    #[test]
    fn confirm_pill_falls_back_to_active_window_when_target_missing() {
        let work = rect(0.0, 0.0, 1920.0, 1080.0);
        let win = rect(200.0, 100.0, 800.0, 600.0);
        let placed = compute_confirm_pill_bounds(
            None,
            Some(win),
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert_eq!(placed.x, 200.0 + (800.0 - CONFIRM_PILL_WIDTH_PX) * 0.5);
        assert_eq!(placed.y, 144.0);
    }

    #[test]
    fn hyprland_window_placement_handles_multimonitor_waybar_and_layer_origin() {
        let clients = r#"[
            {"pid": 4242, "mapped": true, "hidden": false, "at": [-1438, 36], "size": [1436, 2522], "monitor": 0},
            {"pid": 4242, "mapped": true, "hidden": false, "at": [-1200, 120], "size": [360, 225], "monitor": 0},
            {"pid": 9999, "mapped": true, "hidden": false, "at": [2, 36], "size": [1916, 1042], "monitor": 1}
        ]"#;
        let monitors = r#"[
            {"id": 0, "name": "DP-1", "width": 2560, "height": 1440, "x": -1440, "y": 0, "scale": 1.0, "transform": 1, "reserved": [0, 34, 0, 0], "focused": true},
            {"id": 1, "name": "HDMI-A-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 1.0, "transform": 0, "reserved": [0, 34, 0, 0], "focused": false}
        ]"#;
        let layers = r#"{
            "DP-1": {
                "levels": {
                    "3": [
                        {"x": -1440, "y": 34, "w": 1440, "h": 2526, "namespace": "vibex-bot-live-pill", "pid": 4242}
                    ]
                }
            }
        }"#;

        let without_layer =
            parse_hyprland_window_placement(clients, monitors, None, 4242).expect("parsed");
        assert_eq!(without_layer.monitor_local_origin, (2.0, 36.0));
        assert_eq!(without_layer.monitor_logical_size, (1440.0, 2560.0));
        // Work-area LayerShell surface (height = 2560 - 34 = 2526) subtracts Waybar top inset.
        assert_eq!(
            without_layer.resolve_in_layer_surface((1440.0, 2526.0)),
            (2.0, 2.0)
        );
        // Full-output LayerShell surface keeps monitor-local origin untouched.
        assert_eq!(
            without_layer.resolve_in_layer_surface((1440.0, 2560.0)),
            (2.0, 36.0)
        );

        let with_layer =
            parse_hyprland_window_placement(clients, monitors, Some(layers), 4242).expect("parsed");
        assert_eq!(with_layer.layer_relative_origin, Some((2.0, 2.0)));
        assert_eq!(
            with_layer.resolve_in_layer_surface((1440.0, 2526.0)),
            (2.0, 2.0)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn run_command_bounded_kills_and_reaps_hanging_command_on_timeout() {
        let started = Instant::now();
        let out = run_command_bounded(
            std::ffi::OsStr::new("/bin/sh"),
            &["-c", "exec sleep 30"],
            Duration::from_millis(120),
            MAX_HYPRCTL_STDOUT_BYTES,
        );
        assert!(out.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "timed-out command was not killed and reaped promptly"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn run_command_bounded_drains_over_128_kib_stdout_without_deadlock() {
        let script = "\
chunk='0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'
chunk=\"$chunk$chunk$chunk$chunk\"
i=0
while [ \"$i\" -lt 768 ]; do
    printf '%s' \"$chunk\"
    i=$((i + 1))
done
";
        let cap = 64 * 1024;
        let out = run_command_bounded(
            std::ffi::OsStr::new("/bin/sh"),
            &["-c", script],
            Duration::from_secs(5),
            cap,
        )
        .expect("large stdout should drain without deadlock");
        assert_eq!(out.len(), cap);

        let failed = run_command_bounded(
            std::ffi::OsStr::new("/bin/sh"),
            &["-c", "exit 1"],
            Duration::from_secs(2),
            cap,
        );
        assert!(failed.is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked as an isolated subprocess by bot_live_overlay AppImage env test"]
    fn run_command_bounded_appimage_env_helper() {
        if std::env::var_os("VIBEX_BOT_LIVE_OVERLAY_APPIMAGE_TEST").is_none() {
            return;
        }
        let out = run_command_bounded(
            std::ffi::OsStr::new("/bin/sh"),
            &[
                "-c",
                "printf '%s|%s' \"${APPDIR:-}\" \"${LD_LIBRARY_PATH:-}\"",
            ],
            Duration::from_secs(5),
            4096,
        )
        .expect("sanitized child should succeed");
        assert_eq!(String::from_utf8(out).expect("utf8"), "|/usr/lib");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hyprctl_helper_sanitizes_appimage_env_and_avoids_blocking_output() {
        let source = include_str!("bot_live_overlay.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("bot_live_overlay.rs test boundary");
        assert!(production.contains("sanitize_inherited_appimage_environment"));
        assert!(production.contains("spawn_std_command_with_parent_death_signal"));
        assert!(production.contains("stdin(Stdio::null())"));
        assert!(production.contains("run_hyprctl_bounded"));
        assert!(!production.contains("Command::new(\"hyprctl\")"));
        assert!(!production.contains(".output()"));

        let output = std::process::Command::new(std::env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "bot_live_overlay::tests::run_command_bounded_appimage_env_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_BOT_LIVE_OVERLAY_APPIMAGE_TEST", "1")
            .env("APPDIR", "/fake/.mount_vibex")
            .env("LD_LIBRARY_PATH", "/fake/.mount_vibex/usr/lib:/usr/lib")
            .output()
            .expect("spawn AppImage sanitization helper");
        assert!(
            output.status.success(),
            "AppImage sanitization helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
