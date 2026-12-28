use super::*;

/// Cohesive form state for editing a registered remote runtime profile inside
/// the topbar runtime manager detail view.
pub(in crate::app) struct RuntimeEditState {
    pub(in crate::app) pending: Option<String>,
    pub(in crate::app) advanced_expanded: bool,
    pub(in crate::app) name_input: Entity<InputState>,
    pub(in crate::app) client_input: Entity<InputState>,
    pub(in crate::app) config_input: Entity<InputState>,
    pub(in crate::app) workspaces_input: Entity<TextareaState>,
    pub(in crate::app) local_port_input: Entity<InputState>,
    pub(in crate::app) error: Option<String>,
    /// The data directory the remote runtime opens, typed or adopted from the
    /// scan. Empty means the managed `{install_root}/home`.
    pub(in crate::app) home_input: Entity<InputState>,
    pub(in crate::app) homes: Vec<crate::ssh_connection::homes::RemoteRuntimeHome>,
    pub(in crate::app) homes_scanning: bool,
    pub(in crate::app) homes_error: Option<String>,
    pub(in crate::app) homes_task: Option<Task<()>>,
}

/// Live phone preview panel handles and streaming state (windowed or embedded
/// inside the right rail).
#[derive(Default)]
pub(in crate::app) struct PhonePanelState {
    /// The live phone preview window, when one is on screen. A panel owns the
    /// only reason to stream, so this handle is also the stream's lifetime.
    pub(in crate::app) window: Option<AnyWindowHandle>,
    /// In-flight async window creation for the phone preview panel.
    pub(in crate::app) open_task: Option<Task<()>>,
    /// Embedded phone live preview surface hosted inside the right rail.
    pub(in crate::app) embedded: Option<Entity<crate::phone_surface::PhoneSurface>>,
    /// Device id currently streamed by `embedded`, so hiding or switching
    /// sessions can cleanly stop the stream even without a `Context`.
    pub(in crate::app) embedded_device_id: Option<String>,
    /// Whether the right rail is currently showing the embedded phone preview.
    pub(in crate::app) active: bool,
    pub(in crate::app) device_id: Option<String>,
    pub(in crate::app) open_mode: Option<ComputerPanelMode>,
}

/// Background state for managed Agent CLI update checks, actions, and remote
/// update settings synchronization.
#[derive(Default)]
pub(in crate::app) struct AgentUpdateUiState {
    pub(in crate::app) snapshot: AgentUpdateSummarySnapshot,
    pub(in crate::app) status_task: Option<Task<()>>,
    pub(in crate::app) action_task: Option<Task<()>>,
    pub(in crate::app) remote_settings: Option<vibex_core::AgentUpdateSettings>,
    pub(in crate::app) remote_sync_task: Option<Task<()>>,
    pub(in crate::app) last_handled_notice_seq: u64,
}

/// Live elicitation form ownership and drafts across all sessions.
#[derive(Default)]
pub(in crate::app) struct ElicitationFormState {
    /// The session whose Agent raised each elicitation request, keyed by
    /// request id.
    pub(in crate::app) form_sessions: BTreeMap<String, VibexSessionId>,
    /// Live text fields of the elicitation forms, keyed by
    /// [`VibexWorkbench::elicitation_input_key`].
    pub(in crate::app) inputs: BTreeMap<String, Entity<InputState>>,
    pub(in crate::app) drafts: BTreeMap<String, ElicitationFormDraft>,
}

/// In-flight SSH remote server upgrade and uninstall tasks and diagnostics.
#[derive(Default)]
pub(in crate::app) struct SshMaintenanceState {
    #[allow(dead_code)]
    pub(in crate::app) upgrade_task: Option<Task<()>>,
    pub(in crate::app) upgrade_running: bool,
    pub(in crate::app) upgrade_error: Option<String>,
    #[allow(dead_code)]
    pub(in crate::app) uninstall_task: Option<Task<()>>,
    pub(in crate::app) uninstall_running: bool,
    pub(in crate::app) uninstall_error: Option<String>,
}

/// Per-session `/` and `@` composer suggestion popup state.
pub(in crate::app) struct ComposerSuggestionState {
    pub(in crate::app) entries: Vec<AgentCommandEntry>,
    /// Reusable Prompts offered by the `/` popup's quick-phrase tab.
    pub(in crate::app) phrases: Vec<AgentCommandEntry>,
    /// Collaborators offered by the `@` popup's delegation tab.
    pub(in crate::app) delegations: Vec<AgentCommandEntry>,
    /// Conversations offered by the `@` popup's conversation tab.
    pub(in crate::app) sessions: Vec<AgentCommandEntry>,
    pub(in crate::app) tab: ComposerSuggestionTab,
    pub(in crate::app) selection: ComposerSuggestionSelection,
    /// Which half of the selected delegation row owns Enter.
    pub(in crate::app) delegation_action: ComposerDelegationAction,
    /// Scrolls the popup's rows so a keyboard selection past the viewport stays
    /// visible.
    pub(in crate::app) scroll: ScrollHandle,
    pub(in crate::app) context: Option<ComposerSuggestionContext>,
    pub(in crate::app) loading: bool,
    pub(in crate::app) request_serial: u64,
    pub(in crate::app) task: Option<Task<()>>,
}

impl Default for ComposerSuggestionState {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            phrases: Vec::new(),
            delegations: Vec::new(),
            sessions: Vec::new(),
            tab: ComposerSuggestionTab::default(),
            selection: ComposerSuggestionSelection::default(),
            delegation_action: ComposerDelegationAction::default(),
            scroll: ScrollHandle::new(),
            context: None,
            loading: false,
            request_serial: 0,
            task: None,
        }
    }
}

/// Per-session "scroll to bottom" floating control mount/transition state.
#[derive(Default)]
pub(in crate::app) struct TimelineBottomControlState {
    pub(in crate::app) visible: bool,
    pub(in crate::app) mounted: bool,
    pub(in crate::app) close_task: Option<Task<()>>,
}

/// Per-session folding and windowing caches for long settled timeline bodies.
#[derive(Default)]
pub(in crate::app) struct TimelineBodyFoldState {
    /// Rows whose settled body the reader asked to see whole.
    pub(in crate::app) reveal: BTreeMap<String, bool>,
    /// Where a visible settled body is cut for the folded shape, by revision.
    pub(in crate::app) folds: BTreeMap<String, (i64, TimelineBodyFold)>,
    /// Where each windowed body's chunks are and how tall the window found
    /// them, by row revision.
    pub(in crate::app) windows: BTreeMap<String, (i64, Rc<TimelineBodyWindow>)>,
}

/// Per-session Composer goal editor and plan disclosure state.
#[derive(Default)]
pub(in crate::app) struct ComposerPlanState {
    pub(in crate::app) goal_editing: bool,
    pub(in crate::app) expanded: Option<ComposerPlanIdentity>,
    pub(in crate::app) dismissed: BTreeSet<ComposerPlanIdentity>,
}
