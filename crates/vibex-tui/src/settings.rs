//! The settings surface: its rows, their kinds, and the mode machine.
//!
//! A settings screen with more than a handful of rows needs more than one
//! interaction: browsing, filtering, choosing among values, and typing one in.
//! Those are four modes of one surface, not four screens, so [`SettingsMode`]
//! is an explicit state machine and every key handler dispatches on it. That is
//! what keeps `Esc` honest — it means "undo the thing I am in the middle of",
//! and only closes the page when there is nothing in the middle.
//!
//! Values are applied by one function per row ([`App::apply_setting_value`]),
//! used by the picker's live preview, the committed choice and the reset
//! action alike. A preview is therefore never a different code path from a
//! commit, which is what makes "try it, `Esc` puts it back" true rather than
//! approximately true.

use vibex_desktop_model::{ReasoningDisplayMode, ReasoningExpansionMode, ThemeSelection};

use crate::app::App;
use crate::locale::{Locale, Strings};
use crate::logo::MarkStyle;
use crate::notify::{NotificationKind, NotifySystemState, Transport};
use crate::theme::GlyphMode;

/// The theme id held by the slot for one appearance.
///
/// A theme is authored for one appearance, so a choice is a pair of slots
/// rather than one id: moving to light must not overwrite the dark palette the
/// reader picked, and moving back must find it again.
pub fn theme_slot(selection: &ThemeSelection, mode: vibex_ui::GpuiThemeMode) -> Option<&str> {
    match mode {
        vibex_ui::GpuiThemeMode::Dark => selection.dark(),
        vibex_ui::GpuiThemeMode::Light => selection.light(),
    }
}

/// Record a theme choice in the slot for one appearance.
pub fn select_theme(
    selection: &mut ThemeSelection,
    mode: vibex_ui::GpuiThemeMode,
    id: impl Into<String>,
) {
    match mode {
        vibex_ui::GpuiThemeMode::Dark => selection.select_dark(id),
        vibex_ui::GpuiThemeMode::Light => selection.select_light(id),
    }
}

/// One adjustable setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SettingRow {
    Mode,
    Theme,
    Icons,
    Mark,
    Motion,
    Transitions,
    ReasoningDisplay,
    ReasoningExpanded,
    ReasoningExpansion,
    Notifications,
    NotifyCompleted,
    NotifyNeedsInput,
    NotifyFailed,
    NotifyTransport,
    NotifySystem,
    NotifyLight,
    NotifyTitle,
    NotifyTest,
    Language,
    Keys,
    Workspace,
    Backend,
    Seat,
    Version,
}

impl SettingRow {
    /// Whether the row edits the notification layer rather than the interface.
    ///
    /// The two remember their choices in different files, so the row decides
    /// which one a change is written to — and only that one: rewriting the
    /// other would say a preference had changed when it had not.
    pub const fn is_notification(self) -> bool {
        matches!(
            self,
            Self::Notifications
                | Self::NotifyCompleted
                | Self::NotifyNeedsInput
                | Self::NotifyFailed
                | Self::NotifyTransport
                | Self::NotifySystem
                | Self::NotifyLight
                | Self::NotifyTitle
        )
    }
}

/// How a setting's value is presented and changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    /// A closed set of values: `Enter` opens the chooser.
    Choice,
    /// Two states: `Enter` or `Space` flips it in place.
    Toggle,
    /// Free text: `Enter` opens an inline editor.
    Text,
    /// A command rather than a value.
    Action,
    /// Reported, never changed.
    ReadOnly,
}

/// The group a row belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Timeline,
    Notifications,
    Language,
    Interface,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 5] = [
        SettingsSection::Appearance,
        SettingsSection::Timeline,
        SettingsSection::Notifications,
        SettingsSection::Language,
        SettingsSection::Interface,
    ];

    pub fn label(self, strings: Strings) -> &'static str {
        match self {
            SettingsSection::Appearance => strings.settings_section_appearance(),
            SettingsSection::Timeline => strings.help_category_transcript(),
            SettingsSection::Notifications => strings.settings_section_notifications(),
            SettingsSection::Language => strings.settings_section_language(),
            SettingsSection::Interface => strings.settings_section_interface(),
        }
    }
}

/// One row's static definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingDef {
    pub row: SettingRow,
    pub section: SettingsSection,
    pub kind: SettingKind,
}

/// Every setting, in display order.
pub const SETTINGS: &[SettingDef] = &[
    SettingDef {
        row: SettingRow::Mode,
        section: SettingsSection::Appearance,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::Theme,
        section: SettingsSection::Appearance,
        kind: SettingKind::Choice,
    },
    SettingDef {
        row: SettingRow::Icons,
        section: SettingsSection::Appearance,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::Mark,
        section: SettingsSection::Appearance,
        kind: SettingKind::Choice,
    },
    SettingDef {
        row: SettingRow::Motion,
        section: SettingsSection::Appearance,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::Transitions,
        section: SettingsSection::Appearance,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::ReasoningDisplay,
        section: SettingsSection::Timeline,
        kind: SettingKind::Choice,
    },
    SettingDef {
        row: SettingRow::ReasoningExpanded,
        section: SettingsSection::Timeline,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::ReasoningExpansion,
        section: SettingsSection::Timeline,
        kind: SettingKind::Choice,
    },
    SettingDef {
        row: SettingRow::Notifications,
        section: SettingsSection::Notifications,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::NotifyCompleted,
        section: SettingsSection::Notifications,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::NotifyNeedsInput,
        section: SettingsSection::Notifications,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::NotifyFailed,
        section: SettingsSection::Notifications,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::NotifyTransport,
        section: SettingsSection::Notifications,
        kind: SettingKind::Choice,
    },
    SettingDef {
        row: SettingRow::NotifySystem,
        section: SettingsSection::Notifications,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::NotifyLight,
        section: SettingsSection::Notifications,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::NotifyTitle,
        section: SettingsSection::Notifications,
        kind: SettingKind::Toggle,
    },
    SettingDef {
        row: SettingRow::NotifyTest,
        section: SettingsSection::Notifications,
        kind: SettingKind::Action,
    },
    SettingDef {
        row: SettingRow::Language,
        section: SettingsSection::Language,
        kind: SettingKind::Choice,
    },
    SettingDef {
        row: SettingRow::Workspace,
        section: SettingsSection::Interface,
        kind: SettingKind::Text,
    },
    SettingDef {
        row: SettingRow::Keys,
        section: SettingsSection::Interface,
        kind: SettingKind::Action,
    },
    SettingDef {
        row: SettingRow::Backend,
        section: SettingsSection::Interface,
        kind: SettingKind::ReadOnly,
    },
    SettingDef {
        row: SettingRow::Seat,
        section: SettingsSection::Interface,
        kind: SettingKind::ReadOnly,
    },
    SettingDef {
        row: SettingRow::Version,
        section: SettingsSection::Interface,
        kind: SettingKind::ReadOnly,
    },
];

/// The definition for one row.
pub fn definition(row: SettingRow) -> &'static SettingDef {
    SETTINGS
        .iter()
        .find(|definition| definition.row == row)
        .expect("every SettingRow has a definition")
}

/// The name a transport is shown under.
///
/// The sequences are named in the reader's language, except for the OSCs, whose
/// numbers are the only names their terminals document them under.
pub fn transport_label(transport: Transport, strings: Strings) -> &'static str {
    match transport {
        Transport::Off => strings.settings_notify_transport_off(),
        Transport::Bell => strings.settings_notify_transport_bell(),
        Transport::Title => strings.settings_notify_transport_title(),
        Transport::Osc9 => strings.settings_notify_transport_osc9(),
        Transport::Osc777 => strings.settings_notify_transport_osc777(),
        Transport::Osc99 => strings.settings_notify_transport_osc99(),
        Transport::Iterm2Attention => strings.settings_notify_transport_iterm2(),
    }
}

/// Which interaction the settings surface is in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SettingsMode {
    /// Moving over rows and activating them.
    #[default]
    Browse,
    /// Typing into the search bar.
    Filter,
    /// Choosing among a row's values, previewing as the cursor moves.
    Picking {
        row: SettingRow,
        selected: usize,
        /// The value to restore if the reader leaves with `Esc`.
        original: String,
    },
    /// Typing a row's value in place.
    Editing { row: SettingRow, buffer: String },
}

impl SettingsMode {
    pub const fn is_browse(&self) -> bool {
        matches!(self, SettingsMode::Browse)
    }

    /// The row a sub-mode belongs to, if any.
    pub const fn row(&self) -> Option<SettingRow> {
        match self {
            SettingsMode::Picking { row, .. } | SettingsMode::Editing { row, .. } => Some(*row),
            _ => None,
        }
    }
}

/// Everything the settings page renders from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsState {
    /// The reader's theme choice per appearance; an empty slot is the catalog's
    /// default for that appearance.
    pub themes: ThemeSelection,
    pub mode: vibex_ui::GpuiThemeMode,
    pub locale: Locale,
    pub glyphs: GlyphMode,
    /// The character art the landing mark is drawn with.
    pub mark: MarkStyle,
    /// Whether the mark's own animation runs while the page waits.
    pub motion: bool,
    /// Whether a line scrambles when the text it shows changes.
    pub transitions: bool,
    pub reasoning_display_mode: ReasoningDisplayMode,
    pub reasoning_expanded_by_default: bool,
    pub reasoning_expansion_mode: ReasoningExpansionMode,
    /// Index into the visible rows.
    pub selected: usize,
    pub view: SettingsMode,
    pub filter: String,
}

/// One value a chooser offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChoice {
    /// The value written when the choice is taken.
    pub value: String,
    pub label: String,
    pub current: bool,
}

impl App {
    // ---- rows -----------------------------------------------------------

    /// The rows the filter leaves visible, in display order.
    pub fn visible_settings(&self) -> Vec<SettingRow> {
        let needles = self
            .settings
            .filter
            .split_whitespace()
            .map(|needle| needle.to_lowercase())
            .collect::<Vec<_>>();
        SETTINGS
            .iter()
            .map(|definition| definition.row)
            .filter(|row| {
                if needles.is_empty() {
                    return true;
                }
                let haystack = format!(
                    "{} {} {}",
                    self.setting_label(*row),
                    self.setting_value(*row),
                    self.setting_description(*row)
                )
                .to_lowercase();
                needles.iter().all(|needle| haystack.contains(needle))
            })
            .collect()
    }

    /// The row the selection currently points at.
    pub fn selected_setting(&self) -> Option<SettingRow> {
        self.visible_settings()
            .get(self.selection_for(crate::keymap::Scope::Settings))
            .copied()
            .or_else(|| self.visible_settings().first().copied())
    }

    /// The row a sub-mode belongs to, else the highlighted row.
    pub fn active_setting(&self) -> Option<SettingRow> {
        self.settings.view.row().or_else(|| self.selected_setting())
    }

    pub fn setting_label(&self, row: SettingRow) -> &'static str {
        let strings = self.strings;
        match row {
            SettingRow::Mode => strings.settings_mode(),
            SettingRow::Theme => strings.settings_theme(),
            SettingRow::Icons => strings.settings_icons(),
            SettingRow::Mark => strings.settings_mark(),
            SettingRow::Motion => strings.settings_motion(),
            SettingRow::Transitions => strings.settings_transitions(),
            SettingRow::ReasoningDisplay => strings.settings_reasoning_display(),
            SettingRow::ReasoningExpanded => strings.settings_reasoning_expanded(),
            SettingRow::ReasoningExpansion => strings.settings_reasoning_expansion(),
            SettingRow::Notifications => strings.settings_notifications(),
            SettingRow::NotifyCompleted => strings.settings_notify_completed(),
            SettingRow::NotifyNeedsInput => strings.settings_notify_needs_input(),
            SettingRow::NotifyFailed => strings.settings_notify_failed(),
            SettingRow::NotifyTransport => strings.settings_notify_transport(),
            SettingRow::NotifySystem => strings.settings_notify_system(),
            SettingRow::NotifyLight => strings.settings_notify_light(),
            SettingRow::NotifyTitle => strings.settings_notify_title(),
            SettingRow::NotifyTest => strings.settings_notify_test(),
            SettingRow::Language => strings.settings_language(),
            SettingRow::Keys => strings.settings_keys(),
            SettingRow::Workspace => strings.session_workspace(),
            SettingRow::Backend => strings.settings_backend(),
            SettingRow::Seat => strings.settings_connection(),
            SettingRow::Version => strings.settings_version(),
        }
    }

    pub fn setting_description(&self, row: SettingRow) -> &'static str {
        let strings = self.strings;
        match row {
            SettingRow::Mode => strings.settings_mode_hint(),
            SettingRow::Theme => strings.settings_theme_hint(),
            SettingRow::Icons => strings.settings_icons_hint(),
            SettingRow::Mark => strings.settings_mark_hint(),
            SettingRow::Motion => strings.settings_motion_hint(),
            SettingRow::Transitions => strings.settings_transitions_hint(),
            SettingRow::ReasoningDisplay => strings.settings_reasoning_display_hint(),
            SettingRow::ReasoningExpanded => strings.settings_reasoning_expanded_hint(),
            SettingRow::ReasoningExpansion => strings.settings_reasoning_expansion_hint(),
            SettingRow::Notifications => strings.settings_notifications_hint(),
            SettingRow::NotifyCompleted => strings.settings_notify_completed_hint(),
            SettingRow::NotifyNeedsInput => strings.settings_notify_needs_input_hint(),
            SettingRow::NotifyFailed => strings.settings_notify_failed_hint(),
            SettingRow::NotifyTransport => strings.settings_notify_transport_hint(),
            SettingRow::NotifySystem => strings.settings_notify_system_hint(),
            SettingRow::NotifyLight => strings.settings_notify_light_hint(),
            SettingRow::NotifyTitle => strings.settings_notify_title_hint(),
            SettingRow::NotifyTest => strings.settings_notify_test_hint(),
            SettingRow::Language => strings.settings_language_hint(),
            SettingRow::Keys => strings.settings_keys_hint(),
            SettingRow::Workspace => strings.settings_workspace_hint(),
            SettingRow::Backend => strings.settings_backend_hint(),
            SettingRow::Seat => strings.settings_seat_hint(),
            SettingRow::Version => strings.settings_version_hint(),
        }
    }

    /// The row's current value, as it is displayed.
    pub fn setting_value(&self, row: SettingRow) -> String {
        match row {
            SettingRow::Mode => match self.settings.mode {
                vibex_ui::GpuiThemeMode::Dark => self.strings.settings_mode_dark().to_string(),
                vibex_ui::GpuiThemeMode::Light => self.strings.settings_mode_light().to_string(),
            },
            SettingRow::Theme => self.theme.id.to_string(),
            SettingRow::Icons => match self.settings.glyphs {
                GlyphMode::Unicode => self.strings.settings_icons_unicode().to_string(),
                GlyphMode::Ascii => self.strings.settings_icons_ascii().to_string(),
            },
            SettingRow::Mark => match self.settings.mark {
                MarkStyle::Classic => self.strings.settings_mark_classic().to_string(),
                MarkStyle::Glitch => self.strings.settings_mark_glitch().to_string(),
            },
            SettingRow::Motion => self.toggle_label(self.settings.motion),
            SettingRow::Transitions => self.toggle_label(self.settings.transitions),
            SettingRow::ReasoningDisplay => match self.settings.reasoning_display_mode {
                ReasoningDisplayMode::LatestAtBottom => self.strings.settings_reasoning_latest(),
                ReasoningDisplayMode::Timeline => self.strings.settings_reasoning_timeline(),
            }
            .to_string(),
            SettingRow::ReasoningExpanded => {
                self.toggle_label(self.settings.reasoning_expanded_by_default)
            }
            SettingRow::ReasoningExpansion => match self.settings.reasoning_expansion_mode {
                ReasoningExpansionMode::Window => self.strings.settings_reasoning_window(),
                ReasoningExpansionMode::Full => self.strings.settings_reasoning_full(),
            }
            .to_string(),
            SettingRow::Language => self.settings.locale.tag().to_string(),
            SettingRow::Notifications => self.toggle_label(self.notify.enabled()),
            SettingRow::NotifyCompleted => {
                self.toggle_label(self.notify.kind_enabled(NotificationKind::Completed))
            }
            SettingRow::NotifyNeedsInput => {
                self.toggle_label(self.notify.kind_enabled(NotificationKind::NeedsInput))
            }
            SettingRow::NotifyFailed => {
                self.toggle_label(self.notify.kind_enabled(NotificationKind::Failed))
            }
            // The channel that will actually be written, not the one stored: a
            // desktop on the other end pins this row to the title, and naming
            // the sequence the reader picked would promise bytes that are never
            // sent. An `Off` transport stays `Off` — the policy is "lighter",
            // never "louder than what I asked for".
            SettingRow::NotifyTransport => {
                let effective = self.notify.transport();
                if self.notify.desktop_takes_over() && effective != Transport::Off {
                    format!(
                        "{} · {}",
                        transport_label(effective, self.strings),
                        self.strings.settings_notify_desktop_present()
                    )
                } else {
                    match self.notify.transport_preference() {
                        Some(transport) => transport_label(transport, self.strings).to_string(),
                        None => format!(
                            "{} · {}",
                            self.strings.settings_notify_transport_auto(),
                            transport_label(self.notify.detected_transport(), self.strings)
                        ),
                    }
                }
            }
            SettingRow::NotifySystem => match self.notification_system_state() {
                NotifySystemState::On => self.strings.settings_on().to_string(),
                NotifySystemState::Off => self.strings.settings_off().to_string(),
                NotifySystemState::Desktop => {
                    self.strings.settings_notify_system_desktop().to_string()
                }
                NotifySystemState::Remote => {
                    self.strings.settings_notify_system_remote().to_string()
                }
                NotifySystemState::Unsupported => {
                    self.strings.settings_notify_system_missing().to_string()
                }
            },
            SettingRow::NotifyLight => self.toggle_label(self.notify.light_when_desktop()),
            SettingRow::NotifyTitle => self.toggle_label(self.notify.includes_session_title()),
            // An action rather than a value, so the row reports what the button
            // would actually reach: a reader who turned every channel off can
            // see that before pressing it.
            SettingRow::NotifyTest => self.notification_channel_summary(),
            SettingRow::Keys => format!(
                "{} · {}",
                self.strings.settings_keys_reload(),
                self.keymap.bindings().len()
            ),
            SettingRow::Workspace => self
                .workspace_path
                .clone()
                .or_else(|| {
                    self.active_session()
                        .map(|session| session.workspace_root.clone())
                })
                .unwrap_or_else(|| self.strings.none().to_string()),
            SettingRow::Backend => self.capabilities.schema_version.clone(),
            SettingRow::Seat => self.seat.label(self.strings).to_string(),
            SettingRow::Version => env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    // ---- values ---------------------------------------------------------

    /// The values a choice row offers, with the current one marked.
    pub fn setting_choices(&self, row: SettingRow) -> Vec<SettingChoice> {
        match row {
            SettingRow::Mode => ["dark", "light"]
                .into_iter()
                .map(|value| SettingChoice {
                    value: value.to_string(),
                    label: match value {
                        "dark" => self.strings.settings_mode_dark().to_string(),
                        _ => self.strings.settings_mode_light().to_string(),
                    },
                    current: value
                        == match self.settings.mode {
                            vibex_ui::GpuiThemeMode::Dark => "dark",
                            vibex_ui::GpuiThemeMode::Light => "light",
                        },
                })
                .collect(),
            SettingRow::Theme => {
                let current = self.theme.id.as_ref();
                vibex_ui::theme_catalog::themes_for(self.settings.mode)
                    .map(|theme| SettingChoice {
                        value: theme.id.to_string(),
                        label: theme.name.to_string(),
                        current: theme.id.as_ref() == current,
                    })
                    .collect()
            }
            SettingRow::Icons => ["unicode", "ascii"]
                .into_iter()
                .map(|value| SettingChoice {
                    value: value.to_string(),
                    label: if value == "unicode" {
                        self.strings.settings_icons_unicode().to_string()
                    } else {
                        self.strings.settings_icons_ascii().to_string()
                    },
                    current: value
                        == match self.settings.glyphs {
                            GlyphMode::Unicode => "unicode",
                            GlyphMode::Ascii => "ascii",
                        },
                })
                .collect(),
            SettingRow::Mark => MarkStyle::ALL
                .into_iter()
                .map(|style| SettingChoice {
                    value: style.id().to_string(),
                    label: match style {
                        MarkStyle::Classic => self.strings.settings_mark_classic().to_string(),
                        MarkStyle::Glitch => self.strings.settings_mark_glitch().to_string(),
                    },
                    current: style == self.settings.mark,
                })
                .collect(),
            SettingRow::Motion
            | SettingRow::Transitions
            | SettingRow::ReasoningExpanded
            | SettingRow::Notifications
            | SettingRow::NotifyCompleted
            | SettingRow::NotifyNeedsInput
            | SettingRow::NotifyFailed
            | SettingRow::NotifySystem
            | SettingRow::NotifyLight
            | SettingRow::NotifyTitle => self.toggle_choices(row),
            SettingRow::ReasoningDisplay => [
                (
                    ReasoningDisplayMode::LatestAtBottom,
                    "latest_at_bottom",
                    self.strings.settings_reasoning_latest(),
                ),
                (
                    ReasoningDisplayMode::Timeline,
                    "timeline",
                    self.strings.settings_reasoning_timeline(),
                ),
            ]
            .into_iter()
            .map(|(mode, value, label)| SettingChoice {
                value: value.to_string(),
                label: label.to_string(),
                current: mode == self.settings.reasoning_display_mode,
            })
            .collect(),
            SettingRow::ReasoningExpansion => [
                (
                    ReasoningExpansionMode::Window,
                    "window",
                    self.strings.settings_reasoning_window(),
                ),
                (
                    ReasoningExpansionMode::Full,
                    "full",
                    self.strings.settings_reasoning_full(),
                ),
            ]
            .into_iter()
            .map(|(mode, value, label)| SettingChoice {
                value: value.to_string(),
                label: label.to_string(),
                current: mode == self.settings.reasoning_expansion_mode,
            })
            .collect(),
            // The first choice hands the decision back to detection, and names
            // what detection picked so the reader can see what they are
            // choosing between before they choose it.
            SettingRow::NotifyTransport => std::iter::once(SettingChoice {
                value: "auto".to_string(),
                label: format!(
                    "{} · {}",
                    self.strings.settings_notify_transport_auto(),
                    transport_label(self.notify.detected_transport(), self.strings)
                ),
                current: self.notify.transport_preference().is_none(),
            })
            .chain(Transport::ALL.into_iter().map(|transport| SettingChoice {
                value: transport.id().to_string(),
                label: transport_label(transport, self.strings).to_string(),
                current: self.notify.transport_preference() == Some(transport),
            }))
            .collect(),
            SettingRow::Language => [
                Locale::En,
                Locale::ZhCn,
                Locale::ZhTw,
                Locale::Ja,
                Locale::Ko,
                Locale::De,
                Locale::Fr,
                Locale::Es,
                Locale::PtBr,
                Locale::Ru,
            ]
            .into_iter()
            .map(|locale| SettingChoice {
                value: locale.tag().to_string(),
                label: locale.tag().to_string(),
                current: locale == self.settings.locale,
            })
            .collect(),
            _ => Vec::new(),
        }
    }

    /// The value a choice row resets to.
    pub fn default_setting_value(&self, row: SettingRow) -> String {
        match row {
            SettingRow::Mode => "dark".to_string(),
            // The shipped default for the appearance on screen, not one fixed
            // id: resetting the theme in light mode must not store a dark one.
            SettingRow::Theme => {
                vibex_ui::theme_catalog::default_theme_id(self.settings.mode).to_string()
            }
            SettingRow::Icons => "unicode".to_string(),
            SettingRow::Mark => MarkStyle::default().id().to_string(),
            // Motion and the text transition are the shipped behaviour: a
            // reset puts them back on, which is what a reader who never opened
            // this page already has.
            SettingRow::Motion | SettingRow::Transitions => "on".to_string(),
            SettingRow::ReasoningDisplay => "latest_at_bottom".to_string(),
            SettingRow::ReasoningExpanded => "on".to_string(),
            SettingRow::ReasoningExpansion => "window".to_string(),
            // Every notification switch is on as shipped, the title is off, and
            // the transport follows the terminal: a reset puts the layer back
            // to what a reader who never opened this page already has. Stepping
            // back for a desktop is on for the same reason — it is the shipped
            // answer to a duplicate the reader did not ask for.
            SettingRow::Notifications
            | SettingRow::NotifyCompleted
            | SettingRow::NotifyNeedsInput
            | SettingRow::NotifyFailed
            | SettingRow::NotifySystem
            | SettingRow::NotifyLight => "on".to_string(),
            SettingRow::NotifyTransport => "auto".to_string(),
            SettingRow::NotifyTitle => "off".to_string(),
            SettingRow::Language => Locale::En.tag().to_string(),
            SettingRow::Workspace => String::new(),
            _ => self.setting_value(row),
        }
    }

    /// The two labels a toggle row shows.
    fn toggle_label(&self, on: bool) -> String {
        if on {
            self.strings.settings_on().to_string()
        } else {
            self.strings.settings_off().to_string()
        }
    }

    /// The state a toggle row is in, when it has one to show.
    ///
    /// `None` is the honest answer for a toggle whose channel cannot work here
    /// — the desktop popup on a remote seat — and it is what makes the row
    /// inert: no choices means nothing to pick, nothing to step and nothing to
    /// reset.
    fn toggle_on(&self, row: SettingRow) -> Option<bool> {
        match row {
            SettingRow::Motion => Some(self.settings.motion),
            SettingRow::Transitions => Some(self.settings.transitions),
            SettingRow::ReasoningExpanded => Some(self.settings.reasoning_expanded_by_default),
            SettingRow::Notifications => Some(self.notify.enabled()),
            SettingRow::NotifyCompleted => {
                Some(self.notify.kind_enabled(NotificationKind::Completed))
            }
            SettingRow::NotifyNeedsInput => {
                Some(self.notify.kind_enabled(NotificationKind::NeedsInput))
            }
            SettingRow::NotifyFailed => Some(self.notify.kind_enabled(NotificationKind::Failed)),
            SettingRow::NotifyLight => Some(self.notify.light_when_desktop()),
            SettingRow::NotifyTitle => Some(self.notify.includes_session_title()),
            SettingRow::NotifySystem => match self.notification_system_state() {
                NotifySystemState::On => Some(true),
                NotifySystemState::Off => Some(false),
                NotifySystemState::Desktop
                | NotifySystemState::Remote
                | NotifySystemState::Unsupported => None,
            },
            _ => None,
        }
    }

    /// Apply one kind's toggle value.
    fn set_notification_kind(&mut self, value: &str, kind: NotificationKind) -> bool {
        let Some(on) = Self::toggle_value(value) else {
            return false;
        };
        if on == self.notify.kind_enabled(kind) {
            return false;
        }
        self.notify.set_kind_enabled(kind, on);
        true
    }

    /// What the test row would reach, for its value.
    ///
    /// The terminal channel and the popup are named separately because they are
    /// separate switches; the summary is what the reader is about to send.
    fn notification_channel_summary(&self) -> String {
        let mut channels: Vec<&str> = Vec::new();
        if self.notify.enabled() {
            if self.notify.transport() != Transport::Off {
                channels.push(transport_label(self.notify.transport(), self.strings));
            }
            if self.notify.system_available() {
                channels.push(self.strings.settings_notify_system());
            }
        }
        if channels.is_empty() {
            return self.strings.settings_off().to_string();
        }
        channels.join(" · ")
    }

    /// The two values a toggle row offers.
    ///
    /// A toggle is a choice with two values rather than a kind of its own: the
    /// picker, the key that steps it and the reset all read the same list, so
    /// they cannot disagree about what the other state is called.
    fn toggle_choices(&self, row: SettingRow) -> Vec<SettingChoice> {
        let Some(current) = self.toggle_on(row) else {
            return Vec::new();
        };
        [("on", true), ("off", false)]
            .into_iter()
            .map(|(value, on)| SettingChoice {
                value: value.to_string(),
                label: self.toggle_label(on),
                current: on == current,
            })
            .collect()
    }

    /// The state a toggle value names, or `None` when it names neither.
    pub(crate) fn toggle_value(value: &str) -> Option<bool> {
        match value {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        }
    }

    /// Apply one value to one row.
    ///
    /// Returns whether anything changed. This is the only writer: the chooser's
    /// preview, its commit, the inline editor and the reset all come through
    /// here, so they cannot disagree — and every change is written to the
    /// interface's own file, so the next run starts where this one left off.
    pub fn apply_setting_value(&mut self, row: SettingRow, value: &str) -> bool {
        let changed = self.apply_setting_value_inner(row, value);
        if changed {
            // Each surface remembers its own choices: the notification layer
            // writes `tui-notify.json`, everything else the interface's file.
            if row.is_notification() {
                self.notify.save_preferences();
            } else {
                self.save_interface_preferences();
            }
        }
        changed
    }

    fn apply_setting_value_inner(&mut self, row: SettingRow, value: &str) -> bool {
        match row {
            SettingRow::Mode => {
                let mode = match value {
                    "light" => vibex_ui::GpuiThemeMode::Light,
                    "dark" => vibex_ui::GpuiThemeMode::Dark,
                    _ => return false,
                };
                if mode == self.settings.mode {
                    return false;
                }
                self.settings.mode = mode;
                self.rebuild_appearance();
                true
            }
            SettingRow::Theme => {
                if value.is_empty()
                    || value == self.theme.id
                    || vibex_ui::theme_catalog::theme_for(value, self.settings.mode).is_none()
                {
                    return false;
                }
                select_theme(&mut self.settings.themes, self.settings.mode, value);
                self.rebuild_appearance();
                true
            }
            SettingRow::Icons => {
                let glyphs = match value {
                    "ascii" => GlyphMode::Ascii,
                    "unicode" => GlyphMode::Unicode,
                    _ => return false,
                };
                if glyphs == self.settings.glyphs {
                    return false;
                }
                self.settings.glyphs = glyphs;
                self.rebuild_appearance();
                true
            }
            SettingRow::Mark => {
                let Some(mark) = MarkStyle::from_id(value) else {
                    return false;
                };
                if mark == self.settings.mark {
                    return false;
                }
                self.settings.mark = mark;
                true
            }
            SettingRow::Motion => {
                let Some(on) = Self::toggle_value(value) else {
                    return false;
                };
                if on == self.settings.motion {
                    return false;
                }
                self.settings.motion = on;
                self.transcript.set_motion_enabled(on);
                true
            }
            SettingRow::Transitions => {
                let Some(on) = Self::toggle_value(value) else {
                    return false;
                };
                if on == self.settings.transitions {
                    return false;
                }
                self.settings.transitions = on;
                // A transition in flight is a promise the effect will keep
                // drawing: switching the effect off mid-line stops it where it
                // is, and the line it was carrying is drawn as the text it
                // already is.
                if !on {
                    self.transitions.cancel();
                }
                true
            }
            SettingRow::ReasoningDisplay => {
                let Ok(mode) = serde_json::from_value::<ReasoningDisplayMode>(value.into()) else {
                    return false;
                };
                if mode == self.settings.reasoning_display_mode {
                    return false;
                }
                self.settings.reasoning_display_mode = mode;
                self.transcript.clear_reasoning_expansion();
                self.sync_transcript();
                true
            }
            SettingRow::ReasoningExpanded => {
                let Some(expanded) = Self::toggle_value(value) else {
                    return false;
                };
                if expanded == self.settings.reasoning_expanded_by_default {
                    return false;
                }
                self.settings.reasoning_expanded_by_default = expanded;
                self.transcript.clear_reasoning_expansion();
                self.sync_transcript();
                true
            }
            SettingRow::ReasoningExpansion => {
                let Ok(mode) = serde_json::from_value::<ReasoningExpansionMode>(value.into())
                else {
                    return false;
                };
                if mode == self.settings.reasoning_expansion_mode {
                    return false;
                }
                self.settings.reasoning_expansion_mode = mode;
                self.sync_transcript();
                true
            }
            SettingRow::Notifications => {
                let Some(on) = Self::toggle_value(value) else {
                    return false;
                };
                if on == self.notify.enabled() {
                    return false;
                }
                self.notify.set_enabled(on);
                true
            }
            SettingRow::NotifyCompleted => {
                self.set_notification_kind(value, NotificationKind::Completed)
            }
            SettingRow::NotifyNeedsInput => {
                self.set_notification_kind(value, NotificationKind::NeedsInput)
            }
            SettingRow::NotifyFailed => self.set_notification_kind(value, NotificationKind::Failed),
            SettingRow::NotifyTransport => {
                // `auto` hands the choice back to detection; every other value
                // is a transport id, and an id this build does not know is
                // refused rather than silently stored.
                let transport = match value {
                    "auto" => None,
                    id => match Transport::from_id(id) {
                        Some(transport) => Some(transport),
                        None => return false,
                    },
                };
                if transport == self.notify.transport_preference() {
                    return false;
                }
                self.notify.set_transport(transport);
                true
            }
            SettingRow::NotifySystem => {
                let Some(on) = Self::toggle_value(value) else {
                    return false;
                };
                // A seat over ssh, or a host with no popup program, has no
                // switch to flip: the row already says why, and storing a
                // choice that cannot take effect would be a lie about it.
                if self.toggle_on(SettingRow::NotifySystem).is_none()
                    || on == self.notify.system_popup()
                {
                    return false;
                }
                self.notify.set_system_popup(on);
                true
            }
            SettingRow::NotifyLight => {
                let Some(on) = Self::toggle_value(value) else {
                    return false;
                };
                if on == self.notify.light_when_desktop() {
                    return false;
                }
                self.notify.set_light_when_desktop(on);
                true
            }
            SettingRow::NotifyTitle => {
                let Some(on) = Self::toggle_value(value) else {
                    return false;
                };
                if on == self.notify.includes_session_title() {
                    return false;
                }
                self.notify.set_include_session_title(on);
                true
            }
            SettingRow::Language => {
                let Some(locale) = [
                    Locale::En,
                    Locale::ZhCn,
                    Locale::ZhTw,
                    Locale::Ja,
                    Locale::Ko,
                    Locale::De,
                    Locale::Fr,
                    Locale::Es,
                    Locale::PtBr,
                    Locale::Ru,
                ]
                .into_iter()
                .find(|locale| locale.tag() == value) else {
                    return false;
                };
                if locale == self.settings.locale {
                    return false;
                }
                self.settings.locale = locale;
                self.strings = Strings::with_locale(locale);
                true
            }
            SettingRow::Workspace => {
                let path = (!value.trim().is_empty()).then(|| value.trim().to_string());
                if path == self.workspace_path && path == self.preferred_workspace {
                    return false;
                }
                self.workspace_path = path.clone();
                // The row is the *default* for new sessions, not this run's
                // choice of workspace: a path picked in the browser for one
                // session leaves the file alone, and only this row writes the
                // standing answer down.
                self.preferred_workspace = path;
                true
            }
            // Rows that carry no value: the test is a command, the rest are
            // reported rather than set.
            SettingRow::NotifyTest
            | SettingRow::Keys
            | SettingRow::Backend
            | SettingRow::Seat
            | SettingRow::Version => false,
        }
    }

    /// Re-resolve the theme and re-measure the transcript after a look change.
    pub fn rebuild_appearance(&mut self) {
        self.capability.glyphs = self.settings.glyphs;
        self.theme = crate::theme::TuiTheme::resolve(
            theme_slot(&self.settings.themes, self.settings.mode),
            self.settings.mode,
            self.capability,
        );
        // Only the look changed; the width is still whatever the renderer last
        // drew the transcript at.
        self.transcript.set_theme(&self.theme.clone());
    }

    // ---- the mode machine ----------------------------------------------

    /// Move the highlight, skipping nothing because only valued rows exist.
    pub fn move_setting_selection(&mut self, delta: i64) {
        let rows = self.visible_settings();
        if rows.is_empty() {
            return;
        }
        let scope = crate::keymap::Scope::Settings;
        let current = self.selection_for(scope) as i64;
        let next = (current + delta).clamp(0, rows.len() as i64 - 1) as usize;
        self.set_selection(scope, next);
    }

    /// Enter the settings filter.
    pub fn begin_settings_filter(&mut self) {
        self.settings.filter.clear();
        self.settings.view = SettingsMode::Filter;
        self.set_selection(crate::keymap::Scope::Settings, 0);
    }

    /// Leave the filter, keeping the query (the design keeps `Enter` sticky and
    /// clears on `Esc`).
    pub fn leave_settings_filter(&mut self, clear: bool) {
        if clear {
            self.settings.filter.clear();
        }
        self.settings.view = SettingsMode::Browse;
        self.set_selection(crate::keymap::Scope::Settings, 0);
    }

    /// Append to the filter query and re-clamp the selection.
    pub fn push_settings_filter(&mut self, character: char) {
        self.settings.filter.push(character);
        self.set_selection(crate::keymap::Scope::Settings, 0);
    }

    pub fn pop_settings_filter(&mut self) {
        self.settings.filter.pop();
        self.set_selection(crate::keymap::Scope::Settings, 0);
    }

    /// Open the chooser for `row`, remembering the value to restore.
    ///
    /// What is remembered is the row's *value*, not the words it is displayed
    /// as: `Esc` puts the old choice back by applying it, and a row whose value
    /// is a label — the appearance row says "Dark", the value is `dark` — would
    /// otherwise restore a spelling nothing reads and quietly keep the preview.
    pub fn begin_setting_pick(&mut self, row: SettingRow) -> bool {
        let choices = self.setting_choices(row);
        if choices.is_empty() {
            return false;
        }
        let selected = choices
            .iter()
            .position(|choice| choice.current)
            .unwrap_or(0);
        let original = choices
            .get(selected)
            .map(|choice| choice.value.clone())
            .unwrap_or_else(|| self.setting_value(row));
        self.settings.view = SettingsMode::Picking {
            row,
            selected,
            original,
        };
        true
    }

    /// Move the chooser's cursor, previewing the value as it lands.
    pub fn step_setting_pick(&mut self, delta: i64) {
        let SettingsMode::Picking {
            row,
            selected,
            original,
        } = self.settings.view.clone()
        else {
            return;
        };
        let choices = self.setting_choices(row);
        if choices.is_empty() {
            return;
        }
        let next = (selected as i64 + delta).rem_euclid(choices.len() as i64) as usize;
        self.settings.view = SettingsMode::Picking {
            row,
            selected: next,
            original,
        };
        let value = choices[next].value.clone();
        self.apply_setting_value(row, &value);
    }

    /// Commit the previewed value.
    pub fn commit_setting_pick(&mut self) -> bool {
        if matches!(self.settings.view, SettingsMode::Picking { .. }) {
            self.settings.view = SettingsMode::Browse;
            true
        } else {
            false
        }
    }

    /// Put the original value back and leave the chooser.
    pub fn cancel_setting_pick(&mut self) -> bool {
        let SettingsMode::Picking { row, original, .. } = std::mem::take(&mut self.settings.view)
        else {
            return false;
        };
        self.apply_setting_value(row, &original);
        self.settings.view = SettingsMode::Browse;
        true
    }

    /// Open the inline editor for a text row.
    pub fn begin_setting_edit(&mut self, row: SettingRow) -> bool {
        if definition(row).kind != SettingKind::Text {
            return false;
        }
        let buffer = match row {
            SettingRow::Workspace => self.workspace_path.clone().unwrap_or_default(),
            _ => self.setting_value(row),
        };
        self.settings.view = SettingsMode::Editing { row, buffer };
        true
    }

    /// Commit the inline editor's buffer.
    pub fn commit_setting_edit(&mut self) -> bool {
        let SettingsMode::Editing { row, buffer } = std::mem::take(&mut self.settings.view) else {
            return false;
        };
        self.apply_setting_value(row, &buffer);
        self.settings.view = SettingsMode::Browse;
        true
    }

    /// Discard the inline editor's buffer.
    pub fn cancel_setting_edit(&mut self) -> bool {
        let SettingsMode::Editing { .. } = std::mem::take(&mut self.settings.view) else {
            return false;
        };
        self.settings.view = SettingsMode::Browse;
        true
    }

    /// Reset one row to its default value.
    pub fn reset_setting(&mut self, row: SettingRow) -> bool {
        let value = self.default_setting_value(row);
        self.apply_setting_value(row, &value)
    }
}
