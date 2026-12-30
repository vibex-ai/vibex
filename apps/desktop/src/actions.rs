use gpui::Action;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ToggleSidebar;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct TogglePreview;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ToggleRightRail;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ToggleComposerMode;

/// Opens the Composer's prompt rephraser, or runs it when it is already open.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct RephraseComposerDraft;

/// Saves the current Composer input as a draft, or toggles the Drafts popover when empty.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct SaveOrOpenComposerDraft;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct OpenSettings;

/// Moves focus to the Settings dialog's search input.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct FocusSettingsSearch;

/// Opens the runtime manager panel anchored beside the title bar's runtime
/// button.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct OpenRuntimeManager;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct OpenConversationFind;

/// Opens the command palette, or closes it when it is already showing.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct OpenCommandPalette;

/// Starts a new Agent session.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct NewSession;

/// Opens the mobile device pairing flow.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct PairMobileDevice;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct RetryRuntime;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct SaveActiveFile;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct GoToLineInEditor;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct NavigateBack;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct NavigateForward;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct UndoImageEdit;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct RedoImageEdit;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct OpenQuickOpen;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct FocusWorkspaceSearch;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct OpenDocumentOutline;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ToggleLineComment;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ToggleEditorGitBlame;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct RevealActiveFileInFiles;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct FixFileDiagnosticsWithAgent;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct FormatActiveFile;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ZoomEditorIn;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ZoomEditorOut;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ZoomEditorReset;

#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct SendSelectionToChat;

/// Closes the focused pane of the ad-hoc split in front.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct CloseSessionPane;

/// Splits the active session pane horizontally (opening a pane to the right).
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct SplitSessionRight;

/// Splits the active session pane vertically (opening a pane below).
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct SplitSessionDown;

/// Moves focus to the next split pane in reading order.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct FocusNextSessionPane;

/// Moves focus to the previous split pane in reading order.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct FocusPrevSessionPane;

/// Starts or stops the active Bot Live Co-Pilot session (`Cmd/Ctrl+Shift+L`).
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ToggleBotLiveCoPilot;

/// Toggles microphone mute during an active Bot Live Co-Pilot session (`Cmd/Ctrl+Shift+M`).
#[derive(Action, Clone, PartialEq)]
#[action(namespace = vibex, no_json)]
pub struct ToggleBotLiveMute;
