//! Non-intrusive line-oriented UI driver for automated visual inspection,
//! Light/Dark theme switching, and deterministic screenshot verification.
//!
//! Activated when `VIBEX_UI_DRIVER` is set (`stdin` to read commands from
//! standard input, or a file path containing one command per line). Optional
//! `VIBEX_UI_DRIVER_SIZE=<W>x<H>` sets the initial window size at launch.
//!
//! Each command replies with a single JSON line on stdout:
//!
//! - `ping` / `state`
//! - `appearance <light|dark|system>`
//! - `theme <theme_id>`
//! - `mode <project|bot>`
//! - `onboarding <open|close>`
//! - `settings <open|close>`
//! - `resize <W>x<H>`
//! - `inspector` (requires `--features driver`)
//! - `wait <ms>`
//! - `screenshot <path.png>` (captures the current window non-intrusively via `cua-driver`)
//! - `quit`

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use gpui::{AnyWindowHandle, App, AppContext as _, WeakEntity, px, size};
use gpui_component::ActiveTheme as _;
use serde_json::{Value, json};
use vibex_computer::{ComputerEngine as _, CuaDriverCli, DRIVER_COMMAND, DRIVER_PATH_ENV};
use vibex_desktop_model::ThemeMode as ModelThemeMode;

use super::VibexWorkbench;
use crate::{MIN_HEIGHT, MIN_WIDTH};

pub const UI_DRIVER_ENV: &str = "VIBEX_UI_DRIVER";
pub const UI_DRIVER_SIZE_ENV: &str = "VIBEX_UI_DRIVER_SIZE";
const MAX_WAIT_MS: u64 = 60_000;
const MAX_WINDOW_DIM: u32 = 7680;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverSource {
    Stdin,
    ScriptFile(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhatsNewDriverAction {
    Open,
    Subtle,
    Multi,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverCommand {
    Ping,
    State,
    Appearance(ModelThemeMode),
    Theme(String),
    Mode {
        bot_mode: bool,
    },
    Onboarding {
        open: bool,
        renderer: Option<crate::onboarding_nsh::OnboardingRenderer>,
    },
    Settings {
        open: bool,
    },
    WhatsNew(WhatsNewDriverAction),
    OpenFile {
        path: String,
    },
    OpenHex {
        path: String,
    },
    OpenBotDoc {
        path: String,
    },
    Resize {
        width: u32,
        height: u32,
    },
    Inspector,
    Wait {
        ms: u64,
    },
    Screenshot {
        path: PathBuf,
    },
    Quit,
}

pub fn parse_window_dimensions(raw: &str) -> Result<(u32, u32), String> {
    let trimmed = raw.trim();
    let Some((w_str, h_str)) = trimmed.split_once('x').or_else(|| trimmed.split_once('X')) else {
        return Err(format!(
            "expected <width>x<height> (e.g. 1280x820), got `{trimmed}`"
        ));
    };
    let width = w_str
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("invalid width `{w_str}`"))?;
    let height = h_str
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("invalid height `{h_str}`"))?;
    if width < MIN_WIDTH || height < MIN_HEIGHT {
        return Err(format!(
            "window size {width}x{height} is smaller than minimum {MIN_WIDTH}x{MIN_HEIGHT}"
        ));
    }
    if width > MAX_WINDOW_DIM || height > MAX_WINDOW_DIM {
        return Err(format!(
            "window size {width}x{height} exceeds maximum {MAX_WINDOW_DIM}x{MAX_WINDOW_DIM}"
        ));
    }
    Ok((width, height))
}

pub fn initial_window_size() -> Option<(u32, u32)> {
    let raw = std::env::var(UI_DRIVER_SIZE_ENV).ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    match parse_window_dimensions(&raw) {
        Ok(dims) => Some(dims),
        Err(err) => {
            eprintln!("vibex-ui-driver: ignoring invalid {UI_DRIVER_SIZE_ENV}: {err}");
            None
        }
    }
}

pub fn configured_driver_source() -> Option<DriverSource> {
    let raw = std::env::var(UI_DRIVER_ENV).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" || trimmed.eq_ignore_ascii_case("off") {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("stdin") || trimmed == "-" {
        Some(DriverSource::Stdin)
    } else {
        Some(DriverSource::ScriptFile(PathBuf::from(trimmed)))
    }
}

pub fn parse_driver_command(line: &str) -> Result<Option<DriverCommand>, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Ok(None);
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let verb = parts.next().unwrap_or_default().to_ascii_lowercase();
    let rest = parts.next().map(str::trim).unwrap_or_default();

    match verb.as_str() {
        "ping" => Ok(Some(DriverCommand::Ping)),
        "state" => Ok(Some(DriverCommand::State)),
        "appearance" => match rest.to_ascii_lowercase().as_str() {
            "light" => Ok(Some(DriverCommand::Appearance(ModelThemeMode::Light))),
            "dark" => Ok(Some(DriverCommand::Appearance(ModelThemeMode::Dark))),
            "system" => Ok(Some(DriverCommand::Appearance(ModelThemeMode::System))),
            other => Err(format!(
                "appearance expects `light`, `dark`, or `system`, got `{other}`"
            )),
        },
        "theme" => {
            if rest.is_empty() {
                Err("theme expects a theme id (e.g. `theme vibex-dark`)".to_string())
            } else {
                Ok(Some(DriverCommand::Theme(rest.to_string())))
            }
        }
        "mode" => match rest.to_ascii_lowercase().as_str() {
            "project" | "code" | "agent" => Ok(Some(DriverCommand::Mode { bot_mode: false })),
            "bot" => Ok(Some(DriverCommand::Mode { bot_mode: true })),
            other => Err(format!("mode expects `project` or `bot`, got `{other}`")),
        },
        "onboarding" => match rest.to_ascii_lowercase().as_str() {
            "open" | "on" => Ok(Some(DriverCommand::Onboarding {
                open: true,
                renderer: None,
            })),
            "nsh" | "open-nsh" => Ok(Some(DriverCommand::Onboarding {
                open: true,
                renderer: Some(crate::onboarding_nsh::OnboardingRenderer::Nsh),
            })),
            "gpui" | "open-gpui" => Ok(Some(DriverCommand::Onboarding {
                open: true,
                renderer: Some(crate::onboarding_nsh::OnboardingRenderer::Gpui),
            })),
            "close" | "off" | "skip" => Ok(Some(DriverCommand::Onboarding {
                open: false,
                renderer: None,
            })),
            other => Err(format!(
                "onboarding expects `open`, `nsh`, `gpui`, or `close`, got `{other}`"
            )),
        },
        "settings" => match rest.to_ascii_lowercase().as_str() {
            "open" | "on" => Ok(Some(DriverCommand::Settings { open: true })),
            "close" | "off" => Ok(Some(DriverCommand::Settings { open: false })),
            other => Err(format!("settings expects `open` or `close`, got `{other}`")),
        },
        "whats-new" | "whats_new" => match rest.to_ascii_lowercase().as_str() {
            "open" | "modal" | "on" => {
                Ok(Some(DriverCommand::WhatsNew(WhatsNewDriverAction::Open)))
            }
            "subtle" | "card" => Ok(Some(DriverCommand::WhatsNew(WhatsNewDriverAction::Subtle))),
            "multi" => Ok(Some(DriverCommand::WhatsNew(WhatsNewDriverAction::Multi))),
            "close" | "off" => Ok(Some(DriverCommand::WhatsNew(WhatsNewDriverAction::Close))),
            other => Err(format!(
                "whats-new expects `open`, `subtle`, `multi`, or `close`, got `{other}`"
            )),
        },
        "open-file" | "open_file" => {
            if rest.is_empty() {
                Err("open-file expects a file path".to_string())
            } else {
                Ok(Some(DriverCommand::OpenFile {
                    path: rest.to_string(),
                }))
            }
        }
        "open-hex" | "open_hex" => {
            if rest.is_empty() {
                Err("open-hex expects a file path".to_string())
            } else {
                Ok(Some(DriverCommand::OpenHex {
                    path: rest.to_string(),
                }))
            }
        }
        "open-bot-doc" | "open_bot_doc" => {
            if rest.is_empty() {
                Err("open-bot-doc expects a file path".to_string())
            } else {
                Ok(Some(DriverCommand::OpenBotDoc {
                    path: rest.to_string(),
                }))
            }
        }
        "resize" => {
            let (width, height) = parse_window_dimensions(rest)?;
            Ok(Some(DriverCommand::Resize { width, height }))
        }
        "inspector" => Ok(Some(DriverCommand::Inspector)),
        "wait" | "sleep" => {
            let ms = rest
                .parse::<u64>()
                .map_err(|_| format!("wait expects milliseconds, got `{rest}`"))?;
            Ok(Some(DriverCommand::Wait {
                ms: ms.min(MAX_WAIT_MS),
            }))
        }
        "screenshot" => {
            if rest.is_empty() {
                Err("screenshot expects an output file path".to_string())
            } else {
                Ok(Some(DriverCommand::Screenshot {
                    path: PathBuf::from(rest),
                }))
            }
        }
        "quit" | "exit" => Ok(Some(DriverCommand::Quit)),
        _ => Err(format!("unknown driver command `{verb}`")),
    }
}

fn emit_driver_reply(reply: &Value) {
    if let Ok(serialized) = serde_json::to_string(reply) {
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{serialized}");
        let _ = stdout.flush();
    }
}

async fn capture_process_window_png(output_path: &Path) -> Result<Value, String> {
    let driver_bin = std::env::var(DRIVER_PATH_ENV)
        .ok()
        .filter(|val| !val.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DRIVER_COMMAND));
    let cli = CuaDriverCli::new(driver_bin);
    let pid_target = format!("pid:{}", std::process::id());
    let shot = match cli.screenshot(Some(&pid_target), None).await {
        Ok(Some(shot)) => shot,
        Ok(None) => cli
            .screenshot(None, None)
            .await
            .map_err(|err| format!("screenshot capture failed: {err}"))?
            .ok_or_else(|| "driver returned no screenshot payload".to_string())?,
        Err(_) => cli
            .screenshot(None, None)
            .await
            .map_err(|err| format!("screenshot capture failed (ensure `cua-driver` is installed or set {DRIVER_PATH_ENV}): {err}"))?
            .ok_or_else(|| "driver returned no screenshot payload".to_string())?,
    };
    let bytes = BASE64_STANDARD
        .decode(shot.base64.trim())
        .map_err(|err| format!("failed to decode screenshot base64: {err}"))?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create screenshot directory: {err}"))?;
    }
    fs::write(output_path, &bytes).map_err(|err| {
        format!(
            "failed to write screenshot `{}`: {err}",
            output_path.display()
        )
    })?;
    Ok(json!({
        "ok": true,
        "command": "screenshot",
        "path": output_path.to_string_lossy(),
        "width": shot.width,
        "height": shot.height,
        "bytes": bytes.len(),
    }))
}

fn execute_sync_command(
    cmd: &DriverCommand,
    workbench: &WeakEntity<VibexWorkbench>,
    window_handle: AnyWindowHandle,
    cx: &mut App,
) -> Result<Value, String> {
    cx.update_window(window_handle, |_, window, cx| {
        let Some(entity) = workbench.upgrade() else {
            return Err("workbench entity is no longer mounted".to_string());
        };
        match cmd {
            DriverCommand::Ping => Ok(json!({ "ok": true, "command": "ping" })),
            DriverCommand::State => {
                let bounds = window.bounds();
                let is_dark = cx.theme().is_dark();
                let snapshot = entity.read(cx);
                let active_theme_id = if is_dark {
                    snapshot.ui_state.appearance.theme_selection.dark.clone()
                } else {
                    snapshot.ui_state.appearance.theme_selection.light.clone()
                };
                Ok(json!({
                    "ok": true,
                    "command": "state",
                    "appearance": if is_dark { "dark" } else { "light" },
                    "activeThemeId": active_theme_id,
                    "lightThemeId": snapshot.ui_state.appearance.theme_selection.light,
                    "darkThemeId": snapshot.ui_state.appearance.theme_selection.dark,
                    "botMode": snapshot.bot_shell.bot_mode,
                    "onboardingOpen": snapshot.onboarding.open,
                    "settingsOpen": snapshot.settings_open,
                    "whatsNewModalOpen": snapshot.whats_new.is_modal_open(),
                    "whatsNewSubtleVisible": snapshot.whats_new.is_subtle_visible(),
                    "selectedSessionId": snapshot.selected_session_id.as_ref().map(|id| id.as_str()),
                    "windowWidth": f32::from(bounds.size.width),
                    "windowHeight": f32::from(bounds.size.height),
                }))
            }
            DriverCommand::Appearance(mode) => {
                let mode = *mode;
                entity.update(cx, |this, cx| {
                    this.set_theme(mode, window, cx);
                });
                window.refresh();
                Ok(json!({
                    "ok": true,
                    "command": "appearance",
                    "appearance": if cx.theme().is_dark() { "dark" } else { "light" },
                }))
            }
            DriverCommand::Theme(theme_id) => {
                let Some(def) = vibex_ui::THEMES.iter().find(|t| t.id == theme_id) else {
                    return Err(format!("unknown built-in theme id `{theme_id}`"));
                };
                let target_mode = if def.mode.is_dark() {
                    ModelThemeMode::Dark
                } else {
                    ModelThemeMode::Light
                };
                entity.update(cx, |this, cx| {
                    this.set_theme_variant(def.mode, def.id, window, cx);
                    this.set_theme(target_mode, window, cx);
                });
                window.refresh();
                Ok(json!({
                    "ok": true,
                    "command": "theme",
                    "themeId": def.id,
                    "appearance": if def.mode.is_dark() { "dark" } else { "light" },
                }))
            }
            DriverCommand::Mode { bot_mode } => {
                let bot_mode = *bot_mode;
                entity.update(cx, |this, cx| {
                    if bot_mode {
                        this.enter_bot_mode(cx);
                    } else {
                        this.exit_bot_mode(cx);
                    }
                });
                window.refresh();
                Ok(json!({
                    "ok": true,
                    "command": "mode",
                    "botMode": bot_mode,
                }))
            }
            DriverCommand::Onboarding { open, renderer } => {
                let open = *open;
                let renderer = *renderer;
                entity.update(cx, |this, cx| {
                    if let Some(target_renderer) = renderer {
                        this.onboarding.stop_nsh_host(cx);
                        this.onboarding.renderer = target_renderer;
                    }
                    this.onboarding.open = open;
                    if !open {
                        this.onboarding.stop_nsh_host(cx);
                        this.ui_state.onboarding.mark_auto_skipped(None);
                    }
                    cx.notify();
                });
                window.refresh();
                Ok(json!({
                    "ok": true,
                    "command": "onboarding",
                    "open": open,
                }))
            }
            DriverCommand::Settings { open } => {
                let open = *open;
                entity.update(cx, |this, cx| {
                    this.settings_open = open;
                    cx.notify();
                });
                window.refresh();
                Ok(json!({
                    "ok": true,
                    "command": "settings",
                    "open": open,
                }))
            }
            DriverCommand::WhatsNew(action) => {
                let action = *action;
                entity.update(cx, |this, cx| match action {
                    WhatsNewDriverAction::Open => {
                        this.apply_whats_new_preview(vibex_ui::WhatsNewPreviewMode::Modal, cx);
                    }
                    WhatsNewDriverAction::Subtle => {
                        this.apply_whats_new_preview(vibex_ui::WhatsNewPreviewMode::Subtle, cx);
                    }
                    WhatsNewDriverAction::Multi => {
                        this.apply_whats_new_preview(vibex_ui::WhatsNewPreviewMode::Multi, cx);
                    }
                    WhatsNewDriverAction::Close => {
                        this.close_whats_new_for_driver(window, cx);
                    }
                });
                window.refresh();
                let snapshot = entity.read(cx);
                Ok(json!({
                    "ok": true,
                    "command": "whats-new",
                    "modalOpen": snapshot.whats_new.is_modal_open(),
                    "subtleVisible": snapshot.whats_new.is_subtle_visible(),
                }))
            }
            DriverCommand::OpenFile { path } => {
                let target = path.clone();
                entity.update(cx, |this, cx| {
                    this.exit_bot_mode(cx);
                    this.code_workbench.update(cx, |cw, cx| {
                        cw.open_file(target.clone(), false, window, cx);
                    });
                    this.reveal_code_preview(cx);
                });
                window.refresh();
                Ok(json!({
                    "ok": true,
                    "command": "open-file",
                    "path": path,
                }))
            }
            DriverCommand::OpenHex { path } => {
                let target = path.clone();
                entity.update(cx, |this, cx| {
                    this.exit_bot_mode(cx);
                    this.code_workbench.update(cx, |cw, cx| {
                        cw.open_file(target.clone(), false, window, cx);
                        cw.open_hex(target.clone(), cx);
                    });
                    this.reveal_code_preview(cx);
                });
                window.refresh();
                Ok(json!({
                    "ok": true,
                    "command": "open-hex",
                    "path": path,
                }))
            }
            DriverCommand::OpenBotDoc { path } => {
                let target = path.clone();
                let opened = entity.update(cx, |this, cx| {
                    this.enter_bot_mode(cx);
                    let bot_id = this
                        .bot_shell
                        .selected_bot_id
                        .clone()
                        .or_else(|| this.bot_shell.bots.first().map(|b| b.id.clone()));
                    if let Some(bot_id) = bot_id {
                        this.open_bot_document_in_stage(bot_id, target.clone(), cx);
                        true
                    } else {
                        false
                    }
                });
                window.refresh();
                Ok(json!({
                    "ok": true,
                    "command": "open-bot-doc",
                    "path": path,
                    "opened": opened,
                }))
            }
            DriverCommand::Resize { width, height } => {
                window.resize(size(px(*width as f32), px(*height as f32)));
                window.refresh();
                Ok(json!({
                    "ok": true,
                    "command": "resize",
                    "width": width,
                    "height": height,
                }))
            }
            DriverCommand::Inspector => {
                #[cfg(any(feature = "driver", debug_assertions))]
                {
                    window.toggle_inspector(cx);
                    Ok(json!({ "ok": true, "command": "inspector", "toggled": true }))
                }
                #[cfg(not(any(feature = "driver", debug_assertions)))]
                {
                    Err("inspector requires a debug build or `--features driver`".to_string())
                }
            }
            DriverCommand::Quit => {
                cx.quit();
                Ok(json!({ "ok": true, "command": "quit" }))
            }
            DriverCommand::Wait { .. } | DriverCommand::Screenshot { .. } => {
                unreachable!("async driver commands handled on executor")
            }
        }
    })
    .map_err(|err| format!("failed to access workbench window: {err}"))?
}

/// Attaches the non-intrusive command driver when `VIBEX_UI_DRIVER` is set.
pub fn attach_if_configured(
    workbench: WeakEntity<VibexWorkbench>,
    window_handle: AnyWindowHandle,
    cx: &mut App,
) {
    let Some(source) = configured_driver_source() else {
        return;
    };

    let (tx, mut rx) = futures_channel::mpsc::unbounded::<String>();
    std::thread::Builder::new()
        .name("vibex-ui-driver-io".to_string())
        .spawn(move || match source {
            DriverSource::Stdin => {
                let stdin = std::io::stdin();
                for line in BufReader::new(stdin.lock()).lines() {
                    match line {
                        Ok(text) => {
                            if tx.unbounded_send(text).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
            DriverSource::ScriptFile(path) => match fs::read_to_string(&path) {
                Ok(contents) => {
                    for line in contents.lines() {
                        if tx.unbounded_send(line.to_string()).is_err() {
                            break;
                        }
                    }
                }
                Err(err) => {
                    emit_driver_reply(&json!({
                        "ok": false,
                        "error": format!("failed to read driver script `{}`: {err}", path.display())
                    }));
                }
            },
        })
        .ok();

    let tokio_handle = gpui_tokio::Tokio::handle(cx);
    cx.spawn(async move |cx| {
        use futures_util::StreamExt as _;
        // Give the initial window frame a moment to paint before processing script lines.
        cx.background_executor()
            .timer(Duration::from_millis(120))
            .await;

        while let Some(raw_line) = rx.next().await {
            let parsed = match parse_driver_command(&raw_line) {
                Ok(Some(cmd)) => cmd,
                Ok(None) => continue,
                Err(err) => {
                    emit_driver_reply(&json!({ "ok": false, "error": err }));
                    continue;
                }
            };

            match parsed {
                DriverCommand::Wait { ms } => {
                    cx.background_executor()
                        .timer(Duration::from_millis(ms))
                        .await;
                    emit_driver_reply(&json!({ "ok": true, "command": "wait", "ms": ms }));
                }
                DriverCommand::Screenshot { path } => {
                    // Let pending theme/layout updates paint one frame before capturing.
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                    let outcome = tokio_handle
                        .spawn(async move { capture_process_window_png(&path).await })
                        .await;
                    match outcome {
                        Ok(Ok(reply)) => emit_driver_reply(&reply),
                        Ok(Err(err)) => emit_driver_reply(&json!({ "ok": false, "error": err })),
                        Err(err) => emit_driver_reply(&json!({
                            "ok": false,
                            "error": format!("screenshot task panicked: {err}")
                        })),
                    }
                }
                other => {
                    let is_quit = matches!(other, DriverCommand::Quit);
                    let wb = workbench.clone();
                    let result =
                        cx.update(|cx| execute_sync_command(&other, &wb, window_handle, cx));
                    match result {
                        Ok(reply) => emit_driver_reply(&reply),
                        Err(err) => emit_driver_reply(&json!({ "ok": false, "error": err })),
                    }
                    if is_quit {
                        break;
                    }
                }
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_driver_commands_and_comments() {
        assert_eq!(parse_driver_command("   # comment").unwrap(), None);
        assert_eq!(parse_driver_command("").unwrap(), None);
        assert_eq!(
            parse_driver_command("appearance dark").unwrap(),
            Some(DriverCommand::Appearance(ModelThemeMode::Dark))
        );
        assert_eq!(
            parse_driver_command("appearance light").unwrap(),
            Some(DriverCommand::Appearance(ModelThemeMode::Light))
        );
        assert_eq!(
            parse_driver_command("theme catppuccin-latte").unwrap(),
            Some(DriverCommand::Theme("catppuccin-latte".to_string()))
        );
        assert_eq!(
            parse_driver_command("mode bot").unwrap(),
            Some(DriverCommand::Mode { bot_mode: true })
        );
        assert_eq!(
            parse_driver_command("resize 1280x800").unwrap(),
            Some(DriverCommand::Resize {
                width: 1280,
                height: 800
            })
        );
        assert_eq!(
            parse_driver_command("wait 250").unwrap(),
            Some(DriverCommand::Wait { ms: 250 })
        );
        assert_eq!(
            parse_driver_command("screenshot /home/user/tmp/shot.png").unwrap(),
            Some(DriverCommand::Screenshot {
                path: PathBuf::from("/home/user/tmp/shot.png")
            })
        );
        assert_eq!(
            parse_driver_command("quit").unwrap(),
            Some(DriverCommand::Quit)
        );
        assert_eq!(
            parse_driver_command("whats-new open").unwrap(),
            Some(DriverCommand::WhatsNew(WhatsNewDriverAction::Open))
        );
        assert_eq!(
            parse_driver_command("whats-new subtle").unwrap(),
            Some(DriverCommand::WhatsNew(WhatsNewDriverAction::Subtle))
        );
        assert_eq!(
            parse_driver_command("whats-new multi").unwrap(),
            Some(DriverCommand::WhatsNew(WhatsNewDriverAction::Multi))
        );
        assert_eq!(
            parse_driver_command("whats-new close").unwrap(),
            Some(DriverCommand::WhatsNew(WhatsNewDriverAction::Close))
        );
    }

    #[test]
    fn rejects_invalid_window_sizes_and_unknown_commands() {
        assert!(parse_window_dimensions("200x200").is_err());
        assert!(parse_window_dimensions("1200").is_err());
        assert!(parse_driver_command("appearance neon").is_err());
        assert!(parse_driver_command("whats-new invalid").is_err());
        assert!(parse_driver_command("telepathy on").is_err());
    }
}
