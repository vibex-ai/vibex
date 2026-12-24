use std::io::Cursor;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, BorrowAppContext as _, Bounds, Entity, Global, QuitMode,
    SystemNotificationResponse, Window, WindowBounds, WindowDecorations, WindowOptions, px, size,
};
use gpui_component::Root;
use image::ImageReader;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
#[cfg(not(target_os = "linux"))]
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

use crate::app::VibexWorkbench;
use crate::locale::{self, ResolvedLocale};
use crate::{DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH};

const TRAY_EVENT_POLL_INTERVAL: Duration = Duration::from_millis(50);
const TRAY_ICON_BYTES: &[u8] = include_bytes!("../assets/app-icons/tray-icon.png");
const OPEN_ID: &str = "vibex-tray-open";
const NEW_SESSION_ID: &str = "vibex-tray-new-session";
const CONFIG_CENTER_ID: &str = "vibex-tray-config-center";
const SETTINGS_ID: &str = "vibex-tray-settings";
const COMPUTER_USE_ID: &str = "vibex-tray-computer-use";
const QUIT_ID: &str = "vibex-tray-quit";

struct TrayMenuItems {
    open: MenuItem,
    new_session: MenuItem,
    config_center: MenuItem,
    settings: MenuItem,
    computer_use: MenuItem,
    quit: MenuItem,
}

type PendingTrayAction = Box<dyn FnOnce(&Entity<VibexWorkbench>, &mut Window, &mut App)>;

pub(crate) struct SystemTray {
    _tray_icon: TrayIcon,
    items: TrayMenuItems,
    workbench: Entity<VibexWorkbench>,
    application_id: String,
    visible_window: Option<AnyWindowHandle>,
    restoring: bool,
    pending_actions: Vec<PendingTrayAction>,
    last_window_bounds: WindowBounds,
    locale: ResolvedLocale,
    quitting: bool,
}

impl Global for SystemTray {}

impl SystemTray {
    fn new(
        workbench: Entity<VibexWorkbench>,
        application_id: String,
        window: &mut Window,
        locale: ResolvedLocale,
    ) -> Result<Self, String> {
        let strings = locale::strings(locale);
        let items = TrayMenuItems {
            open: MenuItem::with_id(OPEN_ID, strings.tray_open_vibex, true, None),
            new_session: MenuItem::with_id(NEW_SESSION_ID, strings.sidebar_new_session, true, None),
            config_center: MenuItem::with_id(
                CONFIG_CENTER_ID,
                strings.sidebar_providers,
                true,
                None,
            ),
            settings: MenuItem::with_id(SETTINGS_ID, strings.settings, true, None),
            // The panel lives one click away from anywhere: it is the only
            // place a reader can watch a desktop Agent and stop it.
            computer_use: MenuItem::with_id(
                COMPUTER_USE_ID,
                locale::text_for(locale, "Computer use", "电脑操作", "電腦操作"),
                true,
                None,
            ),
            quit: MenuItem::with_id(QUIT_ID, strings.tray_quit_vibex, true, None),
        };
        let separator = PredefinedMenuItem::separator();
        let menu = Menu::with_items(&[
            &items.open,
            &items.new_session,
            &items.config_center,
            &items.settings,
            &items.computer_use,
            &separator,
            &items.quit,
        ])
        .map_err(|error| format!("failed to create Vibex tray menu: {error}"))?;
        let icon = load_tray_icon()?;
        let tray_icon = TrayIconBuilder::new()
            .with_id("vibex-system-tray")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(true)
            .with_tooltip("Vibex")
            .with_icon(icon)
            .build()
            .map_err(|error| format!("failed to create Vibex tray icon: {error}"))?;

        Ok(Self {
            _tray_icon: tray_icon,
            items,
            workbench,
            application_id,
            visible_window: Some(window.window_handle()),
            restoring: false,
            pending_actions: Vec::new(),
            last_window_bounds: window.window_bounds(),
            locale,
            quitting: false,
        })
    }

    fn update_locale(&mut self, locale: ResolvedLocale) {
        if self.locale == locale {
            return;
        }
        let strings = locale::strings(locale);
        self.items.open.set_text(strings.tray_open_vibex);
        self.items.new_session.set_text(strings.sidebar_new_session);
        self.items.config_center.set_text(strings.sidebar_providers);
        self.items.settings.set_text(strings.settings);
        self.items.computer_use.set_text(locale::text_for(
            locale,
            "Computer use",
            "电脑操作",
            "電腦操作",
        ));
        self.items.quit.set_text(strings.tray_quit_vibex);
        self.locale = locale;
    }

    fn close_visible_window(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if self.quitting || self.visible_window != Some(window.window_handle()) {
            return true;
        }

        let workbench = self.workbench.read(cx);
        let run_in_background = workbench
            .ui_state()
            .desktop_behavior
            .close_behavior
            .runs_in_background()
            && !workbench.is_first_run_onboarding_open();
        if !run_in_background {
            cx.set_quit_mode(QuitMode::LastWindowClosed);
            self.quitting = true;
            return true;
        }

        self.last_window_bounds = window.window_bounds();
        self.workbench.update(cx, |workbench, cx| {
            workbench.prepare_for_window_close(window, cx)
        });
        self.visible_window = None;
        true
    }

    fn restore(&mut self, cx: &mut App) {
        if self.quitting {
            return;
        }
        if let Some(visible_window) = self.visible_window
            && activate_existing_window(visible_window, cx)
        {
            return;
        }
        self.visible_window = None;
        if self.restoring {
            return;
        }

        let workbench = self.workbench.clone();
        let visible_options =
            match workbench_window_options(self.application_id.clone(), self.last_window_bounds) {
                Ok(options) => options,
                Err(error) => {
                    eprintln!("failed to restore Vibex from the system tray: {error}");
                    return;
                }
            };
        self.restoring = true;
        let open_window = cx.open_window(visible_options, move |window, cx| {
            let (appearance, has_wallpaper) = {
                let wb = workbench.read(cx);
                (
                    wb.ui_state().appearance.clone(),
                    wb.background_image_path().is_some(),
                )
            };
            crate::theme::apply_workbench_window_backdrop(&appearance, has_wallpaper, window);
            window.on_window_should_close(cx, handle_window_close);
            cx.new(|cx| {
                use gpui::Styled as _;
                Root::new(workbench, window, cx).bg(gpui::transparent_black())
            })
        });
        cx.spawn(async move |cx| {
            let result = open_window.await;
            cx.update(|cx| {
                if cx.has_global::<SystemTray>() {
                    cx.update_global::<SystemTray, _>(|tray, cx| tray.finish_restore(result, cx));
                }
            });
        })
        .detach();
    }

    fn finish_restore(&mut self, result: anyhow::Result<gpui::WindowHandle<Root>>, cx: &mut App) {
        self.restoring = false;
        let pending_actions = std::mem::take(&mut self.pending_actions);
        let visible_window = match result {
            Ok(window) => window,
            Err(error) => {
                eprintln!("failed to restore Vibex from the system tray: {error}");
                return;
            }
        };

        if self.quitting {
            let _ = visible_window.update(cx, |_, window, _| window.remove_window());
            return;
        }

        let visible_window: AnyWindowHandle = visible_window.into();
        self.visible_window = Some(visible_window);
        let workbench = self.workbench.clone();
        if let Err(error) = visible_window.update(cx, |_, window, cx| {
            workbench.update(cx, |workbench, cx| workbench.bind_to_window(window, cx));
            window.activate_window();
        }) {
            eprintln!("failed to activate the restored Vibex window: {error}");
            self.visible_window = None;
            return;
        }
        cx.activate(true);

        for action in pending_actions {
            let workbench = self.workbench.clone();
            let _ = visible_window.update(cx, move |_, window, cx| action(&workbench, window, cx));
        }
    }

    fn with_visible_window(
        &mut self,
        cx: &mut App,
        action: impl FnOnce(&Entity<VibexWorkbench>, &mut Window, &mut App) + 'static,
    ) {
        self.restore(cx);
        if let Some(window_handle) = self.visible_window {
            let workbench = self.workbench.clone();
            let _ = window_handle.update(cx, move |_, window, cx| action(&workbench, window, cx));
        } else if self.restoring {
            self.pending_actions.push(Box::new(action));
        }
    }

    /// Brings the window forward because a second launch asked for it.
    ///
    /// This is the same path the menu bar's "Open Vibex" item takes, including
    /// the reopen of a window that was closed to the tray: a launch that finds
    /// the shell running must land on the workbench, not on nothing.
    fn handle_second_launch(&mut self, cx: &mut App) {
        self.restore(cx);
    }

    /// Brings the workbench forward and selects the session named by a clicked
    /// system notification. The notification tag is the session id (see
    /// `VibexWorkbench::notify_for_timeline_events`), so a click lands the user
    /// on the agent that raised the notification.
    fn focus_session_from_notification(&mut self, session_id: &str, cx: &mut App) {
        let session_id = session_id.to_string();
        self.with_visible_window(cx, move |workbench, _window, cx| {
            workbench.update(cx, |workbench, cx| {
                workbench.focus_session_from_notification(&session_id, cx);
            });
        });
    }

    fn handle_menu_event(&mut self, event: MenuEvent, cx: &mut App) {
        match event.id.as_ref() {
            OPEN_ID => self.restore(cx),
            NEW_SESSION_ID => self.with_visible_window(cx, |workbench, window, cx| {
                workbench.update(cx, |workbench, cx| {
                    workbench.open_new_session_from_tray(window, cx)
                });
            }),
            CONFIG_CENTER_ID => self.with_visible_window(cx, |workbench, _, cx| {
                workbench.update(cx, |workbench, cx| workbench.open_management_from_tray(cx));
            }),
            SETTINGS_ID => self.with_visible_window(cx, |workbench, window, cx| {
                workbench.update(cx, |workbench, cx| {
                    workbench.open_settings_from_tray(window, cx)
                });
            }),
            COMPUTER_USE_ID => self.with_visible_window(cx, |workbench, _, cx| {
                workbench.update(cx, |workbench, cx| workbench.open_computer_panel(cx));
            }),
            QUIT_ID => {
                self.quitting = true;
                self.pending_actions.clear();
                cx.quit();
            }
            _ => {}
        }
    }
}

pub(crate) fn initialize(
    workbench: Entity<VibexWorkbench>,
    application_id: String,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if !gtk::is_initialized() {
        gtk::init()
            .map_err(|error| format!("failed to initialize GTK for system tray: {error}"))?;
    }

    let resolved_locale = workbench.read(cx).resolved_locale_for_tray();
    let tray = SystemTray::new(workbench, application_id, window, resolved_locale)?;
    cx.set_global(tray);
    cx.on_system_notification_response(handle_notification_response);
    cx.set_quit_mode(QuitMode::Explicit);
    poll_events(cx);
    Ok(())
}

pub(crate) fn handle_window_close(window: &mut Window, cx: &mut App) -> bool {
    if !cx.has_global::<SystemTray>() {
        return true;
    }
    cx.update_global::<SystemTray, _>(|tray, cx| tray.close_visible_window(window, cx))
}

/// Restores the workbench window for a platform reopen request, which is the
/// surface a macOS Dock click on the app icon reaches and the same one the menu
/// bar "Open Vibex" item offers. The tray global is absent when Vibex could not
/// install a menu bar entry; that run quits with its last window, so it has
/// nothing to restore.
pub fn handle_reopen(cx: &mut App) {
    if !cx.has_global::<SystemTray>() {
        return;
    }
    cx.update_global::<SystemTray, _>(|tray, cx| tray.restore(cx));
}

/// Restores the workbench because another launch asked for this window.
///
/// Opening Vibex while it is already running is not a request for a second
/// window: the new process forwarded the launch here and exited, so all that is
/// left is to raise the workbench. The tray owns the restore path that also
/// reopens a window closed to the menu bar; a run without a menu bar entry
/// quits with its last window, so any window it still has can be raised
/// directly.
pub fn handle_second_launch(cx: &mut App) {
    if cx.has_global::<SystemTray>() {
        cx.update_global::<SystemTray, _>(|tray, cx| tray.handle_second_launch(cx));
        return;
    }
    let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) else {
        return;
    };
    if window
        .update(cx, |_, window, _| window.activate_window())
        .is_ok()
    {
        cx.activate(true);
    }
}

/// Handles a click on a system notification by bringing the workbench forward
/// and selecting the session that produced it. The tag a notification was
/// posted with is its session id, so a click returns the user to the agent that
/// raised it. The tray global owns the window that has to be restored; without
/// a menu bar entry there is nothing to focus.
pub fn handle_notification_response(response: SystemNotificationResponse, cx: &mut App) {
    if !cx.has_global::<SystemTray>() {
        return;
    }
    let session_id = response.tag.to_string();
    cx.update_global::<SystemTray, _>(|tray, cx| {
        tray.focus_session_from_notification(&session_id, cx)
    });
}

pub(crate) fn update_locale(locale: ResolvedLocale, cx: &mut App) {
    if cx.has_global::<SystemTray>() {
        cx.update_global::<SystemTray, _>(|tray, _| tray.update_locale(locale));
    }
}

fn poll_events(cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(TRAY_EVENT_POLL_INTERVAL)
                .await;
            let should_stop = cx.update(|cx| {
                #[cfg(target_os = "linux")]
                while gtk::events_pending() {
                    gtk::main_iteration_do(false);
                }

                if !cx.has_global::<SystemTray>() {
                    return true;
                }
                while let Ok(event) = MenuEvent::receiver().try_recv() {
                    cx.update_global::<SystemTray, _>(|tray, cx| tray.handle_menu_event(event, cx));
                }
                #[cfg(not(target_os = "linux"))]
                while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                    if matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    ) {
                        cx.update_global::<SystemTray, _>(|tray, cx| tray.restore(cx));
                    }
                }
                false
            });
            if should_stop {
                break;
            }
        }
    })
    .detach();
}

fn activate_existing_window(window_handle: AnyWindowHandle, cx: &mut App) -> bool {
    if window_handle
        .update(cx, |_, window, _| window.activate_window())
        .is_err()
    {
        return false;
    }
    cx.activate(true);
    true
}

fn load_tray_icon() -> Result<Icon, String> {
    let image = ImageReader::new(Cursor::new(TRAY_ICON_BYTES))
        .with_guessed_format()
        .map_err(|error| format!("failed to detect Vibex tray icon format: {error}"))?
        .decode()
        .map_err(|error| format!("failed to decode Vibex tray icon: {error}"))?
        .into_rgba8();
    let (width, height) = image.dimensions();
    Icon::from_rgba(image.into_raw(), width, height)
        .map_err(|error| format!("failed to load Vibex tray icon pixels: {error}"))
}

fn workbench_window_options(
    application_id: String,
    window_bounds: WindowBounds,
) -> Result<WindowOptions, String> {
    Ok(WindowOptions {
        window_bounds: Some(normalized_window_bounds(window_bounds)),
        // A restored window has to reach the taskbar with the same name the
        // first one did, or the button loses its label again.
        titlebar: Some(crate::workbench_titlebar(&application_id)),
        app_id: Some(application_id),
        icon: Some(crate::assets::window_icon()?),
        window_min_size: Some(size(px(MIN_WIDTH as f32), px(MIN_HEIGHT as f32))),
        window_decorations: Some(WindowDecorations::Client),
        #[cfg(target_os = "linux")]
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    })
}

fn normalized_window_bounds(bounds: WindowBounds) -> WindowBounds {
    let restore_bounds = bounds.get_bounds();
    if f32::from(restore_bounds.size.width) <= 0.0 || f32::from(restore_bounds.size.height) <= 0.0 {
        WindowBounds::Windowed(Bounds::new(
            restore_bounds.origin,
            size(px(DEFAULT_WIDTH as f32), px(DEFAULT_HEIGHT as f32)),
        ))
    } else {
        bounds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icon_is_high_contrast_and_rounded() {
        let icon = image::load_from_memory_with_format(TRAY_ICON_BYTES, image::ImageFormat::Png)
            .expect("bundled tray icon should decode")
            .into_rgba8();

        assert_eq!(icon.dimensions(), (128, 128));
        assert_eq!(*icon.get_pixel(0, 0), image::Rgba([0, 0, 0, 0]));
        assert!(icon.pixels().any(|pixel| pixel.0 == [255, 255, 255, 255]));
    }

    /// A Dock click on macOS arrives as a platform reopen request, and GPUI only
    /// exposes that handler on the application, so the entry point owns the
    /// registration while the tray owns the restore path.
    #[test]
    fn the_entry_point_registers_the_reopen_handler_for_the_tray() {
        let entry_point = include_str!("main.rs");
        assert!(
            entry_point.contains("application.on_reopen(system_tray::handle_reopen);"),
            "the desktop entry point must register the tray reopen handler"
        );

        let source = include_str!("system_tray.rs");
        let reopen = source
            .split_once("pub fn handle_reopen(")
            .and_then(|(_, tail)| tail.split_once("\npub(crate) fn update_locale("))
            .map(|(body, _)| body)
            .expect("the tray reopen handler should remain inspectable");
        assert!(
            reopen.contains("tray.restore(cx)"),
            "the reopen handler must restore the window through the tray's restore path"
        );
    }

    /// Vibex quits with its last window when it could not install a menu bar
    /// entry, so a reopen request has nothing to restore.
    #[gpui::test]
    fn reopen_without_a_tray_global_is_ignored(cx: &mut gpui::TestAppContext) {
        cx.update(handle_reopen);
    }

    /// A launch that found Vibex already running forwarded its request here, so
    /// the running shell has to raise the workbench instead of dropping it.
    #[test]
    fn a_second_launch_restores_the_running_window() {
        let source = include_str!("system_tray.rs");
        let handler = source
            .split_once("pub fn handle_second_launch(")
            .and_then(|(_, tail)| tail.split_once("\npub fn handle_notification_response("))
            .map(|(body, _)| body)
            .expect("the second-launch handler should remain inspectable");
        assert!(
            handler.contains("tray.handle_second_launch(cx)"),
            "the second launch must be handed to the tray that owns the window"
        );
        assert!(
            handler.contains("window.activate_window()"),
            "a shell without a menu bar entry still has a window to raise"
        );

        let method = source
            .split_once("fn handle_second_launch(&mut self, cx: &mut App)")
            .and_then(|(_, tail)| tail.split_once("\n    fn focus_session_from_notification("))
            .map(|(body, _)| body)
            .expect("the tray restore path should remain inspectable");
        assert!(
            method.contains("self.restore(cx)"),
            "a second launch restores the same window the menu bar item opens"
        );
    }

    /// Without a menu bar entry there is no window to raise, so a forwarding
    /// launch is ignored rather than panicking.
    #[gpui::test]
    fn second_launch_without_a_tray_global_is_ignored(cx: &mut gpui::TestAppContext) {
        cx.update(handle_second_launch);
    }

    /// A click on a system notification has to bring the workbench forward and
    /// select the session it names, which is only possible while the tray
    /// global owns the window.
    #[test]
    fn the_tray_registers_the_notification_response_handler() {
        let source = include_str!("system_tray.rs");
        let initialize = source
            .split_once("pub(crate) fn initialize(")
            .and_then(|(_, tail)| tail.split_once("\npub(crate) fn handle_window_close("))
            .map(|(body, _)| body)
            .expect("the tray initializer should remain inspectable");
        assert!(
            initialize
                .contains("cx.on_system_notification_response(handle_notification_response);"),
            "the tray initializer must register the notification response handler"
        );

        let handler = source
            .split_once("pub fn handle_notification_response(")
            .and_then(|(_, tail)| tail.split_once("\npub(crate) fn update_locale("))
            .map(|(body, _)| body)
            .expect("the notification response handler should remain inspectable");
        assert!(
            handler.contains("focus_session_from_notification"),
            "the notification response handler must focus the session it names"
        );
    }

    /// Without a menu bar entry there is no window for the handler to restore,
    /// so a notification click is ignored rather than panicking.
    #[gpui::test]
    fn notification_response_without_a_tray_global_is_ignored(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            handle_notification_response(
                SystemNotificationResponse {
                    tag: "session_0123456789abcdef".into(),
                    action_id: None,
                },
                cx,
            );
        });
    }

    #[test]
    fn invalid_restore_bounds_fall_back_to_the_desktop_default() {
        let bounds = WindowBounds::Windowed(Bounds::new(
            gpui::point(px(24.0), px(36.0)),
            size(px(0.0), px(0.0)),
        ));

        let normalized = normalized_window_bounds(bounds);

        assert_eq!(
            normalized.get_bounds(),
            Bounds::new(
                gpui::point(px(24.0), px(36.0)),
                size(px(DEFAULT_WIDTH as f32), px(DEFAULT_HEIGHT as f32)),
            )
        );
    }

    #[test]
    fn restored_window_preserves_maximized_state() {
        let restored = Bounds::new(gpui::point(px(40.0), px(60.0)), size(px(1280.0), px(820.0)));

        assert_eq!(
            normalized_window_bounds(WindowBounds::Maximized(restored)),
            WindowBounds::Maximized(restored)
        );
    }

    struct TrayWindowProbe;

    impl gpui::Render for TrayWindowProbe {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
        }
    }

    #[gpui::test]
    fn stale_visible_window_handle_does_not_block_restore(cx: &mut gpui::TestAppContext) {
        let window = cx.add_window(|_, _| TrayWindowProbe);
        let handle: AnyWindowHandle = window.into();

        cx.update(|cx| {
            assert!(activate_existing_window(handle, cx));
            handle
                .update(cx, |_, window, _| window.remove_window())
                .expect("tray window probe should close");
            assert!(!activate_existing_window(handle, cx));
        });
    }

    #[gpui::test]
    async fn retained_workbench_entity_can_be_rehosted_after_its_window_closes(
        cx: &mut gpui::TestAppContext,
    ) {
        let workbench = cx.update(|cx| cx.new(|_| TrayWindowProbe));
        let first_workbench = workbench.clone();
        let first_window = cx
            .update(|cx| cx.open_window(Default::default(), move |_, _| first_workbench))
            .await
            .expect("first tray window probe should open");
        cx.update(|cx| {
            first_window
                .update(cx, |_, window, _| window.remove_window())
                .expect("first tray window probe should close");
        });

        let restored_workbench = workbench.clone();
        let restored_window = cx
            .update(|cx| cx.open_window(Default::default(), move |_, _| restored_workbench))
            .await
            .expect("restored tray window probe should open");

        assert_eq!(
            restored_window
                .entity(cx)
                .expect("restored tray window probe should have a root"),
            workbench
        );
    }
}
