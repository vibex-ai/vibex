use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fs,
    future::Future,
    hash::{Hash as _, Hasher as _},
    io::Cursor,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
#[path = "app_compute_workers.rs"]
mod app_compute_workers;
#[path = "app_phone_devices.rs"]
mod app_phone_devices;
#[path = "bot_canvas.rs"]
mod bot_canvas;
#[path = "bot_nsh_host.rs"]
mod bot_nsh_host;
#[path = "bot_wiring.rs"]
mod bot_wiring;
#[path = "composer_rephrase.rs"]
mod composer_rephrase;
#[path = "speech_host.rs"]
mod speech_host;
use composer_rephrase::ComposerRephrase;
#[path = "inline_tokens.rs"]
mod inline_tokens;
#[path = "message_schedule.rs"]
mod message_schedule;
use message_schedule::{MessageSchedule, MessageScheduleEditor, MessageScheduleTarget};
#[path = "project_port/mod.rs"]
mod project_port;
#[path = "remote_read_pacing.rs"]
mod remote_read_pacing;
#[path = "session_clone.rs"]
mod session_clone;
#[path = "session_features.rs"]
mod session_features;
pub(crate) use session_features::{SelectionTranslationOverlayView, SideChatPaneView};
#[path = "session_images.rs"]
mod session_images;
use remote_read_pacing::{
    AUTO_CONTINUE_PROBE_MAX_BYTES, AUTO_CONTINUE_PROBE_PAGE_LIMIT, AgentOverviewTrigger,
    DELEGATED_REMOTE_FALLBACK_INTERVAL, OverviewRequest, RemoteReadState, RemoteRoute,
    SESSION_SEARCH_INDEX_PAGE_MAX_BYTES, WORKSPACE_CONTEXT_READ_CONCURRENCY,
};
#[path = "timeline_activity.rs"]
mod timeline_activity;
#[path = "timeline_disclosure.rs"]
mod timeline_disclosure;
#[path = "timeline_group_body.rs"]
mod timeline_group_body;
#[path = "timeline_image.rs"]
mod timeline_image;
#[path = "timeline_loading.rs"]
mod timeline_loading;
#[path = "timeline_phone.rs"]
mod timeline_phone;
#[path = "timeline_tool_detail.rs"]
mod timeline_tool_detail;
#[path = "ui_surface_card.rs"]
mod ui_surface_card;
#[path = "user_message_thumbnails.rs"]
mod user_message_thumbnails;
use gpui::{
    AccessibleAction, Anchor, AnimationExt as _, AnyElement, AnyWindowHandle, App, AvailableSpace,
    Bounds, BoxShadow, ClickEvent, ClipboardEntry, ClipboardItem, Context, Decorations,
    DismissEvent, Div, DragMoveEvent, Element, ElementId, Empty, Entity, EntityId,
    EntityInputHandler, ExternalPaths, FocusHandle, Focusable as _, FontFeatures, FontWeight,
    GlobalElementId, HighlightStyle, Hsla, Image, ImageFormat, InspectorElementId, IntoElement,
    KeyBinding, KeyDownEvent, Keystroke, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    ObjectFit, Orientation, ParentElement as _, Pixels, Point, Render, RenderImage, Rgba, Role,
    ScrollDelta, ScrollEvent, ScrollHandle, SharedString, Size, Stateful,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, StyledImage as _, StyledText,
    Subscription, SystemNotification, Task, TitlebarOptions, Unbind, WeakEntity, Window,
    WindowBounds, WindowControlArea, WindowControls, WindowDecorations, WindowId, WindowKind,
    WindowOptions, deferred, div, img, linear_color_stop, linear_gradient, point, prelude::*, px,
    relative, rgb, size,
};
use gpui_base::{TextSelection, text::MarkdownExtensions};
use gpui_component::{
    ActiveTheme as _, ColorName, Colorize as _, Disableable as _, ElementExt as _, Icon, IconName,
    InteractiveElementExt as _, Root, Selectable as _, Sizable as _, StyledExt as _, Theme,
    ThemeStyled as _, WindowExt as _,
    accordion::Accordion,
    animation::EffectTransition as Transition,
    attachment::{
        Attachment, AttachmentActions, AttachmentContent, AttachmentDescription, AttachmentMedia,
        AttachmentTitle,
    },
    avatar::Avatar,
    bubble::{Bubble, BubbleContent, BubbleReactions},
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    checkbox::Checkbox,
    collapsible::Collapsible,
    dialog::{DialogAction, DialogClose, DialogFooter},
    empty::{Empty as EmptyState, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    hover_card::HoverCard,
    input::{
        Backspace as InputBackspace, Copy as InputCopy, Delete as InputDelete, DisplayMap,
        Enter as InputEnter, Escape as InputEscape, IndentInline as InputIndentInline, InlineToken,
        InlineTokenClickEvent, InlineTokenContext, InlineTokenSpan, Input, InputContent,
        InputEvent, InputState, MoveDown as InputMoveDown, MoveLeft as InputMoveLeft,
        MoveRight as InputMoveRight, MoveUp as InputMoveUp, Paste as InputPaste, Rope, Textarea,
        TextareaState,
    },
    marker::{Marker, MarkerIcon},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    message::MessageAlignment,
    message_scroller::{MessageScroller, MessageScrollerState},
    notification::NotificationType,
    popover::Popover,
    progress::{Progress, ProgressCircle},
    radio::{Radio, RadioGroup},
    resizable::{h_resizable, resizable_panel, v_resizable},
    scroll::{ScrollableElement as _, ScrollbarAxis},
    searchable_list::SearchableListItem,
    select::{Select, SelectEvent, SelectState},
    switch::Switch,
    tab::{Tab, TabBar},
    tag::Tag,
    tooltip::Tooltip,
    v_flex,
};
use gpui_fps::FpsMonitor;
use image::ImageDecoder as _;
use sha2::{Digest as _, Sha256};
use similar::{ChangeTag, TextDiff};
use timeline_loading::{PreparedTimeline, TimelineInstall};
#[cfg(test)]
#[path = "perf_probe_tests.rs"]
mod perf_probe_tests;
#[cfg(test)]
#[path = "remote_read_pacing_tests.rs"]
mod remote_read_pacing_tests;
#[cfg(test)]
#[path = "team_tests.rs"]
mod team_tests;
#[cfg(test)]
#[path = "timeline_tests.rs"]
mod timeline_tests;
use crate::agent_updates::{self, AgentUpdatePanelAction};
use crate::settings_nsh_host::{
    ImChannelsController, OperatorAccessController, SettingsHostAccess, archived_session_id,
    build_archived_snapshot, build_settings_nsh_theme_overrides_json, build_settings_theme_palette,
    build_theme_palette_cards, settings_locale_to_nsh_locale, swatch_for_definition,
};
use tokio::sync::{mpsc, oneshot, watch};
use vibex_agent_acp::build_runtime_option_catalog_for_agents;
#[cfg(test)]
use vibex_app_update::UpdateRelease;
use vibex_app_update::{
    AppUpdateError, CheckReason, InstallationKind, UpdateChannel, UpdateSnapshot, UpdateState,
    is_nightly_version, is_nightly_version_str, select_notes_section,
};
#[cfg(test)]
use vibex_backend::BackendResult;
use vibex_backend::{
    AgentBackend as _, BackendError, BackendEvent, BackendEventStream, BackendFacade,
    BackendOperation, BackendProjection, MutationRequest, NativeBackend,
};
use vibex_browser::BrowserServiceEvent;
use vibex_computer::ComputerServiceEvent;
use vibex_core::{
    AgentAuthCatalog, AgentAuthContext, AgentAuthContextAuthenticateRequest,
    AgentAuthContextStatus, AgentAuthContextVerifyRequest, AgentAuthMethodEffect,
    AgentAuthMethodKind, AgentAuthenticationOperationId, AgentAutoUpdateMode, AgentBuiltinTool,
    AgentCommandDiscoverRequest, AgentCommandEntry, AgentCommandExecuteRequest,
    AgentCommandExecutionBehavior, AgentCommandSourceKind, AgentCommandTrigger,
    AgentGoalControlRequest, AgentId, AgentListRequest, AgentManagedInstallStatus,
    AgentMessagePhase, AgentSession, AgentSessionRuntimeSelectionState, AgentSessionSafety,
    AgentSessionState, AgentSnapshotEntry, AgentTimelineDisplaySettings,
    AgentTimelineReasoningDisplayMode, AgentTokenUsage, AgentToolPreferences,
    AgentUpdateCheckInterval, AgentUpdateCheckReason, AgentUpdateSummarySnapshot,
    AttachRuntimeRequest, BrowserCaptureQuality, BrowserDataClearReport, BrowserLoginImportReport,
    BrowserLoginImportRequest, BrowserProfileSource, CancelAgentSessionRuntimeSwitchRequest,
    ComputerAvailability, ComputerUnavailableReason, ContinueAgentTurnRequest,
    CreateAgentSessionRequest, DetachRuntimeRequest, ElicitationField, ElicitationFieldKind,
    ElicitationRequest, ElicitationResolutionAction, FetchTimelineRequest, FileEntryKind,
    FileOperationKind, FileOperationPatchFormat, ForkAgentSessionRequest,
    GetMessageSubmissionRequest, GitProjectEligibilityState, GitProjectIneligibleReason,
    GitStatusSummary, GitWorktreeAssistanceSessionRequest, GitWorktreeConflictKind,
    GitWorktreeDiscardRequest, GitWorktreeOperationRecord, GitWorktreeOperationStatus, GoalAction,
    GoalPhase, GroupPresentationCommand, GroupPresentationReply, MessageAttachment,
    MessageSubmissionState, MessageSubmissionStatus, OpenWorkspaceRequest, PermissionResolution,
    PermissionResponseKind, PlanStepStatus, PresentationActivationPolicy, PresentationState,
    ProjectId, ProjectRecord, PromptId, PromptUsageRecordRequest, ProviderProfileSummary,
    RcImportPayload, RenameAgentSessionRequest, RenameProjectRequest, ReplaceUserMessagePayload,
    RequestId, ResolvePermissionRequest, RuntimeAuthSource, RuntimeAuthSourceAvailability,
    RuntimeAuthSourceKind, RuntimeAuthSourceSummary, RuntimeClientId, RuntimeLeaseRole,
    RuntimeModelSelection, RuntimeSelectionInteraction, SendAgentMessageRequest,
    SessionRuntimeFeature, SessionRuntimeFeatureKind, SessionRuntimeOption,
    SessionRuntimeOptionCatalog, SessionRuntimeSelection, SessionRuntimeSelectionStatus,
    SessionToolChoice, SessionToolSettings, SessionTreeNode, SetDesiredAgentSessionRuntimeRequest,
    SteerAgentMessageRequest, SteerMessageOutcome, TerminalCreateRequest, TerminalId,
    TerminalSession, TerminalStatus, TerminalSwitchShellRequest, TimelineItem, TimelineItemId,
    TimelineLiveEvent, TimelinePage, TimelinePayload, TimelineRedactionState, TimelineSource,
    TimelineTurnStart, UserMessageDelivery, UserMessagePayload, VIBEX_USE_MAX_MENTIONS,
    VIBEX_USE_REACTION_CORRELATION_PREFIX, VibexSessionId, VibexUseMention,
    VibexUsePresentationCapability, VibexUseUnavailableReason, WorkspaceMode, WorkspaceRecord,
    agent_session_turn_requires_continuation, is_auto_continue_terminal_error_code,
    latest_timeline_turn_blocks_auto_continue, latest_timeline_turn_ended_normally,
    latest_timeline_turn_was_explicitly_cancelled, managed_worktree_name_slug,
    normalize_agent_session_title, unix_timestamp_ms,
};
use vibex_desktop_model::HelperAiSource;
use vibex_desktop_model::HelperAiUiState;
use vibex_desktop_model::{
    AgentOrderEntry, AgentOrdering, AgentPlanProjection, AgentSortStrategy,
    BACKGROUND_IMAGE_EXTENSIONS, BACKGROUND_IMAGE_MAX_BLUR_PERCENT,
    BACKGROUND_IMAGE_MAX_DIM_PERCENT, BACKGROUND_IMAGE_MIN_BLUR_PERCENT,
    BACKGROUND_IMAGE_MIN_DIM_PERCENT, BackgroundImageFit, BrowserLinkOpenMode, BrowserSearchEngine,
    BrowserStartPage, BrowserUiState, CloseBehavior, ComposerAttachment, ComposerQueueCommand,
    ComposerQueueEntry, ComposerQueueSendMode, ComposerSuggestionSelection, ComposerTrigger,
    ComputerPanelMode, ComputerUiState, DesktopBehaviorUiState, DesktopUiStateV1,
    EditorAutosaveMode, GitSelectionKey, LocaleMode, MessageSendKey, NavigationHistory,
    NetworkProxyMode, NetworkProxyUiState, NewSessionLocation, NewSessionProjectTicket,
    NewSessionSubmissionStage, NewSessionTransport, NewSessionWorkspaceState, Pane, PaneLayout,
    PaneTree, PhoneUiState, PredictedSessionInput, PreviewWindowMode,
    RUNTIME_SELECTION_PREFERENCE_LIMIT, ReasoningDisplayMode, ReasoningExpansionMode,
    RepoHubDefaultTab, RuntimeCascadeChoice, RuntimeCascadeProjection, RuntimeModelFavorite,
    SESSION_GROUP_SPLIT_SCALE, SIDEBAR_AUTO_ARCHIVE_MAX_DAYS,
    SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT, SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT,
    SUBAGENT_NESTING_LIMIT, SessionContentWidthMode, SessionGroupSplitPosition,
    SessionGroupUiState, SessionUiState, SidebarHierarchyMode, SidebarModeTabOrder,
    SidebarMutationOutcome, SidebarMutationRejection, SidebarOrganizationItem,
    SidebarOrganizationScope, SidebarOrganizationState, SidebarOrganizationView,
    SidebarProjectAppearance, SidebarProjectLogo, SidebarProjectLogoColor,
    SidebarProjectProjection, SidebarQueuedSend, SidebarRuntimeScope, SidebarScheduledSend,
    SidebarSessionSort, SidebarState, SidebarTopNavItem, SidebarTopNavMoveAction, SidebarUiState,
    SidebarWorkspaceProjection, StartupDestination, SubagentCardFacts, TerminalOpenMode,
    TerminalWorkingDirectory, ThemeMode as ModelThemeMode, ThrottledUiStateWriter,
    TimelineAnchorSpan, TimelineConversationTurn, TimelineDelegationProjection,
    TimelineFollowState, TimelineModel, TimelineProcessActivityGroup, TimelineRow, TimelineRowKind,
    TurnWaitReason, UiStateStore, UnifiedDiffLineKind, UpdateChannelPreference, WorkbenchRoute,
    WorkspaceContextProjection, WorkspaceLayoutState, WorkspaceStateScope,
    WorktreeLifecycleDisplayState, active_collaborations, clamp_editor_autosave_delay_ms,
    complete_string_order, composer_trigger_at, current_active_goal, current_agent_plan,
    custom_worktree_path_is_absolute, has_managed_child_agent_delegations,
    is_runtime_model_favorite, move_string_relative, move_strings_relative, nest_subagent_rows,
    ordered_agent_ids, parse_unified_diff, predicted_session_input_from_items,
    runtime_auth_source_use_count, runtime_selection_use_count,
    sidebar_project_custom_logo_file_is_valid, sidebar_project_items_for_workspace_with_sort,
    sidebar_project_items_with_sort, sidebar_project_projections_with_workspace_order_and_sort,
    sidebar_root_items, split_share, subagent_card_facts,
    timeline_agent_message_count_after_sequence, timeline_conversation_turns,
    timeline_conversation_turns_with_leading_turn_start,
    timeline_conversation_turns_with_reasoning_mode, timeline_row_delegation, turn_wait_reason,
};
use vibex_desktop_runtime::DriverState;
use vibex_desktop_runtime::{
    AuthoritativeRefetch, DesktopEvent, DesktopEventStream, DesktopRuntime, DesktopRuntimeConfig,
    DesktopRuntimeFacade, DesktopRuntimeMode, LocalClientsSnapshot, PREVIEW_APP_ID,
    ProviderConfigChangePhase, RC_APP_ID, STABLE_DESKTOP_APP_ID, SessionGroupPresentationRequest,
    SidebarOrganizationRequest, StorageCleanupKind, StorageCleanupReport, runtime_option_ref,
    validate_external_open_url,
};
use vibex_settings_ui::SettingsRoot;
use vibex_settings_ui::bridge::{
    AboutSettingsSnapshot, AboutUpdatePhase, ArchivedPreviewRole, ArchivedPreviewTurn,
    ArchivedSelectionKey, ArchivedSessionPreviewSnapshot, BrowserProfileSourceItem,
    BrowserProfileSourcesSnapshot, BrowserSettingsSnapshot, ComputerReadinessKind,
    ComputerSettingsSnapshot, ConnectionRowSnapshot, ConnectionRowStatus, ConnectionTransport,
    ConnectionsProbeSnapshot, ConnectionsSnapshot, HelperAiAgentItem, HelperAiCatalogSnapshot,
    HelperAiGatewayModelItem, HelperAiProviderItem, HelperAiTestSnapshot,
    LocalClientsStatusSnapshot, PendingSshSetupItem, ProvisioningPhase, SettingsBridge,
    SettingsCommand, SettingsInstanceOption, SettingsInstanceSwitcherSnapshot, SettingsLocale,
    SettingsSection, SettingsSnapshot, SettingsUiAppearance, ShortcutCategory, ShortcutRowSnapshot,
    ShortcutsSnapshot, SshDiscoveredHost, SshLogSnapshot, SshProvisioningDialogSnapshot,
    StorageUsageBreakdown, StorageUsageSnapshot, ThemePaletteCardSnapshot,
    WslProvisioningDialogSnapshot,
};
use vibex_settings_ui::search::SettingsSearchCandidate;
use vibex_ui::{
    AgentFileGitController, ElicitationFormDraft, GpuiThemeMode, ManagementWorkflowCapabilities,
    ManagementWorkflowController, ShellKind, TerminalWorkflowCapabilities,
    TerminalWorkflowController,
};

use crate::markdown::{
    MarkdownLinkKind, MarkdownPresentation, RangeHighlight, RenderedText, TextView, TextViewState,
    escape_markdown_literal, is_file_url, is_windows_drive_path, local_file_path,
    markdown_link_kind, plain_text as markdown_plain_text, resolve_workspace_path,
    resources as markdown_resources, text_view_style, utf8_prefix,
};
use crate::typography::{apply_code_font_weight, apply_terminal_visuals, code_font_weight};
use crate::usage_hover::{
    ComposerUsageHoverCallbacks, ComposerUsageHoverModel, ComposerUsageHoverTab,
    render_composer_usage_hover_card,
};
use vibex_core::AgentSubscriptionQuota;

use crate::actions::{
    CloseSessionPane, FocusNextSessionPane, FocusPrevSessionPane, FocusSettingsSearch,
    FocusWorkspaceSearch, FormatActiveFile, GoToLineInEditor, NavigateBack, NavigateForward,
    NewSession, OpenCommandPalette, OpenConversationFind, OpenDocumentOutline, OpenQuickOpen,
    OpenRuntimeManager, OpenSettings, PairMobileDevice, RedoImageEdit, RephraseComposerDraft,
    RetryRuntime, SaveActiveFile, SendSelectionToChat, SplitSessionDown, SplitSessionRight,
    ToggleBotLiveCoPilot, ToggleBotLiveMute, ToggleComposerMode, ToggleLineComment, TogglePreview,
    ToggleRightRail, ToggleSidebar, UndoImageEdit, ZoomEditorIn, ZoomEditorOut, ZoomEditorReset,
};

use crate::activity_indicator::ActivityIndicator;
use crate::appearance_background;
use crate::assets::{agent_brand_asset, agent_brand_icon, model_brand_icon, window_icon};
use crate::code_workbench::{
    CodeRightRail, CodeWorkbench, CodeWorkbenchEvent, CodeWorkbenchPersistedState, FileRowDrag,
    PreviewWindowHost, RightRailMode,
};
use crate::directory_picker::{
    DirectoryBrowseTarget, DirectoryFavoritesHandler, DirectoryPickHandler, DirectoryPickerDialog,
};
use crate::gpui_ext::{
    DOCS_SELF_HOSTED_SERVER_URL, LazyScrollableExt as _, PinnedScrollbar as _, ScrollGutter as _,
    button_with_aria_label, solid_empty_border, tab_strip_drop_cue,
};
use crate::hint_layer::{self, hint_notification};
use crate::image_editor::{
    ImageEditSession, ImageEditTool, apply_arrow, apply_brush, apply_circle, apply_crop,
    apply_mosaic, apply_rectangle, apply_text,
};
use crate::local_history_import::LocalHistoryImportDialog;
use crate::local_home_attach::{
    LocalAttachedRuntime, LocalHomeLockOwner, bootstrap_local_desktop_attachment,
    probe_local_home_owner, take_over_local_home,
};
use crate::locale::{self, Strings};
use crate::management::{ManagementCenter, ManagementEvent, PluginAuthoringDraft};
use crate::motion::{self, hover_blend, hover_listener};
use crate::onboarding;
use crate::performance_log;
use crate::platform::{
    StorageUsage, launch_at_login_enabled, open_external_url, reveal_path_in_file_manager,
    set_launch_at_login, storage_usage, ui_state_path,
};
use crate::remote_access_pairing::open_remote_access_pairing;
use crate::remote_client::{
    DesktopRemoteCredential, DesktopRuntimeRegistry, DesktopRuntimeRegistryStore, LOCAL_RUNTIME_ID,
    PairingEntryKind, RegisteredRuntime, claim_desktop_pairing_offer_as, claim_server_pairing_code,
    claim_server_pairing_link,
};
use crate::responsive::WorkbenchVisibility;
use crate::shimmer::ShimmerText;
use crate::single_instance::LaunchClaim;
use crate::skeleton;
use crate::spinner::Spinner;
use crate::ssh_connection::{
    LaunchConfig, MIN_FREE_KB, ProvisioningRunOutcome, ProvisioningService,
    ProvisioningServiceEvent, ProvisioningSnapshot, ProvisioningStatus, ProvisioningStep,
    RemoteHomeConflictPolicy, RemoteHomeInspection, SshCommand, SshConnectionProfile,
    SshDestination, SshHostEntry, SshMacOsLifecycle, SshProfileStore, SshProvisioningEffects,
    SshRuntimeChannel, SshUpgradePolicy, TunnelProcess, TunnelSpec, UploadProgressTracker,
    default_ssh_config_path, discover_default_hosts, download_server_artifact_for_os,
    normalized_server_os, probe, resolve_effective_default, select_local_port,
    select_server_artifact_for_os, supervisor,
    wsl::WslCommand,
    wsl_profile::{WslConnectionProfile, WslProfileStore},
    wsl_provision::{WslProvisionStage, WslProvisioner},
};
use crate::terminal_surface::{TerminalSurface, available_shells, bind_terminal_keys};
use crate::typography as type_scale;
use crate::usage::UsageView;
use crate::{DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH, resize_seam, theme};
use vibex_desktop_runtime::{
    HomeLocalGatewayRecord, HomeOwnerControlConfig, HomeOwnerControlHandle, HomeOwnerControlHooks,
    HomeOwnerInspection, HomeOwnerKind, HomeYieldOutcome, home_lock_is_free,
    wait_for_successor_owner,
};
use vibex_remote_client::{RemoteConnectionState, WebRemoteBackend};

mod types_and_constants;
#[allow(unused_imports)]
pub(in crate::app) use types_and_constants::*;
pub(crate) use types_and_constants::{TITLE_BAR_HEIGHT, clear_stale_remote_timeout_agent_error};
mod timeline_model;
pub(crate) use timeline_model::remote_error_into_vibex;
#[allow(unused_imports)]
pub(in crate::app) use timeline_model::*;
mod timeline_layout;
#[allow(unused_imports)]
pub(in crate::app) use timeline_layout::*;
pub(crate) use timeline_layout::{session_search_keyword_highlight, session_search_match_ranges};
mod pane_and_workbench_types;
#[allow(unused_imports)]
pub(in crate::app) use pane_and_workbench_types::*;
mod composer_actions;
mod composer_render;
mod delegation_and_stall;
mod helpers_layout_composer;
mod new_session_actions;
mod new_session_render;
mod remote_events_and_catalog;
mod remote_provisioning;
mod session_archive_and_theme;
mod session_terminal;
mod sidebar_org;
mod sidebar_render;
mod timeline_render;
mod timeline_surface_state;
mod workbench_init;
#[allow(unused_imports)]
pub(in crate::app) use helpers_layout_composer::*;
pub(crate) use helpers_layout_composer::{
    WindowControlSide, render_onboarding_window_controls, window_control_layout_for_onboarding,
};
mod foundation_settings;
pub(crate) use foundation_settings::relative_time_label;
#[allow(unused_imports)]
pub(in crate::app) use foundation_settings::*;
pub use foundation_settings::{
    bind_foundation_keys, claim_workbench_launch, open_workbench_window,
};

#[cfg(test)]
mod source_test_support;
#[cfg(test)]
pub(crate) use source_test_support::app_source;
#[cfg(test)]
#[path = "app/tests/route_picker.rs"]
mod route_picker_tests;
#[cfg(test)]
mod tests;

/// Every piece of state that belongs to one session's conversation view.
///
/// A session view is a *complete*, independently owned unit: the timeline and
/// its derived caches, the scroll and measurement state, the runtime selection,
/// the streaming bookkeeping and the reader's expansion choices. Nothing that
/// one session's view needs is allowed to live outside this struct, because
/// anything left outside is shared with every other session and is therefore
/// clobbered as soon as two views are on screen at once.
///
/// A group workspace keeps one live view per pane, and every session that is
/// selected, grouped or opened as a child Agent keeps its own view. Views are
/// stored in [`VibexWorkbench::session_views`]; `VibexWorkbench::view` holds the
/// one that is currently borrowed for rendering or mutation, and
/// `VibexWorkbench::view_session_id` names it. Rendering a group pane borrows
/// that pane's view, renders it, and hands it back — the state never leaves the
/// store, so no pane can observe or destroy another pane's view.
///
/// `VibexWorkbench` derefs to `SessionView`, so `self.timeline` (and every
/// other field below) resolves to the currently borrowed view. That keeps the
/// ~600 existing field accesses honest: they always mean "the view being
/// rendered", which is exactly what the renderer wants.
pub struct SessionView {
    timeline: TimelineModel,
    runtime_selection: Option<AgentSessionRuntimeSelectionState>,
    token_usage: Option<AgentTokenUsage>,
    agent_generation_stats: Option<AgentGenerationStats>,
    agent_loading: bool,
    agent_error: Option<String>,
    agent_turn_pending: bool,
    pending_user_message_edit: Option<PendingUserMessageEdit>,
    inline_user_message_edit: Option<InlineUserMessageEdit>,
    turn_preview_rail_visible: bool,
    turn_preview_active_index: Option<usize>,
    /// The session's user-turn index, which is what the conversation rail
    /// numbers its slots from. `None` until the read lands, and the rail falls
    /// back to the loaded window while it is missing. Kept per session view so
    /// concurrently mounted panes (such as a side chat or split group) never
    /// reset each other's index into a reload loop.
    rail_turn_index: Option<Rc<RailTurnIndex>>,
    /// Whether a turn-index read is travelling for this session.
    rail_turn_index_loading: bool,
    /// The session whose turn-index read the authority declined.
    rail_turn_index_failed: Option<VibexSessionId>,
    /// Prompt texts read back for rail cards of turns the window does not
    /// hold, keyed by the turn's user-row sequence.
    rail_turn_preview_text: HashMap<i64, String>,
    /// Turns whose prompt text is already travelling for this session.
    rail_turn_preview_in_flight: BTreeSet<i64>,
    /// The turn a rail click asked for in this session, while history pages
    /// toward it.
    pending_rail_turn_jump: Option<RailTurnJump>,
    timeline_item_index: RefCell<TimelineItemIndex>,
    timeline_follow: TimelineFollowState,
    /// The transcript's own scroll position and row layout.
    ///
    /// A `gpui::list` owns both, and it is the element that carries gpui-fast's
    /// list layer: rows are replayed from the layer rather than rebuilt on every
    /// scrolled frame. `v_virtual_list` had no layer path at all, so the
    /// transcript composited nothing while it scrolled. See
    /// `docs/specs/surfaces/timeline-scrolling.md`.
    timeline_scroll: gpui::ListState,
    /// Whether the backend reported history below this view's oldest item.
    ///
    /// Per view, because it describes the window that view holds rather than
    /// the session in the abstract.
    timeline_has_older: bool,
    /// Whether this view's oldest row sits inside a conversational turn.
    ///
    /// A read looks for a turn boundary for the end of a page, so this is only
    /// true while that turn is too long to be handed over in one page: the rows
    /// still to come are older than the ones on screen, and the turn's own
    /// header — when it started, how long it worked — would move under the
    /// reader as they arrive. The leading turn reads as loading until its first
    /// row is here, and only then does it show a duration.
    timeline_starts_mid_turn: bool,
    /// Earliest pre-gap sequence where a live event batch skipped rows in this
    /// view. Every settled turn strictly before this sequence remains
    /// contiguous and immutable, so a lagged resume can re-read from a turn
    /// boundary at or before this sequence instead of dropping the whole
    /// loaded transcript.
    timeline_live_gap_sequence: Option<i64>,
    /// How many older pages this view has outstanding.
    timeline_older_in_flight: usize,
    /// Row ids whose tool detail is being read back right now.
    ///
    /// There is no "already applied" set beside it: an item that carries a
    /// complete payload is its own record, so a refresh that replaces it with
    /// a summary asks for the detail again instead of trusting a stale note.
    timeline_detail_in_flight: BTreeSet<String>,
    timeline_scroll_to_latest_pending: bool,
    timeline_scroll_anchor_pending: bool,
    timeline_list_padding_top_px: f32,
    timeline_scroll_wheel_idle_task: Option<Task<()>>,
    timeline_bottom_control_visible: bool,
    timeline_bottom_control_mounted: bool,
    timeline_bottom_control_close_task: Option<Task<()>>,
    timeline_duration_tick_task: Option<Task<()>>,
    timeline_scrollbar_interaction_active: bool,
    /// How far the next render should nudge the transcript to reveal a row.
    ///
    /// Accumulated because the reveal runs inside the list's own prepaint,
    /// where every `ListState` accessor borrows a layout that prepaint already
    /// holds. Applied by [`Self::apply_pending_timeline_reveal`].
    pending_timeline_reveal_delta: Pixels,
    /// The transcript's viewport as the last frame laid it out.
    ///
    /// Cached because the reveal below runs inside the list's own prepaint, and
    /// reading `ListState::viewport_bounds` there borrows the layout that
    /// prepaint already holds — a panic, not a stale value.
    timeline_viewport: Bounds<Pixels>,
    /// The width the list last laid the transcript out at.
    ///
    /// `gpui::list` drops every item's height hint when its width or padding
    /// changes — its first layout does exactly that — and a hint-less row
    /// contributes no height. The list is then only as tall as the rows it has
    /// measured, so the scrollbar, the anchor mapping and `scroll_to_end` all
    /// describe a shorter document than the one on screen, and every row it
    /// measured while the reader scrolled made the extent jump by that row's
    /// height. Tracking the width is what tells [`Self::sync_timeline_list_rows`]
    /// that the hints have to be seeded again, once the layout has settled.
    timeline_list_seen_width: Pixels,
    /// The width the list's row hints were last seeded at.
    ///
    /// `None` while the width is still moving, which is also what marks the
    /// hints as lost and asks for the next seed.
    timeline_list_hint_width: Option<Pixels>,
    /// The turn ids the list's rows were last synced against, in row order.
    ///
    /// A count change alone cannot say *which* rows moved: an append keeps every
    /// row above it, a prepend shifts them all. Comparing the ids tells the sync
    /// whether it may splice the ends — keeping the measured heights of the rows
    /// the reader is holding — or has to re-seed the whole table.
    timeline_list_synced_turn_ids: Vec<String>,
    /// Whether a seed is owed once the width holds still.
    ///
    /// A pane animating its width must not seed on every frame of the animation,
    /// but the seed cannot simply be skipped either: the list drops its hints on
    /// each width change, and a list without hints reports a document only as tall
    /// as the rows it has measured. This says the wipe still has to be answered
    /// once the width settles, so the frame that follows an animation is not
    /// mistaken for the frame after a splice.
    timeline_list_seed_pending: bool,
    /// What the last transcript frame left the list at, and how far the wheel
    /// has asked it to move since.
    ///
    /// Only read when `VIBEX_TIMELINE_TRACE` is set, and only built in debug
    /// builds: [`Self::trace_timeline_scroll`] compares the two to name a frame
    /// that moved the transcript by something the reader did not ask for, and
    /// prints the state around it.
    #[cfg(debug_assertions)]
    timeline_trace: TimelineScrollTrace,
    timeline_row_sizes: Rc<Vec<Size<gpui::Pixels>>>,
    /// The timeline revision [`Self::timeline_row_sizes`] was built for.
    ///
    /// A parked view is not rendered, so a projection replaced while it was
    /// parked leaves extents that describe the conversation as it stood then.
    /// Comparing the stamp against the live revision is what tells a restore its
    /// table is stale before the first frame clamps the scroll offset to it.
    timeline_row_sizes_revision: u64,
    timeline_measured_turn_heights: BTreeMap<String, f32>,
    timeline_measured_turn_layout_signatures: BTreeMap<String, u64>,
    /// Geometry fingerprints of settled turns whose natural height has been
    /// measured inline (outside a fixed-height `.cached()` `TimelineTurnView`).
    /// Seeded heights preserved across turn completion, width reflows, or
    /// session restores are absent from this map so the turn measures inline
    /// before locking into `.cached(w_full().h(row_height))`.
    timeline_settled_turn_measured_fingerprints: BTreeMap<String, u64>,
    timeline_streaming_shrink_candidates: BTreeMap<String, StreamingShrinkCandidate>,
    timeline_pending_turn_heights: BTreeMap<usize, (String, f32)>,
    timeline_estimated_turn_heights: BTreeMap<String, (u64, f32)>,
    timeline_turn_layout_signature_cache: BTreeMap<String, (u64, u64)>,
    timeline_process_unit_heights: BTreeMap<String, TimelineProcessUnitHeight>,
    /// What each Claude subagent card states, keyed by its launching row and
    /// valid for the rows it was read from.
    claude_subagent_card_facts_cache: HashMap<String, (u64, SubagentCardFacts)>,
    /// How many subagent cards the row being rendered sits inside.
    claude_subagent_card_depth: usize,
    /// The process-unit walk of each turn, keyed by turn id and stamped with the
    /// fingerprint of the inputs the walk read.
    ///
    /// The walk is O(process_rows) and mints a unit — and its id string — for
    /// every row or collapsed group, while the renderer and the height estimator
    /// each ask for it on every frame the turn is painted. A turn holding a
    /// whole session's work therefore rebuilt the same units twice per frame for
    /// a shape that had not moved. The units are a pure function of the turn's
    /// rows and the view's display state, so they are retained between frames
    /// and rebuilt only when that fingerprint moves.
    timeline_process_units_cache: BTreeMap<String, (u64, Rc<Vec<TimelineProcessUnit>>)>,
    /// Measured heights of the rows inside an expanded process group, keyed by
    /// row id. SPIKE: windowing the group body keeps the rows it did not build,
    /// and this is the table the next frame places them from. See
    /// [`timeline_group_body`].
    timeline_group_row_heights: BTreeMap<String, TimelineGroupRowHeight>,
    /// SPIKE: the group-body rows the last frames built, in build order.
    ///
    /// Records which rows the window chose, so a test can assert the body
    /// stopped building every row and still builds the ones the viewport shows.
    #[cfg(test)]
    timeline_group_rows_built: Vec<usize>,
    timeline_disclosure_animating: bool,
    /// This frame's answer to [`Self::timeline_rows_hang_from_bottom`].
    ///
    /// Resolved before the transcript element is built, because the row
    /// builders run inside `gpui::list`'s own layout borrow and cannot read the
    /// list's scroll state.
    timeline_rows_hang_from_bottom_cached: bool,
    /// Frames until the row table has caught up with the last disclosure that
    /// moved. A virtual row's box is the height an earlier frame measured, so a
    /// disclosure that has stopped moving still draws against a stale box.
    timeline_disclosure_settle_frames: u8,
    /// True when the last full `render_agent_workbench_for` render had no
    /// transient top banners, bottom follow control, conversation find bar,
    /// empty state, fullscreen composer, or settling disclosure, allowing
    /// `TimelineView` passthrough frames (streaming / 30fps animations) to
    /// compose cached child views with zero `workbench.update()` calls.
    last_timeline_shell_passthrough_safe: bool,
    /// Timeline revision at which `request_expanded_timeline_details` last
    /// confirmed there are no unrequested inline-attachment detail candidates.
    timeline_inline_attachment_scan_revision: Option<u64>,
    /// The moving disclosure was opened with the screen held still, so the
    /// rows stay on their boxes' tops while the extent catches up with them.
    /// See [`Self::timeline_rows_hang_from_bottom`].
    timeline_disclosure_holds_screen: bool,
    /// Per-session exponentially damped bottom-follow & smooth jump controller.
    timeline_smooth_scroll: crate::timeline_motion::TimelineSmoothScroll,
    /// Per-session adaptive streaming reveal pacer for the active prose row.
    timeline_streaming_pacer: crate::timeline_motion::StreamingRevealPacer,
    /// One-shot entrance tracker for newly arriving live process rows.
    timeline_live_row_entrances: crate::timeline_motion::LiveRowEntranceTracker,
    /// This view's live-label frame gate: the gap since its last timeline frame
    /// and whether a running label may keep its sweep.
    ///
    /// It belongs here rather than in a static because both halves of the
    /// measurement are per view: the clock it subtracts from is the app's
    /// executor clock, and the frames it times are this view's own. See
    /// [`timeline_activity::LiveLabelFrameGate`].
    live_label_frame_gate: timeline_activity::LiveLabelFrameGate,
    timeline_load_updates: std::rc::Weak<RefCell<timeline_loading::TimelineLoadUpdates>>,
    timeline_layout_width: Option<f32>,
    timeline_markdown_sources: BTreeMap<String, (i64, TimelineMarkdownSourceSnapshot)>,
    /// The retained text-view state of every Markdown surface the borrowed
    /// view's own timeline has rendered, keyed by view id. Rendering itself
    /// belongs to the gpui-component text view; this only keeps the parse, the
    /// selection and the find-bar highlights alive across frames.
    ///
    /// The child Agent rail paints another session's timeline while this view is
    /// borrowed, so its surfaces are kept in
    /// [`VibexWorkbench::child_agent_markdown_states`] instead. See
    /// [`MarkdownSurfaceOwner`].
    markdown_text_states: BTreeMap<String, MarkdownTextState>,
    timeline_reasoning_summaries: BTreeMap<String, (i64, TimelineReasoningSummarySnapshot)>,
    timeline_tool_card_projections: BTreeMap<String, (i64, Rc<ToolCardProjection>)>,
    timeline_activity_projections: BTreeMap<String, (i64, CachedActivityProjection)>,
    timeline_image_dimensions: HashMap<PathBuf, Option<(u32, u32)>>,
    timeline_file_diff_previews: BTreeMap<String, (i64, Rc<AgentFileDiffPreview>)>,
    timeline_file_diff_scrolls: BTreeMap<String, gpui::ScrollHandle>,
    timeline_turn_file_changes: BTreeMap<String, (i64, Rc<TurnFileChangesSummary>)>,
    /// Revision-keyed cache of [`vibex_ui::resolve_session_ui_surfaces`] so
    /// per-row UI surface rendering and pinned-strip checks stay O(1) instead
    /// of rescanning the full timeline on every frame.
    timeline_resolved_ui_surfaces_cache: RefCell<Option<ResolvedUiSurfacesCacheEntry>>,
    /// Retained `.cached()` views for settled turns, keyed by turn id, so
    /// streaming updates to the active turn reuse settled visible turns without
    /// rebuilding their Markdown, disclosures, or Taffy layout trees.
    timeline_turn_views: BTreeMap<String, CachedTimelineTurnView>,
    /// Isolated `.cached()` elapsed-time labels for active incomplete turns so
    /// 1s duration ticks splice in place without rebuilding `TimelineSurfaceView`.
    timeline_elapsed_duration_views: BTreeMap<String, CachedElapsedDurationView>,
    conversation_turns_cache: Rc<Vec<Rc<TimelineConversationTurn>>>,
    conversation_turns_render_cache: Rc<RefCell<Rc<Vec<Rc<TimelineConversationTurn>>>>>,
    conversation_turns_cache_key: Option<ConversationTurnsCacheKey>,
    conversation_turns_summary: ConversationTurnsSummary,
    streaming_row_state: Option<StreamingRowStateCache>,
    content_width: SessionContentWidthMode,
    collapsed_timeline_rows: BTreeSet<String>,
    reasoning_expansion: BTreeMap<String, bool>,
    /// Rows whose settled body the reader asked to see whole.
    ///
    /// A long settled body is drawn as its head; this is the per-row override,
    /// kept for the view's life like every other disclosure the reader made.
    timeline_body_reveal: BTreeMap<String, bool>,
    /// Where a visible settled body is cut for the folded shape, by revision.
    ///
    /// The cut scans the body's head — a few kilobytes at most — but a body on
    /// screen asks for it every frame, so the row's revision is what keeps that
    /// scan off the frame path.
    timeline_body_folds: BTreeMap<String, (i64, TimelineBodyFold)>,
    /// Where each windowed body's chunks are and how tall the window found
    /// them, by row revision.
    timeline_body_windows: BTreeMap<String, (i64, Rc<TimelineBodyWindow>)>,
    timeline_process_expansion: BTreeMap<String, bool>,
    timeline_command_expansion: BTreeMap<String, bool>,
    timeline_file_changes_expansion: BTreeMap<String, bool>,
    composer_input: Option<Entity<TextareaState>>,
    composer_attachments: Vec<InlineComposerAttachment>,
    composer_attachment_serial: u64,
    composer_command_entry: Option<AgentCommandEntry>,
    suggestions: Vec<AgentCommandEntry>,
    /// Reusable Prompts offered by the `/` popup's quick-phrase tab.
    ///
    /// Both lists arrive from one discovery request, so switching tabs stays
    /// local and behaves the same against a paired authority as against the
    /// native one.
    phrase_suggestions: Vec<AgentCommandEntry>,
    /// Collaborators offered by the `@` popup's delegation tab, fetched beside
    /// the workspace files of `suggestions`.
    delegation_suggestions: Vec<AgentCommandEntry>,
    /// Conversations offered by the `@` popup's conversation tab.
    ///
    /// A conversation is context a task may point at, not a delegation target,
    /// so it has its own list and its own tab instead of sharing the
    /// collaborator rows.
    session_suggestions: Vec<AgentCommandEntry>,
    /// The Agent whose provider/model choice the delegation tab is editing.
    ///
    /// While this is set the popup shows that Agent's available
    /// configurations instead of the collaborator list; choosing one writes
    /// the row's explicit delegation selection.
    /// The rows of the open delegation configuration picker.
    suggestion_tab: ComposerSuggestionTab,
    suggestion_selection: ComposerSuggestionSelection,
    /// Which half of the selected delegation row owns Enter.
    suggestion_delegation_action: ComposerDelegationAction,
    /// Scrolls the popup's rows so a keyboard selection past the viewport
    /// stays visible; the list can hold more than the ten-row window.
    suggestion_scroll: ScrollHandle,
    suggestion_context: Option<ComposerSuggestionContext>,
    /// The trigger the reader closed with Escape, which keeps caret movement
    /// and further typing inside that same token from reopening the popup.
    suggestion_dismissed: Option<ComposerSuggestionDismissal>,
    suggestion_loading: bool,
    suggestion_request_serial: u64,
    composer_history: ComposerHistoryState,
    composer_expanded: bool,
    composer_run_tray_collapsed: bool,
    /// The prompt rephraser's panel, run and Undo for this view's draft.
    composer_rephrase: Option<ComposerRephrase>,
    /// The session whose draft the surface's height morph last painted. A
    /// borrow that moved to another session snaps the morph instead of
    /// gliding between two sessions' heights.
    composer_surface_session: Option<VibexSessionId>,
    /// The density probe's cached wrapped-row measurement. Kept per session
    /// view so a group's panes never share one probe, and rebuilt only when the
    /// draft, its inline tokens, the measuring width, or the font moves.
    composer_density_probe: Option<ComposerDensityProbe>,
    /// The placeholder string last applied to `composer_input`, so
    /// `render_composer` updates the textarea only when the predicted follow-up
    /// or its wrapped layout actually changes.
    composer_applied_placeholder: SharedString,
    /// Predicted input timeline item ids dismissed via Escape in this session.
    dismissed_predicted_inputs: BTreeSet<String>,
    composer_goal_editing: bool,
    composer_plan_expanded: Option<ComposerPlanIdentity>,
    dismissed_composer_plans: BTreeSet<ComposerPlanIdentity>,
    attachment_image_preview: Option<AttachmentImagePreviewState>,
    /// Bounded LRU cache of compact off-UI-thread downscaled `RenderImage`
    /// thumbnails for this session's 64x64 user message attachment tiles.
    ///
    /// Thumbnails never enter GPUI's unbounded `loading_assets` cache; every
    /// eviction or session switch drains retired `RenderImage`s into the
    /// workbench's texture graveyard so `Window::drop_image` frees their GPU
    /// atlas tiles cleanly.
    user_message_thumbnail_cache: user_message_thumbnails::UserMessageThumbnailCache,
    composer_queue_editing_id: Option<u64>,
    composer_queue_edit_attachments: Vec<InlineComposerAttachment>,
    composer_queue_edit_geometry: ComposerGeometry,
    /// The queued message being rewritten inside the Composer input itself.
    ///
    /// Set only when the edit started with an empty Composer, so the queued
    /// text could be loaded there instead of an inline row editor.
    composer_queue_edit_in_composer: Option<ComposerQueueEditInComposer>,
    /// Where this view's Composer was painted last frame.
    ///
    /// The geometry belongs to the view rather than to the workbench because a
    /// split paints one Composer per pane. Held globally, every pane's
    /// prepaint overwrote it and the surface that anchors to it — the command
    /// menu, the runtime cascade — opened over whichever pane happened to be
    /// painted last. A view keeps its own bounds, so a pane's menu lands on the
    /// pane that owns it; the root overlay reads the borrowed view, which the
    /// workspace leaves pointed at the selected (focused) pane.
    composer_geometry: ComposerGeometry,
    composer_queue_drop_target: Option<ComposerQueueDropTarget>,
    composer_terminals: Vec<TerminalSession>,
    selected_composer_terminal_id: Option<TerminalId>,
    composer_terminal_mode: bool,
    /// The Composer's bottom terminal panel is asked for. It stays true while
    /// the panel's close transition plays, so `mounted` is the flag the render
    /// path reads.
    composer_terminal_panel_open: bool,
    /// The bottom terminal panel is in the element tree. It outlives `open` by
    /// one transition so the input can be lowered back down smoothly.
    composer_terminal_panel_mounted: bool,
    composer_terminal_panel_close_task: Option<Task<()>>,
    composer_terminal_expanded: bool,
    composer_terminal_height: f32,
    composer_terminal_resize_drag: Option<ComposerTerminalResizeDragState>,
    composer_terminal_drop_target: Option<ComposerTerminalDropTarget>,
    composer_terminal_surfaces: BTreeMap<String, Entity<TerminalSurface>>,
    active_composer_terminal_surface_id: Option<String>,
    suggestion_task: Option<Task<()>>,
    /// Owns this view's keystrokes, IME state and draft, so a pane cannot
    /// type into another session's composer.
    composer_subscription: Option<Subscription>,
    /// The last [`Self::calculate_estimated_resident_bytes`] result, refreshed
    /// whenever the view is stored back into the session-view cache.
    ///
    /// A view sitting in that cache is not being mutated, so its footprint can
    /// only change while it is borrowed. Refreshing the estimate on store keeps
    /// the cache's byte budget exact while letting the eviction pass sum cached
    /// numbers instead of re-walking every stored view's timeline.
    resident_bytes: usize,
}

pub struct VibexWorkbench {
    focus_handle: FocusHandle,
    /// One terminal surface per terminal-mode session, keyed by session id.
    ///
    /// Held here rather than in [`SessionView`] because that cache evicts the
    /// coldest conversations; a session view is rebuilt for free, while a
    /// dropped `TerminalSurface` would close the Agent's PTY and take the
    /// running turn with it.
    session_terminal_surfaces: BTreeMap<String, Entity<TerminalSurface>>,
    /// The terminal-mode sessions whose surfaces are currently polling.
    ///
    /// A group workspace can show several terminal sessions at once, one per
    /// pane, and each visible grid has to keep its own frame stream. A hidden
    /// tab or a pane the maximized layout is not painting stays out of the set.
    active_session_terminal_ids: BTreeSet<String>,
    /// The terminal session whose page should take the keyboard once its
    /// surface is on screen.
    ///
    /// A sidebar row focuses itself when it is clicked, so selecting a
    /// terminal-mode session leaves the keyboard in the list even though the
    /// Agent's TUI is what the reader wants to type into. This request is
    /// consumed by the terminal page on the frame it renders, after the
    /// surface has registered its focus handle.
    session_terminal_focus_request: Option<String>,
    /// The conversation whose composer should take the keyboard once its pane
    /// renders.
    ///
    /// Selecting a pane is a selection of the session inside it, so the caret
    /// has to follow the pane: without this the click moved the focus ring and
    /// stopped there, and typing needed a second click on the textarea. The
    /// request names the session because the composer that has to adopt the
    /// caret is built one render after the click, while that session's view is
    /// borrowed.
    session_group_composer_focus_request: Option<String>,
    /// The session page's terminal render boundary, created on first use.
    session_terminal_view: Option<Entity<SessionTerminalView>>,
    /// The terminal session whose restart is in flight, so its button can say so.
    terminal_session_restart_pending: Option<String>,
    /// A failed restart, shown on the page that offered it.
    session_terminal_error: Option<String>,
    config: Option<DesktopRuntimeConfig>,
    runtime: Option<Arc<DesktopRuntime>>,
    /// Same-machine client attachment backing the local seat when another Vibex
    /// host (such as `vibex-server` or TUI authority) owns `VIBEX_HOME`.
    local_attached: Option<LocalAttachedRuntime>,
    /// Cooperative loopback control channel published while this desktop holds
    /// `<home>/.vibex-runtime.lock`.
    home_owner_control: Option<HomeOwnerControlHandle>,
    /// Optional opt-in inbound webhook HTTP listener (`--webhook-bind` or
    /// `VIBEX_WEBHOOK_BIND`) serving `/webhooks/plugins/{slug}/{hook_id}` and
    /// Forge webhooks while this desktop holds the local authority.
    webhook_server_handle:
        Arc<std::sync::Mutex<Option<vibex_desktop_runtime::WebhookServerHandle>>>,
    /// Reflects whether the embedded local runtime is currently parked behind
    /// an active remote session so incoming `yield_home` requests can retire it
    /// silently without disturbing the active remote view.
    home_owner_parked: Arc<std::sync::atomic::AtomicBool>,
    /// Receives cooperative `yield_home` requests from the control channel.
    home_yield_task: Option<Task<()>>,
    /// Watches the home lock while locally attached so the workbench can
    /// reclaim local ownership once the external host exits.
    local_attached_watch_task: Option<Task<()>>,
    /// One-shot conflict policy override chosen by the user in the SSH home
    /// conflict dialog for a specific profile id.
    ssh_conflict_policy_overrides: HashMap<String, RemoteHomeConflictPolicy>,
    /// The computer-use runtime, kept so the panel can be opened from anywhere
    /// without going back through the backend facade: it is a local-only
    /// authority, exactly like the runtime's terminal manager.
    computer_runtime: Option<Arc<vibex_desktop_runtime::ComputerRuntime>>,
    /// The Tokio handle the computer service lives on; the panel polls it from
    /// GPUI's executor, which has no reactor of its own.
    computer_tokio: Option<tokio::runtime::Handle>,
    /// The stream that raises the panel when an Agent starts driving the
    /// desktop, and tracks active computer-control indicators in the sidebar.
    /// Attached with the local runtime and dropped with it, so a shell driving
    /// a remote runtime never pops a panel for the machine underneath.
    computer_attention_task: Option<Task<()>>,
    /// Per-session live control indicators (browser, computer, phone) rendered
    /// in the session sidebar while an Agent session actively drives them.
    session_active_controls: HashMap<String, SessionActiveControls>,
    /// Subscribes to embedded-browser agent control lifecycle events.
    browser_control_task: Option<Task<()>>,
    /// Subscribes to phone virtual-screen lease revisions.
    phone_control_task: Option<Task<()>>,
    /// The computer-use readiness the settings page shows. Refreshed when the
    /// page opens and after every install or check, never on a repaint: it
    /// spawns a process.
    computer_status: Option<ComputerSettingsStatus>,
    /// The install or check that is in flight, so the button can say so.
    computer_driver_task: Option<Task<()>>,
    /// The open computer-use panel window, so a mode change can replace it
    /// rather than stack a second panel beside the first.
    computer_panel_window: Option<AnyWindowHandle>,
    /// In-flight async window creation for the computer-use panel.
    computer_panel_open_task: Option<Task<()>>,
    /// Embedded computer-use preview surface hosted inside the right rail.
    computer_panel_embedded: Option<Entity<crate::computer_surface::ComputerSurface>>,
    /// Whether the right rail is currently showing the embedded computer preview.
    computer_panel_active: bool,
    /// The live phone preview window, when one is on screen. A panel owns the
    /// only reason to stream, so this handle is also the stream's lifetime.
    phone_panel_window: Option<AnyWindowHandle>,
    /// In-flight async window creation for the phone preview panel.
    phone_panel_open_task: Option<Task<()>>,
    /// Embedded phone live preview surface hosted inside the right rail.
    phone_panel_embedded: Option<Entity<crate::phone_surface::PhoneSurface>>,
    remote_relay_server_allows_live_preview: Option<bool>,
    /// Device id currently streamed by `phone_panel_embedded`, so hiding or
    /// switching sessions can cleanly stop the stream even without a `Context`.
    phone_panel_embedded_device_id: Option<String>,
    /// Whether the right rail is currently showing the embedded phone preview.
    phone_panel_active: bool,
    /// Frameless always-on-top Floating Bot Companion Pill window.
    pub(super) bot_live_pill_window:
        Option<gpui::WindowHandle<crate::bot_live_pill::BotLivePillSurface>>,
    /// In-flight async window creation for the Floating Bot Companion Pill.
    pub(super) bot_live_pill_open_task: Option<Task<()>>,
    /// Click-through desktop annotation & Target-Anchored Confirm Pill overlay window.
    pub(super) bot_live_overlay_window: Option<AnyWindowHandle>,
    /// In-flight async window creation for the Live Co-Pilot overlay.
    pub(super) bot_live_overlay_open_task: Option<Task<()>>,
    /// Reactive mirror of the local runtime's global Speech-to-Text service.
    speech_state: speech_host::DesktopSpeechState,
    phone_panel_device_id: Option<String>,
    /// The shell the open panel is actually in.
    ///
    /// The saved preference and the open shell differ on purpose: the automatic
    /// panel always opens floating, so a reader whose preference is a window
    /// would have a floating panel on screen while the settings say "Window".
    /// The shell toggle reads this, not the preference, or choosing the shell
    /// the preference already names would do nothing.
    computer_panel_open_mode: Option<ComputerPanelMode>,
    phone_panel_open_mode: Option<ComputerPanelMode>,
    /// The subscription that notices the panel window going away, so the
    /// workbench's handle is dropped with it.
    _computer_panel_closed_subscription: Option<Subscription>,
    backend: Option<BackendFacade>,
    shared_workflow: Option<AgentFileGitController>,
    shared_terminal: Option<TerminalWorkflowController>,
    shared_management: Option<ManagementWorkflowController>,
    runtime_status: RuntimeStatus,
    /// Progress the runtime manager reports in place — connecting, restoring,
    /// upgrading. It is not a failure channel: failures wait in
    /// [`Self::runtime_note_error`] for the hint layer instead. Nothing that has
    /// already finished belongs here; see [`Self::live_stream_lagged`].
    runtime_note: Option<String>,
    /// A live-event gap that has already been repaired, waiting for
    /// [`Self::present_live_stream_lagged`] to announce it once.
    ///
    /// A gap is a fact about a moment — the stream fell behind, the workbench
    /// re-read the authority, and the transcript is whole again — so it is a
    /// transient hint rather than manager progress. Kept out of
    /// [`Self::runtime_note`] so the note line describes only actions still
    /// running, and out of the reach of the panel, whose reader could otherwise
    /// find a stale gap under the instance list long after the repair.
    live_stream_lagged: Option<LiveStreamLagged>,
    /// A failed runtime action, waiting for
    /// [`Self::present_runtime_note_error`] to hand it to the hint layer.
    ///
    /// Kept apart from [`Self::runtime_note`] so the manager's note line stays
    /// a progress line: an error belongs on the window's top-centered hint
    /// layer, not in a strip under the instance list that only exists while
    /// the manager is open.
    runtime_note_error: Option<String>,
    /// A failed write of `remote-runtimes.json`, waiting for
    /// [`Self::present_runtime_registry_error`] to hand it to the hint layer.
    /// Kept apart from [`Self::runtime_note`] because it is a failure rather
    /// than runtime progress.
    runtime_registry_error: Option<String>,
    ui_state: DesktopUiStateV1,
    ui_writer: Option<ThrottledUiStateWriter>,
    persistence_note: Option<String>,
    settings_operation_notice: Option<SettingsOperationNotice>,
    appearance_reload_pending: bool,
    sidebar_overlay_open: bool,
    sidebar_hover_preview_open: bool,
    sidebar_hover_preview_suppressed_until: Option<Instant>,
    sidebar_hover_preview_close_task: Option<Task<()>>,
    /// Set while a sidebar popup menu (context/dropdown) is open so the hover
    /// preview does not auto-close while the pointer is over the menu.
    sidebar_menu_hover_latch: bool,
    sidebar_context_menu_target: Option<SidebarContextMenuTarget>,
    sidebar_context_menu_runtime_id: Option<String>,
    sidebar_context_menu_id: Option<EntityId>,
    sidebar_project_appearance_popover: Option<String>,
    sidebar_project_appearance_popover_runtime_id: Option<String>,
    sidebar_project_logo_upload_task: Option<Task<()>>,
    /// The in-flight background-image picker, if any. Holding it keeps a second
    /// import from starting while the first is still reading its file.
    background_image_upload_task: Option<Task<()>>,
    sidebar_resize_drag: Option<SidebarResizeDragState>,
    right_panel_resize_drag: Option<RightPanelResizeDragState>,
    /// The developer FPS HUD's monitor, created the first time the Developer
    /// setting is on and dropped when it is turned off, which is also what
    /// releases GPUI's frame trace.
    fps_monitor: Option<Entity<FpsMonitor>>,
    /// Where the HUD has been dragged to since it was opened. Reset every time
    /// the Developer switch turns it on, so each open starts in the middle of
    /// the window.
    fps_hud_offset: FpsHudOffset,
    fps_hud_drag: Option<FpsHudDragState>,
    /// Records what the HUD measures into the diagnostics folder for as long as
    /// the Developer switch is on. Dropping the task stops the sampling.
    fps_monitor_recorder: Option<Task<()>>,
    pair_button_hovered: bool,
    update_snapshot: UpdateSnapshot,
    /// Whether the title-bar update panel is open. The panel opens only from
    /// the title-bar entry and stays open until the user closes it or the
    /// release it describes stops being relevant.
    update_panel_open: bool,
    /// Release version whose automatic download has already been requested.
    update_auto_download_version: Option<String>,
    update_status_task: Option<Task<()>>,
    update_action_task: Option<Task<()>>,
    agent_update_snapshot: AgentUpdateSummarySnapshot,
    agent_update_status_task: Option<Task<()>>,
    agent_update_action_task: Option<Task<()>>,
    remote_agent_update_settings: Option<vibex_core::AgentUpdateSettings>,
    remote_agent_update_sync_task: Option<Task<()>>,
    remote_network_proxy: Option<NetworkProxyUiState>,
    remote_network_proxy_task: Option<Task<()>>,
    plugin_advisory_task: Option<Task<()>>,
    agent_update_last_handled_notice_seq: u64,
    /// Timestamp when clicking outside the title-bar update panel just closed
    /// it, preventing a click directly on the trigger arrow from closing on
    /// mouse-down and immediately reopening on mouse-up.
    update_panel_dismissed_by_mouse_down_out_at: Option<Instant>,
    /// The staged RC-data import that the settings page requested.
    rc_import_task: Option<Task<()>>,
    /// The session whose Agent raised each elicitation request, keyed by
    /// request id.
    ///
    /// A form belongs to the session that asked the question, not to the view
    /// that happened to paint it, so pruning needs to be able to tell "this
    /// session is gone" from "this session is simply not on screen".
    elicitation_form_sessions: BTreeMap<String, VibexSessionId>,
    /// Live text fields of the elicitation forms, keyed by
    /// [`Self::elicitation_input_key`].
    ///
    /// The textarea is the only copy of what the user has typed, so the entity
    /// is owned here — outside every [`SessionView`] — and a form keeps its
    /// entity until its request is settled or its session goes away.
    elicitation_inputs: BTreeMap<String, Entity<InputState>>,
    elicitation_drafts: BTreeMap<String, ElicitationFormDraft>,
    ui_surface_inputs: BTreeMap<String, ui_surface_card::UiSurfaceInputEntity>,
    ui_surface_forms: BTreeMap<String, vibex_ui::UiSurfaceFormState>,
    ui_surface_selection_handles: BTreeMap<String, ui_surface_card::UiSurfaceSelectionHandles>,
    ui_surface_snapshots: BTreeMap<String, ui_surface_card::UiSurfaceSnapshotEntry>,
    ui_surface_html_cache: BTreeMap<String, String>,
    ui_surface_measured_heights: BTreeMap<String, u32>,
    ui_surface_inline_loading: BTreeSet<String>,
    /// HTML / MCP App UI surface IDs explicitly activated for inline headless
    /// Chrome rendering (either freshly published live during this app run or
    /// clicked by the user). Historical cards stay on their static PNG snapshot
    /// until activated so launching Vibex never spawns Chrome unprompted.
    ui_surface_inline_activated: BTreeSet<String>,
    /// `"{surface_id}:{revision}"` keys already auto-activated once for live
    /// surfaces published during this app run, so a surface reclaimed after
    /// switching sessions does not silently re-spawn Chrome on later visits.
    ui_surface_auto_activated: BTreeSet<String>,
    /// Wall-clock timestamp when this workbench started, used to distinguish
    /// freshly streamed HTML surfaces from historical ones.
    app_started_at_ms: i64,
    composer_submission_locators: Vec<ComposerSubmissionLocator>,
    composer_submission_states: Vec<MessageSubmissionState>,
    submission_poll_task: Option<Task<()>>,
    preview_overlay_open: bool,
    right_rail_overlay_open: bool,
    settings_open: bool,
    settings_snapshot: Option<DesktopUiStateV1>,
    open_settings_on_start: bool,
    settings_view: Entity<FoundationSettings>,
    remote_client: Option<DesktopRemoteClient>,
    /// Dedicated lazy local browser service used only to render sandboxed HTML /
    /// MCP App UI surfaces fetched from a paired remote runtime (isolated from
    /// any parked local `DesktopRuntime` profile).
    remote_ui_browser_service: Option<vibex_browser::BrowserService>,
    /// Remote summary user-message rows whose background inline-attachment
    /// detail read failed, keyed by `(session_id, row_id)` so failed reads do
    /// not spin on every render.
    timeline_inline_attachment_detail_failed: BTreeSet<(String, String)>,
    /// Per-runtime sidebar sync state, independent remote mutation queues, and
    /// isolated projection caches keyed by `runtime_id`.
    sidebar_store: RuntimeSidebarStore,
    /// Monotonic counter incremented on every authority switch so detached
    /// background submission callbacks from a previous authority never mutate
    /// the newly installed authority's workbench state.
    authority_generation: u64,
    /// Background SSH provisioning, its progress snapshots, and the tunnel it
    /// owns after Ready. The tunnel lives here so it survives the service.
    ssh_provisioning: Option<ProvisioningService<SshProvisioningEffects>>,
    #[allow(dead_code)]
    ssh_provisioning_start_task: Option<Task<()>>,
    /// The profile whose start task (probe → manifest → download) is in flight.
    ///
    /// The service does not exist yet while this is set, so `ssh_provisioning`
    /// is `None` for that whole window. Everything that reacts to "a run is
    /// happening" — the progress dialog, the row's Cancel, the queue — has to
    /// consult this as well, or the first minutes of a deployment are invisible
    /// and cannot be stopped.
    ssh_provisioning_resolving: Option<String>,
    /// Live stage for the preparing window, written by the start task.
    ///
    /// The task runs on Tokio and has no `AsyncApp`, so it cannot update the
    /// workbench itself. It publishes the stage it is in here and the poller
    /// below turns that into the snapshot the dialog renders.
    ssh_provisioning_preparing: Option<Arc<std::sync::Mutex<PreparingStage>>>,
    ssh_provisioning_upload_progress: Option<UploadProgressTracker>,
    #[allow(dead_code)]
    ssh_provisioning_preparing_task: Option<Task<()>>,
    /// Whether a start task (probe → manifest → download) is resolving.
    ///
    /// Provisioning is one run at a time — one service, one snapshot, one
    /// tunnel — but adding two hosts in a row is ordinary. Without this the
    /// second add replaced the first run's start task, and dropping that task
    /// aborted the first host's download mid-stream: the `.part` file stayed
    /// behind, no error was ever raised, and the row sat at "Offline / Not
    /// installed" for good.
    ssh_provisioning_starting: bool,
    /// Profiles waiting for the single provisioning slot, in arrival order.
    ///
    /// A set with an order: a host added twice is provisioned once, and the
    /// host added first is provisioned first.
    ssh_provisioning_pending: VecDeque<String>,
    #[allow(dead_code)]
    ssh_upgrade_task: Option<Task<()>>,
    ssh_upgrade_running: bool,
    ssh_upgrade_error: Option<String>,
    #[allow(dead_code)]
    ssh_uninstall_task: Option<Task<()>>,
    ssh_uninstall_running: bool,
    ssh_uninstall_error: Option<String>,
    #[allow(dead_code)]
    wsl_task: Option<Task<()>>,
    /// The port preflight that runs before a WSL deployment starts.
    wsl_port_check_task: Option<Task<()>>,
    wsl_error: Option<String>,
    /// The WSL deployment currently connected to the progress surface.
    ///
    /// Kept after a terminal failure so the page and dialog can still show why
    /// it stopped; a new attempt replaces it.
    wsl_provisioning: Option<WslProvisioningSnapshot>,
    /// The latest stage the deployment task published.
    wsl_provisioning_stage: Option<Arc<std::sync::Mutex<WslProvisioningStage>>>,
    wsl_provisioning_attempt: u64,
    wsl_provisioning_poll_task: Option<Task<()>>,
    wsl_keepalive: Option<crate::ssh_connection::wsl::WslKeepalive>,
    wsl_keepalive_runtime_id: Option<String>,
    wsl_watch_generation: u64,
    wsl_watch_task: Option<Task<()>>,
    #[allow(dead_code)]
    ssh_provisioning_task: Option<Task<()>>,
    #[allow(dead_code)]
    ssh_provisioning_snapshot: Option<ProvisioningSnapshot>,
    #[allow(dead_code)]
    ssh_provisioning_error: Option<String>,
    #[allow(dead_code)]
    ssh_tunnel: Option<TunnelProcess>,
    ssh_tunnel_spec: Option<TunnelSpec>,
    ssh_tunnel_generation: u64,
    #[allow(dead_code)]
    ssh_tunnel_task: Option<Task<()>>,
    /// Every runtime this desktop can drive, plus the id of the active one.
    /// Client-side state, so it stays readable while another authority is
    /// displayed — that is what makes switching non-destructive.
    runtime_registry: DesktopRuntimeRegistry,
    runtime_registry_store: Option<Arc<DesktopRuntimeRegistryStore>>,
    /// Multi-instance background connection pool keeping SSH, WSL, and
    /// direct/relay runtimes connected for instant O(1) focal switches.
    runtime_pool: RuntimeConnectionPool,
    /// L1 lightweight sidebar mirrors + debounced offline cache per remote.
    sidebar_mirrors: SidebarMirrorRegistry,
    /// In-page configuration target override for Management, Forge Hub, and
    /// Instance-Scoped Settings (decoupled from focal sidebar authority).
    config_scope: ConfigScopeState,
    /// Runtime id currently bound into Management Center and Forge Hub views.
    config_bound_runtime_id: Option<String>,
    /// Active runtime filter for the cross-instance Usage dashboard.
    usage_runtime_filter: UsageRuntimeFilter,
    /// Selected host filter chip in Global Search (`None` = all hosts).
    command_palette_host_filter: Option<String>,
    /// Cross-instance session focus queued while switching focal authority.
    pending_scoped_session_focus: Option<(String, VibexSessionId)>,
    /// Whether `pending_scoped_session_focus` should push a navigation history entry on arrival.
    pending_scoped_session_record_history: bool,
    /// Whether `pending_scoped_session_focus` should locate & scroll the session row in the sidebar on arrival.
    pending_scoped_session_locate: bool,
    /// Cross-instance new-session composer request queued while switching focal authority.
    pending_scoped_new_session_runtime: Option<String>,
    /// Optional project target paired with `pending_scoped_new_session_runtime`.
    pending_scoped_new_session_project: Option<ProjectId>,
    /// Optional sidebar folder target paired with `pending_scoped_new_session_runtime`.
    pending_scoped_new_session_folder: Option<String>,
    /// Optional sidebar session group target paired with `pending_scoped_new_session_runtime`.
    pending_scoped_new_session_group: Option<String>,
    /// Whether `pending_scoped_new_session_runtime` should also open the project picker menu on arrival.
    pending_scoped_new_project_menu: bool,
    /// Background L1 mirror pump keeping `"local"` live while a remote is focal.
    local_sidebar_pump_task: Option<Task<()>>,
    /// Active drop target (runtime id + before/after) while dragging an instance tab or grouped section.
    sidebar_runtime_drop_target: Option<SidebarRuntimeDropTarget>,
    /// Runtime id currently being dragged in the multi-instance tab strip or grouped view.
    sidebar_runtime_dragging_id: Option<String>,
    /// Active drop target while dragging a top-level sidebar navigation row.
    sidebar_top_nav_drop_target: Option<SidebarTopNavDropTarget>,
    /// Top-level sidebar navigation item currently being dragged.
    sidebar_top_nav_dragging_item: Option<SidebarTopNavItem>,
    /// Selected instance tab in `SidebarMultiInstanceLayout::Tabs` mode.
    sidebar_multi_instance_selected_tab_id: Option<String>,
    /// Last vertical scroll offset (`y <= 0`) remembered per runtime id while in
    /// `SidebarMultiInstanceLayout::Tabs` mode.
    sidebar_instance_tab_scroll_offsets: HashMap<String, Pixels>,
    /// Runtime id whose session tree was last rendered in `Tabs` mode, used to
    /// capture its outgoing scroll offset before switching to another tab.
    sidebar_last_rendered_instance_tab_id: Option<String>,
    /// Deferred post-layout vertical scroll restore `(runtime_id, saved_offset_y, seq)`
    /// for `SidebarMultiInstanceLayout::Tabs` so restoring a tall tab after a shorter
    /// tab is clamped against the incoming tab's measured height.
    pending_sidebar_instance_tab_scroll_restore: Option<(String, Pixels, u64)>,
    /// Monotonic generation counter invalidating stale deferred tab scroll restores.
    sidebar_instance_tab_scroll_restore_seq: u64,
    /// Horizontal scroll handle for the multi-instance tab strip row.
    sidebar_instance_tabs_scroll: ScrollHandle,
    /// Scroll anchor bound to the selected instance tab chip for horizontal reveal.
    sidebar_selected_instance_tab_anchor: gpui::ScrollAnchor,
    /// Defers horizontal scrolling of the selected instance tab chip to the next render.
    pending_sidebar_tab_scroll: bool,
    /// Defers a full `locate_selected_session` reveal & vertical scroll to the next render.
    pending_sidebar_locate_selected: bool,
    /// Last compatibility report per remote runtime id, captured on connect.
    runtime_compatibility: BTreeMap<String, crate::ssh_connection::compat::CompatibilityReport>,
    /// Persisted SSH profiles cached in memory to avoid disk reads on render.
    ssh_profiles: Vec<SshConnectionProfile>,
    /// Unbound SSH profiles that switched data directories and are automatically
    /// reconnecting (or awaiting retry) so they stay visible in the instance list.
    ssh_data_dir_reconnects: BTreeMap<String, SshDataDirReconnectState>,
    /// Persisted WSL profiles and the runtime labels derived from them.
    wsl_profiles: Vec<crate::ssh_connection::wsl_profile::WslConnectionProfile>,
    wsl_runtime_labels: BTreeMap<String, String>,
    runtime_manager_open: bool,
    /// Timestamp when the instance switcher popover began playing its exit
    /// animation (`motion::MENU_OUT`). Keeps the popover mounted until elapsed.
    runtime_manager_closing_since: Option<Instant>,
    /// Last measured pixel width of the sidebar instance switcher trigger box
    /// so the anchored instance list popover matches its width dynamically.
    runtime_manager_trigger_width: Option<f32>,
    /// Whether a session's capability panel is up.
    ///
    /// `Popover` keeps its child built and only paints it while this is true,
    /// so closing needs no second "still mounted" flag.
    session_capabilities_open: bool,
    /// The session whose capabilities the panel describes.
    ///
    /// Kept rather than read from the selection: the title bar can render
    /// another session's heading while a group pane holds the keyboard.
    session_capabilities_session: Option<VibexSessionId>,
    runtime_manager_stage: RuntimeManagerStage,
    /// The runtime whose detail stage is showing.
    runtime_manager_target: Option<String>,
    /// Active NSH host for the topbar runtime manager popover.
    runtime_manager_nsh: Option<crate::topbar_nsh::RuntimeManagerNshHost>,
    runtime_edit_pending: Option<String>,
    runtime_edit_advanced_expanded: bool,
    runtime_edit_name_input: Entity<InputState>,
    runtime_edit_client_input: Entity<InputState>,
    runtime_edit_config_input: Entity<InputState>,
    runtime_edit_workspaces_input: Entity<TextareaState>,
    runtime_edit_local_port_input: Entity<InputState>,
    runtime_edit_error: Option<String>,
    /// The data directory the remote runtime opens, typed or adopted from the
    /// scan. Empty means the managed `{install_root}/home`.
    runtime_edit_home_input: Entity<InputState>,
    runtime_edit_homes: Vec<crate::ssh_connection::homes::RemoteRuntimeHome>,
    runtime_edit_homes_scanning: bool,
    runtime_edit_homes_error: Option<String>,
    runtime_edit_homes_task: Option<Task<()>>,
    /// The runtime id a switch is connecting to; blocks a second switch.
    runtime_switch_pending: Option<String>,
    /// One-shot fallback to rebuild an SSH tunnel if connecting through a
    /// reused parked forward fails with an unreachable transport error.
    ssh_restore_fallback: Option<(RegisteredRuntime, SshConnectionProfile)>,
    /// A pairing link or code is being claimed; blocks a second claim while
    /// the first is still talking to the server.
    remote_pairing_pending: bool,
    remote_pairing_task: Option<Task<()>>,
    /// Why a runtime last refused to connect, keyed by runtime id. A failed
    /// boot falls back to the embedded runtime, so the panel is the only place
    /// that can still explain what happened.
    runtime_connect_errors: BTreeMap<String, String>,
    /// The embedded runtime's published name. `None` until the boot read
    /// completes, and then until a rename changes it.
    local_runtime_name: Option<String>,
    local_runtime_name_task: Option<Task<()>>,
    /// An in-flight authoritative rename (embedded or remote).
    runtime_rename_task: Option<Task<()>>,
    code_workbench: Entity<CodeWorkbench>,
    preview_fullscreen_active: bool,
    /// A full screen flip arms the docked panel's width tween, which is a sweep
    /// rather than an open or a close: the panel keeps its slot and its right
    /// edge, and its left seam travels across the workbench column. The shell
    /// render that follows the flip consumes the flag, so every other width
    /// change — a seam drag, a viewport resize — keeps snapping.
    preview_fullscreen_sweep: bool,
    /// The window hosting the editor panel while it is popped out of
    /// the workbench. `None` means the panel is hosted inline, and the two are
    /// mutually exclusive so the workbench never draws a second panel.
    preview_window: Option<AnyWindowHandle>,
    /// In-flight async window creation for a detached preview window.
    preview_window_open_task: Option<Task<()>>,
    /// The detached window the workbench is closing right now, if any.
    ///
    /// The window-closed observer runs from inside the window teardown, which
    /// the workbench starts from inside its own update when it docks the panel
    /// back — and an entity cannot be updated while it is still leased. Reading
    /// this cell tells the observer its own close apart from the user's without
    /// touching the workbench, so the hand-back is skipped entirely instead of
    /// re-entering the update that is already running.
    preview_window_closing: Rc<Cell<Option<WindowId>>>,
    /// Hands the panel back when the detached window closes for a reason the
    /// workbench did not initiate. Held only to keep the observer installed.
    _preview_window_closed_subscription: Option<Subscription>,
    /// The workbench window itself, so docking the panel back can raise it.
    window_handle: Option<AnyWindowHandle>,
    code_preview_visible: bool,
    code_files_surface_visible: bool,
    code_git_surface_visible: bool,
    code_side_chat_supported: bool,
    right_rail_mode: RightRailMode,
    /// Scope whose right-hand column is on screen, keyed the same way as
    /// `ui_state.workspace_layouts`.
    workspace_layout_owner: Option<String>,
    git_pending_commit_count: u32,
    code_right_rail: Entity<CodeRightRail>,
    management_view: Entity<ManagementCenter>,
    management_refresh_in_flight: bool,
    usage_view: Entity<UsageView>,
    usage_session_filter: Option<VibexSessionId>,
    usage_refresh_in_flight: bool,
    forge_hub_view: Entity<crate::forge_hub::ForgeHubView>,
    forge_refresh_in_flight: bool,
    /// Tracks which retained sidebar NSH pages (`management`, `usage`, `forge`)
    /// were visible on the previous shell render so leaving a page parks its
    /// off-screen reveal handles cleanly before the next visit.
    last_nsh_stage_visibility: (bool, bool, bool),
    agent_subscription_quotas: BTreeMap<String, AgentSubscriptionQuota>,
    agent_quota_loading: BTreeSet<String>,
    agent_auth_contexts: BTreeMap<String, AgentAuthContext>,
    agent_auth_contexts_loading: bool,
    composer_usage_hover_tab: ComposerUsageHoverTab,
    /// Active NSH host for the global search / command palette overlay.
    global_search_nsh: Option<crate::topbar_nsh::GlobalSearchNshHost>,
    command_palette_open: bool,
    /// The palette's raw query, mirrored from the NSH search host so the result
    /// scan can read it synchronously.
    command_palette_query: String,
    conversation_find: Entity<InputState>,
    conversation_find_open: bool,
    conversation_find_active_index: usize,
    conversation_find_query: String,
    conversation_find_active_item_id: Option<String>,
    session_search_index: BTreeMap<String, SessionSearchIndexEntry>,
    session_search_index_loading: bool,
    session_search_generation: u64,
    /// Per-authority parked workbench state (loaded timelines, scroll offsets,
    /// open views, and search index) so switching between local and remote
    /// instances restores immediately instead of blanking and refetching.
    authority_workbench_caches: HashMap<String, CachedAuthorityWorkbenchState>,
    authority_workbench_cache_lru: VecDeque<String>,
    /// On-demand SSH `-L` local port forwards opened for remote `localhost:<port>`
    /// links clicked from remote terminals, chat replies, or previews.
    remote_port_forwards: BTreeMap<(String, u16), (u16, TunnelProcess)>,
    /// Bounded local disk cache of remote workspace images rendered in Agent
    /// Markdown replies and "Viewed N images" timeline cards.
    remote_image_cache:
        Arc<std::sync::Mutex<HashMap<(String, String), RemoteWorkspaceImageCacheEntry>>>,
    remote_image_cache_revision: u64,
    remote_image_fetch_tx: mpsc::UnboundedSender<(vibex_core::WorkspaceId, String)>,
    #[allow(dead_code)]
    remote_image_fetch_task: Option<Task<()>>,
    /// Per-session debounce counter preventing keystroke-level remote draft RPC
    /// storms while still flushing cleared drafts immediately on send.
    remote_draft_sync_seq: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// Short-lived cache for remote `/` and `$` composer commands so filtering
    /// while typing does not wait on a round-trip per character.
    remote_composer_command_cache:
        HashMap<(String, String), (std::time::Instant, Vec<AgentCommandEntry>)>,
    /// Server-side `search_sessions` hits merged into `Cmd+K` across the active
    /// remote and all online pooled remote instances.
    remote_session_search_hits: Vec<SessionSearchResult>,
    remote_session_search_query: Option<String>,
    remote_session_search_task: Option<Task<()>>,
    remote_session_search_generation: u64,
    #[allow(dead_code)]
    remote_wake_watchdog_task: Option<Task<()>>,
    last_window_inactive_at: Option<std::time::Instant>,
    #[allow(dead_code)]
    ssh_askpass_task: Option<Task<()>>,
    remote_deferred_housekeeping_task: Option<Task<()>>,
    /// Results of the last scan, valid for `session_search_results_query`.
    ///
    /// The scan walks every indexed document, so it must not run in `render`:
    /// a query with few matches took over 200 ms per frame there. A keystroke
    /// schedules one scan instead, and `render` only reads this cache.
    session_search_results: Rc<Vec<SessionSearchResult>>,
    /// The query `session_search_results` was scanned for; `None` means the
    /// cache is cold and the next read has to recompute it.
    session_search_results_query: Option<String>,
    session_search_scan_generation: u64,
    session_search_scan_task: Option<Task<()>>,
    pending_session_search_jump: Option<SessionSearchTarget>,
    session_search_highlight_item_id: Option<String>,
    session_search_highlight_query: Option<String>,
    /// Which occurrence inside the active row the find bar is on, so stepping
    /// through several hits in one long message moves down the message.
    conversation_find_active_match_ordinal: usize,
    /// Row holding the match the find bar is on, waiting for its next paint to
    /// be scrolled into view. Cleared once the row has been revealed, so a
    /// later manual scroll is never yanked back to an old match.
    pending_session_search_reveal_item_id: Option<String>,
    /// Row holding the card the permission alert points at, waiting for its
    /// next paint to be scrolled into view. The alert sits above the viewport
    /// and the card can be inside a collapsed or windowed process section, so
    /// the reveal is resolved once the row has been laid out. Cleared once the
    /// row has been revealed, so a later manual scroll is never yanked back to
    /// an old card.
    pending_permission_reveal_item_id: Option<String>,
    sidebar_rename_input: Entity<InputState>,
    user_message_edit_input: Entity<TextareaState>,
    composer_queue_edit_input: Entity<TextareaState>,
    composer_goal_edit_input: Entity<TextareaState>,
    /// One composer textarea per session group pane. A pane that is not focused
    /// owns a real input instead of borrowing the focused session's, so several
    /// sessions can be driven at once.
    /// Keeps each per-session composer subscription alive.
    image_editor_text_input: Entity<TextareaState>,
    new_session_input: Entity<TextareaState>,
    /// Active deferred plugin authoring draft when the New Session home page is
    /// in Plugin Creation Mode (`None` for ordinary sessions).
    new_session_plugin_authoring: Option<PluginAuthoringDraft>,
    home_arena: Entity<crate::arena::HomeArena>,
    /// The reward effect of a won encounter, riding the composer of a session
    /// whose Agent has one unlocked.
    session_companion: Entity<crate::arena::Companion>,
    /// Mirrors `session_companion.battle().is_some()` so `render_column_page`
    /// skips `session_companion.read(cx)` on ordinary frames and keeps the
    /// 30fps companion out of `VibexWorkbench`'s `gpui-fast` dependencies.
    session_companion_battle_active: Rc<Cell<bool>>,
    /// Mirrors `session_companion`'s lane inputs and visibility so
    /// `ComposerView::render` skips reading `Entity<Companion>` on steady-state
    /// 30fps roaming frames.
    session_companion_lane_mirror: crate::arena::CompanionLaneMirror,
    /// Per-session companion slots for side chats and non-selected split panes
    /// so their roaming animations stay independent from `session_companion`.
    secondary_session_companions: BTreeMap<String, SessionCompanionSlot>,
    /// Shared orphan-texture queue drained in `VibexWorkbench::render` without
    /// reading `self.code_workbench` (which would otherwise bind every
    /// `CodeWorkbench` notify to `VibexWorkbench::own_dependencies`).
    browser_texture_orphans: crate::browser_surface::OrphanTextures,
    /// Retired preview and thumbnail `RenderImage`s waiting for
    /// `Window::drop_image` on the next frame. Kept on the workbench rather
    /// than on `SessionView` so parking or evicting a session never strands
    /// GPU sprite-atlas tiles.
    preview_texture_graveyard: Vec<Arc<RenderImage>>,
    /// Compact thumbnail cache for user messages painted inside the child
    /// Agent rail, cleared whenever child Agent context is torn down.
    child_agent_thumbnail_cache: user_message_thumbnails::UserMessageThumbnailCache,
    /// Shared read-only mirror of `code_workbench`'s latest `GitStatusSummary`
    /// so `ComposerView::render_agent_generation_status` does not read
    /// `Entity<CodeWorkbench>` into `ComposerView::own_dependencies`.
    code_git_status_snapshot: crate::code_workbench::SharedGitStatusSnapshot,
    /// Shared read-only mirror of active Side Chat tab session IDs in
    /// `code_workbench` so `VibexWorkbench::render_right_rail_activity_bar`
    /// never calls `code_workbench.read(cx)`.
    code_active_side_chat_session_ids: crate::code_workbench::SharedActiveSideChatSessionIds,
    /// Tracks pointer-down window drag state for the client-decorated title bar
    /// without creating a `window.use_state` entity observed by the workbench.
    title_bar_drag_move: Rc<Cell<bool>>,
    new_session_worktree_name_input: Entity<InputState>,
    new_session_worktree_path_input: Entity<InputState>,
    new_session_project_search: Entity<InputState>,
    new_session_base_ref_select: Entity<SelectState<Vec<NewSessionBaseRefChoice>>>,
    /// The choices currently loaded into [`Self::new_session_base_ref_select`],
    /// so the select is only rebuilt when the worktree eligibility changes.
    new_session_base_ref_choices: Vec<String>,
    /// Whether the folder menu the new-session page offers is open.
    ///
    /// The trigger is a popover button, so the page owns the open state the
    /// same way the project and location menus do.
    new_session_folder_menu_open: bool,
    new_session_project_menu_focus: FocusHandle,
    new_session_project_trigger_bounds: Option<Bounds<Pixels>>,
    workspaces: Vec<(ProjectRecord, WorkspaceRecord)>,
    sessions: Vec<AgentSession>,
    /// Delegated child sessions, keyed by session id.
    ///
    /// `sessions` is the *root* list the sidebar draws: a delegated child is
    /// deliberately absent from it so it is not repeated as a top-level row.
    /// Group panes, the tab strip and the ownership tree still need the child's
    /// metadata, and this is where that lives — a session registry entry is not
    /// a navigation entry.
    delegated_sessions: BTreeMap<String, AgentSession>,
    /// Ownership-tree nodes for every delegated descendant, keyed by child id.
    delegated_tree: BTreeMap<String, SessionTreeNode>,
    delegated_pages: BTreeMap<Option<String>, DelegatedBranchPage>,
    delegated_tree_generation: u64,
    delegated_refresh_task: Option<Task<()>>,
    /// Wakes the delegated refresh pass out of its poll interval.
    ///
    /// The interval keeps the ownership walk flat while nothing asks for it; a
    /// session snapshot the workbench cannot place is something that does ask —
    /// another client's creation is a row the sidebar does not have yet, and
    /// waiting a full interval to draw it is what that looks like.
    delegated_refresh_wake: Arc<tokio::sync::Notify>,
    delegated_refresh_offset: usize,
    delegated_roots_dirty: bool,
    delegated_reveal_target: Option<String>,
    delegated_deferred_parent: Option<String>,
    composer_delegations: BTreeMap<String, ComposerDelegationSubmission>,
    /// Complete rendered navigation order, including rows virtualized offscreen.
    sidebar_visible_session_ids: Vec<String>,
    /// Ownership-tree branches the user collapsed, mirrored into the UI state.
    ///
    /// Expansion is client navigation state: collapsing a branch changes what
    /// the sidebar shows and nothing else. It never stops a task, never removes
    /// a session from a group, and never closes an open pane. Branches start
    /// expanded so a newly delegated child is visible without the user having
    /// to go looking for it, and the collapsed set is persisted so a restart
    /// does not reopen everything the reader closed.
    delegated_collapsed_ids: BTreeSet<String>,
    /// One stable focus handle per ownership-tree row.
    ///
    /// The handle has to outlive the frame that created it: a fresh handle per
    /// paint would drop the keyboard focus the reader just put on the row.
    /// Wrapped in [`RefCell`] so read-only row builders (`SidebarSessionRun`)
    /// can materialize focus handles during prepaint without calling
    /// `Entity::update` on the workbench.
    delegated_row_focus: RefCell<BTreeMap<String, FocusHandle>>,
    /// Sessions a deletion took off the sidebar before the runtime answered.
    ///
    /// A deletion is terminal, so an id stays here until a load reconciles the
    /// optimistic removal with the authoritative list. It is the only reason a
    /// session the runtime still reports is allowed to stay invisible.
    optimistically_removed_session_ids: BTreeSet<String>,
    /// Sessions the runtime confirmed deleted in this app session.
    ///
    /// A deletion is terminal, so the row must never be rebuilt from a snapshot
    /// that was produced before the runtime committed it — a settling turn
    /// broadcast, a poll response or a registry page already in flight all
    /// carry a session the row no longer stands for. Those reads race the
    /// deletion and are routinely applied after it, so they must stay filtered
    /// for the rest of the process instead of only until the first
    /// authoritative reload. `optimistically_removed_session_ids` cannot carry
    /// that guarantee: it is dropped wholesale when a load reconciles it.
    deleted_session_ids: BTreeSet<String>,
    /// Sessions an archive took off the sidebar before the runtime answered.
    ///
    /// An archive is reversible, so an id stays here only while its mutation is
    /// in flight: once the archive settles the ordinary session list omits the
    /// row on its own, and keeping the id here would also keep the row out
    /// after the reader restores it.
    optimistically_archived_session_ids: BTreeSet<String>,
    pending_session_deletion_ids: BTreeSet<String>,
    /// Sessions with an archive mutation in flight.
    ///
    /// The row leaves the sidebar as soon as the reader asks for it; this keeps
    /// a second request from racing the first and decides whether a failure has
    /// to put the row back.
    pending_session_archive_ids: BTreeSet<String>,
    /// Sessions with a restore mutation in flight.
    pending_session_restore_ids: BTreeSet<String>,
    /// The archived-session page, loaded on demand.
    ///
    /// The archived list is the one session list that only grows, so it is not
    /// part of the ordinary overview load: the settings page asks for it when
    /// it is opened, and a successful archive or restore marks it stale.
    archived_sessions: Option<Vec<AgentSession>>,
    archived_sessions_total_count: usize,
    archived_sessions_has_more: bool,
    archived_sessions_loading: bool,
    archived_sessions_loading_more: bool,
    archived_sessions_error: Option<String>,
    archived_sessions_generation: u64,
    archive_undo_notice: Option<ArchiveUndoNotice>,
    /// Whether the next authoritative overview load should apply the
    /// auto-archive window.
    ///
    /// The pass has to run against a complete list, but a failed archive
    /// reloads the overview — consuming this flag is what keeps that reload
    /// from retrying the same session in a loop.
    auto_archive_pass_pending: bool,
    /// What the most recent automatic pass retired, and under which window.
    ///
    /// The pass runs without asking and without a receipt: it archives at
    /// launch, on the hour, and the moment the window changes. Keeping the
    /// last batch lets the Archived page say that the window moved sessions
    /// instead of leaving the reader to discover an emptied sidebar.
    auto_archive_last_pass: Option<AutoArchivePassReport>,
    optimistically_removed_project_ids: BTreeSet<String>,
    pending_project_deletion_ids: BTreeSet<String>,
    pending_worktree_rename_ids: BTreeSet<String>,
    pending_worktree_deletion_ids: BTreeSet<String>,
    optimistic_session_deletion_reconciliation_pending: bool,
    optimistic_project_deletion_reconciliation_pending: bool,
    sidebar_state: SidebarState,
    /// The inputs the legacy sidebar-folder migration last ran against.
    ///
    /// The migration is a whole-sidebar index build, and a folder that is
    /// project-scoped by design (its sessions span worktrees) reports "nothing
    /// changed" on every render — so without a memo the sidebar rebuilt those
    /// indexes once per frame. Compared on `(revision, sessions, workspaces,
    /// folders)`: every sidebar mutation bumps the projection revision, and
    /// the counts catch a list that changed without one.
    legacy_folder_reconcile_inputs: Option<(u64, usize, usize, usize)>,
    sidebar_scroll: gpui::ScrollHandle,
    selected_session_scroll_anchor: gpui::ScrollAnchor,
    sidebar_batch_mode: bool,
    sidebar_batch_runtime_id: Option<String>,
    /// Which sessions the column paints, chosen from the toolbar's filter.
    ///
    /// Presentation state, so it lives on the shell rather than in the
    /// persisted arrangement: it narrows what is on screen now and is not a
    /// statement about the sessions themselves. Several postures may be
    /// checked at once; no posture checked means every session.
    sidebar_session_filter: SidebarSessionFilters,
    sidebar_move_selected_items: BTreeSet<SidebarOrganizationItem>,
    sidebar_move_selection_anchor: Option<SidebarOrganizationItem>,
    /// The shift/ctrl multi-selection resolved for the rows of one frame.
    sidebar_selection_index: SidebarSelectionIndex,
    /// The sessions each folder's batch checkbox governs, keyed by folder id.
    ///
    /// Resolved once for the sidebar pass that paints the rows, the way
    /// [`Self::sidebar_selection_index`] is: every checkbox of one frame asks
    /// the same tree, so walking it per painted folder would make the frame
    /// cost scale with the tree times the number of folders. The map is empty
    /// outside batch mode, where no checkbox asks for it.
    sidebar_folder_batch_ids: BTreeMap<String, Vec<String>>,
    /// Per-runtime folder batch session map for non-focal runtimes when batch
    /// mode is active, preventing folder id collisions across instances.
    sidebar_folder_batch_ids_by_runtime: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    sidebar_rename_target: Option<SidebarRenameTarget>,
    sidebar_rename_runtime_id: Option<String>,
    sidebar_rename_error: Option<String>,
    project_rename_pending: bool,
    project_rename_task: Option<Task<()>>,
    sidebar_project_drag_state: Option<SidebarProjectDragState>,
    sidebar_session_drag_state: Option<SidebarSessionDragState>,
    sidebar_workspace_drag_state: Option<SidebarWorkspaceDragState>,
    sidebar_project_drop_target: Option<SidebarProjectDropTarget>,
    sidebar_session_drop_target: Option<SidebarSessionDropTarget>,
    sidebar_workspace_drop_target: Option<SidebarWorkspaceDropTarget>,
    sidebar_folder_drag_state: Option<SidebarFolderDragState>,
    sidebar_group_drag_state: Option<SidebarGroupDragState>,
    session_group_pane_drop_target: Option<SessionGroupPaneDropTarget>,
    /// Horizontal scroll state of each group pane's tab strip, keyed by pane id.
    session_group_tab_scrolls: BTreeMap<String, ScrollHandle>,
    /// The tab each pane's strip last revealed, so a repaint that changed
    /// nothing does not yank the strip back to the active tab.
    session_group_revealed_tab_ids: BTreeMap<String, String>,
    /// Where a session tab dragged inside a group pane would land.
    session_group_tab_drop_target: Option<SessionGroupTabDropTarget>,
    /// Whether a session tab dragged out of its group is hovering the sidebar.
    ///
    /// Dropping it there is the gesture that removes a session from its group,
    /// so the sidebar has to say that it will accept the drop.
    session_group_tab_removal_active: bool,
    /// Where a dragged right-rail activity button would land.
    right_rail_activity_drop_target: Option<RightRailActivityDropTarget>,
    /// Group members whose parked view is being fetched.
    session_group_view_loads: BTreeSet<String>,
    session_group_view_errors: BTreeMap<String, String>,
    session_group_available_width_rem: f32,
    /// One cached view per rendered pane, keyed by pane host and pane id.
    ///
    /// A pane that owns its element tree re-renders without rebuilding its
    /// siblings, so the frame cost of a split stops growing with the number of
    /// panes. Entries are dropped with the panes the layout no longer has.
    ///
    /// Pane ids are only unique inside one host — every group's first pane is
    /// `SESSION_GROUP_MAIN_PANE_ID` — so the host is part of the key. Keyed by
    /// pane id alone, opening a second group reused the first group's view,
    /// which kept rendering that group, or nothing once it was dissolved.
    session_group_pane_views: BTreeMap<(PaneHostKey, String), Entity<SessionGroupPaneView>>,
    /// The ad-hoc split, when one is open. Local to this desktop: it is never
    /// written to the sidebar organization and never synced. It is saved per
    /// runtime authority in `DesktopUiStateV1::session_split` and restored
    /// once that authority's sessions have loaded.
    ///
    /// It outlives the selection: selecting a session it does not hold leaves
    /// split view, and selecting one it holds brings the split back. It exists
    /// only while it has something to split — two panes, or two sessions —
    /// so merging it, or closing panes down to one, returns the plain view.
    ad_hoc_pane_layout: Option<PaneLayout>,
    /// The composer's render boundary per session, created on first use.
    ///
    /// A composer belongs to one pane, so it is keyed by the session that pane
    /// is showing. Holding the entity here keeps it alive across frames; the
    /// map is cleared with the pane views it is mounted beside.
    composer_views: BTreeMap<String, Entity<ComposerView>>,
    sidebar_organization_drop_target: Option<SidebarOrganizationDropTarget>,
    sidebar_organization_root_drop_target: Option<(
        String,
        Vec<SidebarOrganizationItem>,
        SidebarOrganizationScope,
    )>,
    sidebar_auto_archive_task: Option<Task<()>>,
    sidebar_organization_task: Option<Task<()>>,
    session_group_presentation_task: Option<Task<()>>,
    session_group_presentation_recovery_pending: bool,
    new_session_agent_drop_target: Option<NewSessionAgentDropTarget>,
    collapsed_project_restore: Option<BTreeSet<String>>,
    collapsed_project_restore_by_runtime: BTreeMap<String, BTreeSet<String>>,
    selected_session_id: Option<VibexSessionId>,
    pending_new_session: Option<PendingNewSession>,
    pending_remote_new_session_filings: Vec<PendingRemoteNewSessionFiling>,
    pending_new_session_titles: HashMap<String, String>,
    pending_initial_turn_interrupts: BTreeMap<String, watch::Sender<bool>>,
    /// Sessions whose pending initial-turn interrupt actually acquired
    /// `agent_action_pending`, so background initial-turn interrupts settling
    /// never clear another selected session's active lock.
    pending_initial_turn_interrupt_locks: BTreeSet<String>,
    /// The sidebar folder the open new-session draft was started from, when the
    /// user asked for it with a folder row's new-chat action. The session the
    /// draft creates is filed under that folder instead of the project root.
    new_session_folder_id: Option<String>,
    /// The session group the open new-session draft was started from, when the
    /// user asked for it with a group row's new-chat action. The session the
    /// draft creates joins that group. A draft is filed under a folder or a
    /// group, never both: the two setters clear each other.
    new_session_group_id: Option<String>,
    /// The split pane whose "New chat here" opened the draft: the host and the
    /// pane id. The session the draft creates is placed in that pane.
    new_session_pane_target: Option<(PaneHostKey, String)>,
    new_session_open: bool,
    /// Ephemeral right-rail and editor expansion state while the New Session
    /// home is on screen. Entering the home always resets both to `false` so
    /// only the slim right activity bar shows by default without clobbering
    /// the persisted layout of any existing session.
    new_session_right_rail_open: bool,
    new_session_preview_open: bool,
    new_session_draft_initialized: bool,
    new_session_project_menu_open: bool,
    new_session_project_menu_mounted: bool,
    new_session_project_menu_close_task: Option<Task<()>>,
    initial_new_session_panel_handled: bool,
    initial_new_session_setup_pending: bool,
    /// Whether removing the open session should land on the New Session home.
    ///
    /// Deleting or archiving the session the reader is looking at takes the
    /// timeline with it, and the frame that follows has no choice left to
    /// offer: the session is gone on purpose. The workbench opens the New
    /// Session home instead of the "create or select a session" placeholder,
    /// which is the same page the reader would reach by asking for a new
    /// session. The navigation itself needs the window, so the flag is
    /// consumed by the render pass, next to the startup setup that defers for
    /// the same reason.
    session_removal_new_session_pending: bool,
    pub(crate) onboarding: onboarding::OnboardingState,
    agent_snapshots: Vec<AgentSnapshotEntry>,
    authority_new_session_caches: HashMap<String, CachedAuthorityNewSessionState>,
    new_session_agent_id: Option<AgentId>,
    /// The Agent mark the new-session sentence was wearing, and the one it is
    /// changing to.
    ///
    /// The sentence's mark is the page's only picture of the Agent, so a switch
    /// that swapped the two pictures on one frame would read as a page that
    /// reloaded rather than as a choice being made. Instead the outgoing mark
    /// keeps its place while the incoming one arrives above it: the reader sees
    /// the old face leave and the new one settle, and both are drawn from what
    /// this records rather than from what `new_session_agent_id` already says.
    new_session_logo_swap: Option<NewSessionLogoSwap>,
    new_session_runtime_selection: Option<SessionRuntimeSelection>,
    /// Whether `new_session_runtime_selection` was resolved against a
    /// provisional profile-only catalog before `list_runtime_options` arrived.
    new_session_runtime_selection_provisional: bool,
    /// A chip tuning a new-session draft asked for, waiting for a frame that has
    /// a window to write it with.
    ///
    /// The feature toggles run from a dialog callback that borrows the window,
    /// so they cannot rewrite the composer's token themselves. Recording the
    /// choice and applying it on the next frame keeps one write path — the same
    /// one the cascade uses — instead of a second, window-free way to edit
    /// tokens.
    pending_new_session_chip_selection: Option<(AgentId, SessionRuntimeSelection)>,
    /// Which built-in tool panels this draft asks for.
    ///
    /// Empty follows whichever Agent is selected, which is what the row shows
    /// until the reader touches a switch. It is draft state, not persisted UI
    /// state: a new session always opens on the Agent's defaults.
    new_session_tools: SessionToolSettings,
    new_session_runtime_menu_open: bool,
    new_session_runtime_menu_view: ComposerRuntimeMenuView,
    new_session_runtime_menu_auth_source: Option<RuntimeAuthSource>,
    new_session_runtime_search: Entity<InputState>,
    new_session_composer_geometry: ComposerGeometry,
    /// Whether the new-session Composer fills the home page as one input.
    ///
    /// The same expansion the session Composer offers: the surface takes the
    /// page's remaining height and the textarea with it, so a first message
    /// that runs long is written in a box that keeps up. The page keeps its
    /// own flag because it is a different surface — opening a new session
    /// always starts from the compact shape.
    new_session_expanded: bool,
    new_session_workspace: NewSessionWorkspaceState,
    new_session_instance_menu_open: bool,
    pending_new_session_workspace_setup: Option<NewSessionOpenTarget>,
    pending_new_session_folder_setup: Option<String>,
    pending_new_session_group_setup: Option<String>,
    pending_new_session_open_project_menu: bool,
    new_session_workspace_needs_inferred_target: bool,
    new_session_workspace_mode_menu_open: bool,
    new_session_worktree_input_syncing: bool,
    new_session_eligibility_error: Option<String>,
    workspace_contexts: BTreeMap<String, WorkspaceContextProjection>,
    workspace_context_generation: u64,
    new_session_attachments: Vec<InlineComposerAttachment>,
    /// Why the last create-session attempt was rejected, waiting for
    /// [`Self::present_new_session_error`] to hand it to the hint layer.
    new_session_error: Option<String>,
    navigation_history: NavigationHistory,
    runtime_client_id: RuntimeClientId,
    session_generation: u64,
    /// The session view currently borrowed for rendering or mutation.
    ///
    /// `VibexWorkbench` derefs to this struct, so every `self.timeline`,
    /// `self.agent_loading`, … access below resolves to the borrowed view.
    view: SessionView,
    /// The session `view` belongs to, when it is known.
    view_session_id: Option<VibexSessionId>,
    /// One persistent, complete view per session, keyed by session id.
    ///
    /// This is the multi-view store: the selected session, every group member
    /// and every open child Agent each own an entry here, and entries stay put
    /// while another view is borrowed. Rendering a group pane swaps that pane's
    /// entry into `view` and hands it back afterwards, so no pane can lose,
    /// truncate or overwrite another pane's conversation.
    session_views: BTreeMap<String, SessionView>,
    /// Least-recently-used order for [`Self::session_views`]. Pinned views are
    /// never evicted, so a group member cannot lose its timeline while it is on
    /// screen.
    session_view_lru: VecDeque<String>,
    /// The title bar's own cached render boundary, created on first render.
    title_bar_view: Option<Entity<TitleBarView>>,
    /// The sidebar's own render boundary, created on first render. See
    /// [`SidebarView`]; `None` only before the first frame.
    sidebar_view: Option<Entity<SidebarView>>,
    /// The sidebar chrome header's own retained boundary, created on first
    /// render. See [`SidebarHeaderView`].
    sidebar_header_view: Option<Entity<SidebarHeaderView>>,
    /// The sidebar session list's own cached render boundary, created on first
    /// render. See [`SidebarListView`]; `None` only before the first frame.
    sidebar_list_view: Option<Entity<SidebarListView>>,
    /// Dedicated lightweight backdrop view painting
    /// [`SIDEBAR_SESSION_LIST_HOVER_TRACK`] behind [`SidebarListView`].
    sidebar_hover_backdrop_view: Option<Entity<SidebarHoverBackdropView>>,
    /// Last timestamp (ms) at which a rapid non-delta tool/command burst
    /// triggered a sidebar timestamp repaint for each session, throttling
    /// sub-second sidebar projection churn during tool bursts.
    sidebar_last_timestamp_repaint_ms: BTreeMap<String, i64>,
    /// True while [`ComposerBodyView`] renders the composer so the floating
    /// companion lane is omitted inline and mounted as a sibling by
    /// [`ComposerView`] instead.
    composer_skip_floating_companion: bool,
    /// The focused timeline's own render boundary, created on first render. See
    /// [`TimelineView`]; `None` only before the first frame.
    timeline_view: Option<Entity<TimelineView>>,
    /// The transcript surface of each session, created on first use.
    ///
    /// A surface renders the transcript of the session it was made for, so it is
    /// keyed by that session: one surface per pane, each painting its own
    /// conversation. A single shared surface painted whichever view happened to
    /// be borrowed at paint time into every pane; see [`TimelineSurfaceView`].
    timeline_surface_views: BTreeMap<String, Entity<TimelineSurfaceView>>,
    /// The turn preview rail of each session, created on first use. See
    /// [`TurnPreviewRailView`].
    turn_preview_rail_views: BTreeMap<String, Entity<TurnPreviewRailView>>,
    /// The child Agent rail's own render boundary, created on first render. See
    /// [`ChildAgentRailView`]; `None` only before the first frame.
    child_agent_rail_view: Option<Entity<ChildAgentRailView>>,
    /// Side-chat sessions keyed by their own session id (hidden from the main
    /// project sidebar list, addressable like delegated sessions).
    side_chat_sessions_by_id: BTreeMap<String, AgentSession>,
    /// Side-chat `side_chat_id -> (parent_session_id, Option<parent_title>)`
    /// links discovered via `@` mention discovery or remote sidebar snapshots
    /// for sessions not yet recorded in local UI state.
    discovered_side_chat_parents: BTreeMap<String, (String, Option<String>)>,
    /// Side-chat session ids advertised by the active remote authority's
    /// sidebar organization snapshot (including hosts that publish ids without
    /// a parent map). Cleared on authority switches.
    remote_side_chat_session_ids: BTreeSet<String>,
    /// Retained render boundaries for open Side Chat tabs in [`CodeWorkbench`].
    side_chat_pane_views: BTreeMap<String, Entity<SideChatPaneView>>,
    /// Floating selection toolbar controller (Copy / Quote / Translate / Side Chat).
    selection_menu: crate::selection_menu::SelectionMenuController,
    /// Deferred settle task after pointer/keyboard text selection completes.
    selection_menu_settle_task: Option<Task<()>>,
    /// Selection-level underline translations and turn-level inline translations.
    translation_state: crate::translation::ConversationTranslationState,
    /// Grace-period timer before dismissing the hovered translation popover.
    translation_leave_task: Option<Task<()>>,
    /// Dedicated retained render boundary for the floating selection toolbar
    /// and underlined-selection translation hover popover.
    selection_translation_overlay_view: Option<Entity<SelectionTranslationOverlayView>>,
    /// Cheap active flag gating `SelectionTranslationOverlayView::render` so
    /// idle frames do not read `VibexWorkbench`.
    selection_translation_overlay_active: Rc<Cell<bool>>,
    /// Markdown surfaces the render in progress has painted.
    ///
    /// A retained unit view clears this before it renders and observes what it
    /// painted afterwards, so it hears about a parse that lands after the frame
    /// that asked for it — a thought body carries its own surface id, and one
    /// derived from the row would miss it.
    timeline_painted_markdown_surfaces: BTreeSet<String>,
    /// How many Markdown surfaces this frame built.
    ///
    /// The performance probes (`perf_probe_tests`) read it: a frame's cost
    /// follows what it lays out, so this is the number that says whether a
    /// frame is paying for the screen or for something off it.
    #[cfg(test)]
    markdown_surfaces_built: usize,
    /// Unsent Composer content, one entry per session, kept outside the view
    /// cache.
    ///
    /// A stored view is evicted (or released when its session leaves a group),
    /// and a draft kept only in the textarea would be lost with it. Saving here
    /// on every edit and restoring when the session's Composer is built again is
    /// what makes switching sessions keep the text a reader typed.
    composer_drafts: ComposerDraftStore,
    /// Turn heights prepaint observed for a session, parked until that session's
    /// own view is the borrowed one.
    ///
    /// Prepaint runs after the whole element tree is built, so it cannot know
    /// which pane it is measuring for; routing the measurement by session id
    /// here is what keeps a split's panes from writing their row heights into
    /// whichever view released last. Keyed by session id, then by turn index.
    pending_timeline_turn_measurements: BTreeMap<String, PendingTimelineTurnMeasurements>,
    /// Sessions whose surface-only deferred height/scroll updates are queued
    /// for a post-draw `cx.defer` flush so `TimelineSurfaceView::render()`
    /// never mutates `timeline_scroll` inside `gpui-fast`'s `try_splice_prepaint`.
    /// The boolean indicates whether the deferred flush itself should notify
    /// the session's `TimelineSurfaceView` afterwards.
    pending_timeline_surface_flush_sessions: BTreeMap<String, bool>,
    /// Coalesces multiple prepaint height callbacks in one frame into a single
    /// post-draw `cx.defer` flush.
    timeline_surface_flush_scheduled: bool,
    /// Suppresses `cx.notify()` on `VibexWorkbench` while flushing surface-only
    /// turn measurements outside `window.draw` so shell views stay retained.
    suppress_timeline_height_workbench_notify: bool,
    /// Composer bounds prepaint measured for a session, parked until that
    /// session's own view renders again.
    ///
    /// Same routing as [`Self::pending_timeline_turn_measurements`], for the
    /// same reason: prepaint runs after the whole element tree is built, so the
    /// borrow a pane rendered under is gone and a measurement written straight
    /// into it would land in whichever view is borrowed then — every pane
    /// reporting the last pane's Composer, which is what put one pane's command
    /// menu and runtime cascade over another pane.
    pending_composer_geometries: BTreeMap<String, ComposerGeometry>,
    child_agent_timelines: BTreeMap<String, ChildAgentTimelineState>,
    /// Retained Markdown surfaces of the child Agent timelines the rail paints.
    ///
    /// Keyed by child session, then by view id. Kept here rather than in the
    /// borrowed [`SessionView`] because the rail draws another session's
    /// conversation: see [`MarkdownSurfaceOwner`].
    child_agent_markdown_states: BTreeMap<String, BTreeMap<String, MarkdownTextState>>,
    /// The stamp [`MarkdownTextState::last_painted`] is written from.
    ///
    /// One clock for every table: a surface is stamped where it is painted, and
    /// each table evicts its own oldest stamp, so the two never mix.
    markdown_surface_clock: u64,
    child_agent_expanded_delegations: BTreeSet<String>,
    child_agent_tabs: Vec<VibexSessionId>,
    child_agent_active_tab: Option<VibexSessionId>,
    child_agent_panel_active: bool,
    pub(crate) plugin_slots: crate::plugin_slots::PluginSlotManager,
    _plugin_ui_action_task: Task<()>,
    _plugin_dev_watch_task: Task<()>,
    /// The scroller state of each child Agent transcript the rail has drawn.
    ///
    /// Keyed by child session so a tab switch returns to the place that tab
    /// was left at. The rail is read-only and has no per-turn anchor table, so
    /// `MessageScroller` owns its virtualization and scroll position.
    child_agent_timeline_scrollers: BTreeMap<String, Entity<MessageScrollerState>>,
    /// The child timeline revision each scroller last laid out.
    ///
    /// A revision change with an unchanged row count is a body that grew; the
    /// rows have to be remeasured or the list keeps the height it saw first.
    child_agent_timeline_scroller_revisions: BTreeMap<String, u64>,
    child_agent_render_session: Option<VibexSessionId>,
    agent_streaming_surface_visible: Arc<AtomicBool>,
    /// The runtime option catalog, shared rather than owned.
    ///
    /// The composer clones it for every pane it renders, and it carries an
    /// option (with its labels) per Agent/auth-source/model combination. Handing
    /// out a shared handle keeps a split from deep-copying that list N times a
    /// frame.
    runtime_catalog: Option<Rc<SessionRuntimeOptionCatalog>>,
    /// Whether `runtime_catalog` is currently a provisional configured-model
    /// catalog built from profiles alone (before `AgentAccount` and route
    /// options arrive from `list_runtime_options`).
    runtime_catalog_is_provisional: bool,
    /// The cascade projections the composer renders, memoized against the
    /// catalog and selection each was derived from.
    ///
    /// Deriving one walks the whole option catalog and allocates a label for
    /// every choice, so a session group paid for the same projection once per
    /// pane. Holding the catalog handle keeps each memo exact: a replacement
    /// catalog is a different allocation, never a reused address. The list is
    /// least-recently-used and bounded by
    /// [`RUNTIME_CASCADE_PROJECTION_MEMO_LIMIT`], so a split whose panes select
    /// different runtimes keeps one projection each instead of thrashing a
    /// single slot.
    runtime_cascade_projection: Vec<(
        Rc<SessionRuntimeOptionCatalog>,
        SessionRuntimeSelection,
        Rc<RuntimeCascadeProjection>,
    )>,
    runtime_provider_profiles: Vec<ProviderProfileSummary>,
    optimistic_runtime_selections: BTreeMap<String, SessionRuntimeSelection>,
    runtime_selection_requests_in_flight: BTreeSet<String>,
    runtime_selection_initializations_in_flight: BTreeSet<String>,
    runtime_selection_uninitialized_sessions: BTreeSet<String>,
    cloned_preferred_runtime_selections: BTreeMap<String, SessionRuntimeSelection>,
    pending_clone_reveal_session: Option<(String, VibexSessionId)>,
    enabling_cloned_agents: BTreeSet<String>,
    runtime_selection_cancellations_in_flight: BTreeSet<String>,
    runtime_preference_write_fence: RuntimePreferenceWriteFence,
    remote_token_usage_in_flight: Option<VibexSessionId>,
    remote_token_usage_task: Option<Task<()>>,
    /// Sessions with a background token-usage read in flight. The read can open
    /// and migrate the database on a cold binding, so it never runs on the UI
    /// thread; this set keeps a burst of attachments from queueing duplicates.
    token_usage_reads_in_flight: BTreeSet<VibexSessionId>,
    composer_runtime_menu_open: bool,
    composer_runtime_menu_session_id: Option<VibexSessionId>,
    composer_runtime_menu_view: ComposerRuntimeMenuView,
    composer_runtime_menu_agent_id: Option<AgentId>,
    composer_runtime_menu_auth_source: Option<RuntimeAuthSource>,
    composer_runtime_search: Entity<InputState>,
    runtime_agent_row_scroll: ScrollHandle,
    runtime_agent_row_reveal_pending: bool,
    new_session_agent_tabs_scroll: ScrollHandle,
    /// Last `(selected_agent_id, index)` revealed in the new-session Agent bar.
    /// Cleared whenever the new-session home page leaves the screen, re-opens,
    /// switches Agents, or re-sorts so returning to the home page scrolls a
    /// late-positioned selected Agent into view without fighting manual scroll.
    new_session_agent_tabs_revealed: Option<(AgentId, usize)>,
    runtime_provider_scroll: ScrollHandle,
    runtime_provider_scroll_to_selection: bool,
    runtime_provider_reveal_selection: Option<SessionRuntimeSelection>,
    runtime_provider_keyboard_selection: Option<SessionRuntimeSelection>,
    runtime_provider_search_focus_pending: bool,
    /// The provider/model layer is scoped to starred models across every
    /// Agent rather than to the selected Agent's providers.
    runtime_provider_favorites_view: bool,
    /// Provider and route groups the reader folded away, keyed by
    /// `agent_id:source_id`. Missing means open, so a new group arrives
    /// expanded and a search can reveal every match without touching this set.
    runtime_provider_collapsed_groups: BTreeSet<String>,
    /// When the current popover's exit animation began. `Some` keeps the
    /// popover mounted (and inert) until the timeline elapses.
    runtime_menu_closing_since: Option<Instant>,
    /// Whether the popover was already open when the current trigger press
    /// began — a press that dismisses must not immediately reopen.
    runtime_menu_trigger_press_was_open: bool,
    runtime_authentication_menu: Option<RuntimeAuthenticationMenuState>,
    runtime_choice_menu_open: Option<String>,
    new_session_command_entry: Option<AgentCommandEntry>,
    new_session_schedule: Option<MessageSchedule>,
    new_session_rephrase: Option<ComposerRephrase>,
    /// The schedule popover currently mounted for one Composer target. The
    /// editor lives here, not in the popover's element state, so the picker's
    /// calendar and countdown inputs survive the surface's own re-renders.
    message_schedule_editor: Option<MessageScheduleEditor>,
    /// The target whose schedule popover is open, if any.
    ///
    /// The popover is controlled by this field rather than by its trigger's
    /// press: the one-line bar's "more" menu can open the very same editor for
    /// the same target, and a menu item has no trigger to press.
    message_schedule_open: Option<MessageScheduleTarget>,
    message_schedule_task: Option<Task<()>>,
    composer_queue: Vec<ComposerQueueMessage>,
    composer_queue_serial: u64,
    /// A restored queue that has not met the authoritative session list yet. Its
    /// entries stay untouched until then, so a session that simply has not
    /// loaded cannot be mistaken for one that was deleted.
    composer_queue_restore_pending: bool,
    /// Queue message ids confirmed to exist on the active remote authority.
    /// Entries absent from this set are optimistic local additions not yet
    /// confirmed on the server and are preserved across snapshot refreshes.
    composer_queue_synced_remote_message_ids: BTreeSet<u64>,
    /// Authority-scoped composer queue states parked while another authority is
    /// displayed, keyed by sidebar authority (`local` or `server:<id>`).
    parked_composer_queues: BTreeMap<String, ParkedComposerQueueState>,
    composer_queue_session_loads: BTreeSet<String>,
    /// Whether the authoritative session list has been read at least once. The
    /// restored queue waits for it before it is adopted or pruned.
    sessions_loaded: bool,
    composer_queue_manual_session_ids: BTreeSet<String>,
    composer_queue_paused_session_ids: BTreeSet<String>,
    /// Sessions temporarily paused on the remote authority solely because this
    /// client is editing one of their queued messages. Released automatically
    /// once editing finishes without overriding user-initiated pauses.
    composer_queue_edit_paused_session_ids: BTreeSet<String>,
    composer_queue_ready_after_continuation_session_ids: BTreeSet<String>,
    composer_queue_flush_scheduled: bool,
    composer_queue_interrupted_session_ids: BTreeSet<String>,
    composer_queue_steering_dispatches: BTreeMap<String, u64>,
    /// One fence per session whose handed-over message the queue is still
    /// waiting on. See [`ComposerQueueDispatchFence`].
    ///
    /// One entry per session rather than a single slot: a turn that never
    /// settles used to freeze every other session's queue with it, so a stuck
    /// child Agent stopped the reader from sending anything anywhere.
    composer_queue_dispatch_fences: BTreeMap<String, ComposerQueueDispatchFence>,
    /// Sessions whose live Agent runtime advertised native steering. The queue
    /// exposes the native steer action only for these sessions.
    native_steering_supported_session_ids: BTreeSet<String>,
    /// Sessions whose live Agent runtime explicitly reported that native
    /// steering is unsupported, so cold or in-flight probes do not falsely
    /// bypass native steering.
    native_steering_unsupported_session_ids: BTreeSet<String>,
    /// Last runtime activation generation probed for native steering, so a
    /// runtime switch re-probes once instead of on every selection event.
    native_steering_probed_generations: BTreeMap<String, i64>,
    /// Queued message ids whose native steer RPC is currently in flight, mapped
    /// to their session id so duplicate taps, concurrent steers, or background
    /// queue dispatches cannot race the same session.
    in_flight_native_steer_message_ids: BTreeMap<u64, VibexSessionId>,
    /// Session ids with an interrupt RPC currently in flight, so background
    /// steers never race two interrupts on the same session.
    in_flight_interrupt_sessions: BTreeSet<String>,
    /// Unsent user messages per session, oldest first.
    ///
    /// Usually one row, and it retires the moment the authoritative timeline
    /// carries the durable row. A refused send writes no such row, so it stays
    /// here until the reader retries or discards it — and the next send in the
    /// same session appends beside it instead of replacing it.
    optimistic_user_messages: BTreeMap<String, Vec<OptimisticUserMessage>>,
    /// Monotonic counter incremented whenever an optimistic user message's
    /// underlying submission settles on the authority.
    optimistic_settle_epoch: u64,
    /// Per-row settle epoch keyed by synthetic `OptimisticUserMessage::item_id`.
    /// Rows with an entry here already settled on the authority and are only
    /// waiting for the view to catch up — they must retire if the view has
    /// paginated past `after_sequence` or once an authoritative load that
    /// started at or after their settle epoch installs.
    settled_optimistic_item_epochs: BTreeMap<TimelineItemId, u64>,
    /// Idempotency keys of optimistic rows hydrated from authority-level
    /// pending submissions initiated by another client (e.g. mobile/TUI/IM),
    /// keyed by idempotency key to session id so terminal settlement cleans up
    /// only remote-originated projections without disturbing local retry rows.
    remote_pending_submission_keys: BTreeMap<String, VibexSessionId>,
    /// Authority-scoped optimistic user messages and pending-turn state parked
    /// while another authority is active, keyed by sidebar authority (`local`
    /// or `server:<id>`).
    parked_optimistic_submissions: BTreeMap<String, ParkedOptimisticSubmissionState>,
    startup_loading: bool,
    startup_loading_indicator_visible: bool,
    startup_loading_started_at: Instant,
    agent_action_pending: bool,
    fork_session_pending: bool,
    pending_agent_turn_session_ids: BTreeSet<String>,
    /// The authoritative session revision each locally dispatched turn was
    /// armed against, keyed by session id.
    ///
    /// The optimistic flag speaks for a dispatch, not for a turn: it may only
    /// be answered by a snapshot the authority wrote after the dispatch, which
    /// is what the revision records. Without it a snapshot read before the
    /// dispatch could be mistaken for the dispatch's own settle.
    pending_agent_turn_revisions: BTreeMap<String, PendingAgentTurnRevision>,
    /// Monotonic per-session turn dispatch generation used to fence async
    /// completion callbacks so a superseded turn or interrupt cannot clear a
    /// newer turn's optimistic pending flag or overwrite its snapshot.
    session_turn_generations: BTreeMap<String, u64>,
    /// When each session's live turn last produced anything at all.
    ///
    /// A turn is never cut for taking long, so the only thing left to watch is
    /// silence: a model or tool that has produced nothing for
    /// [`AGENT_TURN_STALL_TIMEOUT`] gets a notice above the composer that offers
    /// to stop the turn and continue it. Every live event for a session moves
    /// this clock; a turn that starts moves it too, and a turn that ends drops
    /// the entry.
    turn_stall_watches: BTreeMap<String, TurnStallWatch>,
    unread_agent_completion_session_ids: BTreeSet<String>,
    /// Unread new-message count per non-Bot project session, driving the
    /// `Projects` sidebar mode tab badge symmetrically with `BotShellState`'s
    /// `Bots` tab unread badge. Kept in lockstep with
    /// [`Self::unread_agent_completion_session_ids`].
    unread_agent_message_counts: BTreeMap<String, usize>,
    /// The highest final-answer sequence already accounted for per session.
    ///
    /// The live event stream and the polling fallback both deliver the same
    /// committed item, so a completion the reader watched end can be replayed
    /// after they switch away. Without this mark that replay raised an unread
    /// dot for a turn that was never unseen.
    ///
    /// A terminal session has no sequence of its own, so its completion clock
    /// (see [`session_completion_at_ms`]) is recorded here instead. The two
    /// never collide: a session is one transport for its whole life.
    unread_completion_watermarks: BTreeMap<String, i64>,
    /// Authority-scoped project unread marks and watermarks parked while
    /// another authority is active, keyed by sidebar authority (`local` or
    /// `server:<id>`).
    parked_unread_states: BTreeMap<String, ParkedUnreadState>,
    /// Session ids with an unresolved approval or input request, mapped to the
    /// request ids still waiting for an answer.
    ///
    /// A provider turn stays open while it waits for the user, so the session
    /// state still reads `Running` until the turn ends. The sidebar follows the
    /// requests themselves, so a session the Agent parked on the user never
    /// looks like it is still making progress.
    pending_user_request_ids: BTreeMap<String, BTreeSet<String>>,
    notification_suppressed_session_ids: BTreeSet<String>,
    /// Agent failures waiting for the next frame to reach the hint layer.
    pending_agent_failure_hints: Vec<hint_layer::Hint>,
    /// Mode normalizations the authority applied while committing a runtime
    /// selection, waiting for the next frame with a `Window` to announce them.
    pending_runtime_mode_notices: Vec<String>,
    notified_config_degradations: BTreeSet<String>,
    /// The highest timeline sequence already announced for each session.
    ///
    /// The same committed item reaches the workbench twice: once over the live
    /// event stream and once from the timeline polling fallback. The timeline
    /// dedups the second copy, but the notification path runs before that, so
    /// without this watermark a single completion raises two identical hints.
    notified_timeline_sequences: BTreeMap<String, i64>,
    auto_continue_enabled_by_default: bool,
    auto_continue_default_project_ids: BTreeSet<String>,
    auto_continue_disabled_project_ids: BTreeSet<String>,
    auto_continue_session_ids: BTreeSet<String>,
    auto_continue_paused_session_ids: BTreeSet<String>,
    /// The persisted form of [`Self::auto_continue_paused_turn_session_ids`].
    ///
    /// A stop holds back the continuation of the turn in front of the reader
    /// without suspending the preference, so it is not the same thing as
    /// `auto_continue_paused_session_ids`. It is still the reader's own
    /// decision about that turn, and a relaunch that forgot it re-judged the
    /// stopped turn as unfinished and continued it seconds later. The set is
    /// what the launch restores the turn pause from; every path that lifts the
    /// turn pause lifts this with it.
    auto_continue_stopped_session_ids: BTreeSet<String>,
    auto_continue_paused_turn_session_ids: BTreeSet<String>,
    auto_continue_handled_turns: BTreeMap<String, i64>,
    auto_continue_turn_statuses: BTreeMap<String, AutoContinueTurnStatus>,
    /// Consecutive automatic continuation failures per session, used to back
    /// off retry countdowns and circuit-break repeated identical failures.
    auto_continue_failure_states: BTreeMap<String, AutoContinueFailureState>,
    /// The revision each session's last completion probe was issued for, when,
    /// and how many attempts that revision has spent. A probe that cannot
    /// answer for a revision must be retried on a backoff rather than re-issued
    /// on every sync: the sync runs from several event paths, and without this
    /// a session whose probe never settles kept the workbench repainting for as
    /// long as it stayed on screen. The attempt count is also what lets a probe
    /// that could not judge its revision ask again by itself, because a
    /// background session has no other reader.
    auto_continue_probe_attempts: BTreeMap<String, AutoContinueProbeAttempt>,
    auto_continue_probe_tasks: BTreeMap<String, AutoContinueProbeTask>,
    auto_continue_countdowns: BTreeMap<String, AutoContinueCountdown>,
    /// The failover prompt on screen, if any.
    ///
    /// One at a time: the gateway holds one request per prompt, and a second
    /// prompt means a second concurrent request whose answer the user would have
    /// to give without seeing the first.
    failover_countdown: Option<FailoverCountdown>,
    failover_countdown_task: Option<Task<()>>,
    /// Switches already made, newest last. Each drops itself after a few
    /// seconds so the composer is not permanently occupied by history.
    failover_notices: Vec<FailoverNotice>,
    auto_continue_countdown_tasks: BTreeMap<String, Task<()>>,
    last_visibility: WorkbenchVisibility,
    boot_task: Option<Task<()>>,
    boot_generation: u64,
    event_task: Option<Task<()>>,
    agent_overview_task: Option<Task<()>>,
    /// Pacing and single-flight state for the background reads this shell
    /// issues on its own: overview passes, the delegated tree, completion
    /// probes, workspace contexts and token usage.
    remote_reads: RemoteReadState,
    agent_catalog_task: Option<Task<()>>,
    /// The one delayed retry of a failed runtime catalogue read.
    ///
    /// The read can lose a transient race with the migrations and option probes
    /// the runtime is running while the window opens. Without a retry the shell
    /// keeps the provisional catalogue — options with no effort, mode or
    /// feature — until the process restarts, which the reader sees as every
    /// Agent having lost its run options.
    agent_catalog_retry_task: Option<Task<()>>,
    /// Polls for a downloading Agent's completion while the new-session page
    /// waits on one, so the chip turns back into the Agent's brand mark even if
    /// the provider event never arrives.
    new_session_agent_download_task: Option<Task<()>>,
    /// Whether the one retry has already been scheduled for this chain of
    /// catalogue reads. It clears on success and on a fresh request, so a later
    /// failure is retried again, but one failed chain cannot loop.
    agent_catalog_retry_pending: bool,
    runtime_authentication_task: Option<Task<()>>,
    runtime_authentication_handoff_task: Option<Task<()>>,
    runtime_authentication_callback_bridge:
        Option<crate::agent_auth_bridge::LocalOAuthCallbackBridge>,
    agent_overview_generation: u64,
    agent_catalog_generation: u64,
    runtime_authentication_generation: u64,
    agent_load_task: Option<Task<()>>,
    agent_projection_task: Option<Task<()>>,
    agent_terminal_task: Option<Task<()>>,
    agent_action_task: Option<Task<()>>,
    fork_session_task: Option<Task<()>>,
    /// Sessions a batch fork still owes, in the order the sidebar lists them.
    ///
    /// A fork holds the window-wide action lock from the request until its
    /// runtime settles, so a selection of several rows cannot fork them all at
    /// once. The queue drains one row per settled fork, which keeps every fork
    /// on the same code path a single-row fork uses.
    queued_fork_session_ids: VecDeque<VibexSessionId>,
    session_search_index_task: Option<Task<()>>,
    sidebar_picker_task: Option<Task<()>>,
    new_session_eligibility_task: Option<Task<()>>,
    workspace_context_task: Option<Task<()>>,
    worktree_assistance_task: Option<Task<()>>,
    worktree_assistance_operation_id: Option<RequestId>,
    runtime_heartbeat_task: Option<Task<()>>,
    agent_poll_task: Option<Task<()>>,
    /// Keeps a retired local runtime's shutdown running.  Dropping a GPUI task
    /// handle aborts the work behind it, so each retirement parks its keeper
    /// here for the life of the process.
    retired_runtime_shutdowns: Vec<Task<()>>,
    /// Resolves once the retired local runtime released its home lock.
    runtime_shutdown_done: Option<oneshot::Receiver<()>>,
    composer_attachment_task: Option<Task<()>>,
    startup_loading_indicator_task: Option<Task<()>>,
    startup_loading_release_task: Option<Task<()>>,
    appearance_subscription: Option<Subscription>,
    window_activation_subscription: Option<Subscription>,
    quit_subscription: Option<Subscription>,
    _agent_subscriptions: Vec<Subscription>,
    bot_shell: bot_wiring::BotShellState,
}
