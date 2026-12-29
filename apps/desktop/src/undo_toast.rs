//! Universal optimistic-execution Undo toast helper.
//!
//! Reversible desktop actions (archiving sessions, deleting or clearing queued
//! prompts, removing artifact comment pins, removing Bento tray widgets, or
//! deleting workflow steps) apply immediately without modal confirmation
//! dialogs and present a calm 6-second Undo bar on the window's [`hint_layer`].

use std::time::Duration;

use gpui::{Anchor, App, SharedString, Window};
use gpui_component::{Theme, notification::NotificationType};

use crate::{hint_layer, locale};

/// Standard duration (6 seconds) an Undo bar remains available before auto-dismissing.
pub const UNDO_TOAST_DURATION: Duration = Duration::from_secs(6);

/// Localized label for every Undo button across desktop toasts.
pub fn undo_action_label() -> &'static str {
    locale::text("Undo", "撤销", "復原")
}

/// Builds a family-scoped 6-second Undo [`hint_layer::Hint`].
pub fn build_undo_hint<F: Sized + 'static>(
    message: impl Into<SharedString>,
    on_undo: impl Fn(&mut Window, &mut App) + 'static,
) -> hint_layer::Hint {
    hint_layer::hint_notification(NotificationType::Info, message)
        .id::<F>()
        .timeout(UNDO_TOAST_DURATION)
        .action(undo_action_label(), move |_, window, cx| {
            on_undo(window, cx)
        })
}

/// Builds a subject-keyed 6-second Undo [`hint_layer::Hint`].
pub fn build_keyed_undo_hint<F: Sized + 'static>(
    key: impl Into<SharedString>,
    message: impl Into<SharedString>,
    on_undo: impl Fn(&mut Window, &mut App) + 'static,
) -> hint_layer::Hint {
    hint_layer::hint_notification(NotificationType::Info, message)
        .id_for::<F>(key)
        .timeout(UNDO_TOAST_DURATION)
        .action(undo_action_label(), move |_, window, cx| {
            on_undo(window, cx)
        })
}

/// Pushes an optimistic-action Undo toast onto `window`'s top-center hint layer.
///
/// Silently skips when `window` does not mount a `Base Root` (such as bare test
/// or overlay windows).
pub fn push_undo_toast<F: Sized + 'static>(
    window: &mut Window,
    message: impl Into<SharedString>,
    on_undo: impl Fn(&mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    if Theme::global(cx).notification.placement != Anchor::TopCenter {
        Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
    }
    let hint = build_undo_hint::<F>(message, on_undo);
    let _ = hint_layer::push_if_mounted(window, hint, cx);
}

/// Pushes a keyed optimistic-action Undo toast onto `window`'s top-center hint layer.
pub fn push_undo_toast_for_key<F: Sized + 'static>(
    window: &mut Window,
    key: impl Into<SharedString>,
    message: impl Into<SharedString>,
    on_undo: impl Fn(&mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    if Theme::global(cx).notification.placement != Anchor::TopCenter {
        Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
    }
    let hint = build_keyed_undo_hint::<F>(key, message, on_undo);
    let _ = hint_layer::push_if_mounted(window, hint, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestUndoFamily;

    #[test]
    fn undo_toast_duration_is_six_seconds_and_builds_hint_message() {
        assert_eq!(UNDO_TOAST_DURATION, Duration::from_secs(6));
        let hint = build_undo_hint::<TestUndoFamily>("Removed queued message", |_, _| {});
        assert_eq!(hint.message(), "Removed queued message");
    }
}
