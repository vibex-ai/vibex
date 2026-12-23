//! "Import Project from Another Machine" (#46 Phase 2).
//!
//! Pick a paired machine and one of its projects, preview what will arrive
//! (files, Git branches, stashes, worktrees, sessions, possible secrets,
//! conflicts with the target folder), choose where it lands on this machine,
//! and pull it with progress, pause, cancel and resume. The transfer itself
//! lives in [`engine`]; this module is the dialog and its workbench entry
//! points. Closing the dialog mid-transfer pauses the import: its journal
//! stays on disk and the dialog offers to resume it next time.
//!
//! The dialog offers *Copy* (the source keeps everything) or *Move* (#46
//! Phase 3, when the source advertises `project_port.move.v1`): after a
//! verified import the source archives its unchanged sessions and hides the
//! project; the summary says which sessions moved and which changed and stay
//! active there. A moved project is listed under "Moved projects" in the
//! sidebar, where it can be shown again.

pub(crate) mod engine;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, WeakEntity, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollbarAxis,
    v_flex,
};
use vibex_backend::{BackendFacade, MutationRequest, NativeBackend};
use vibex_core::project_port::ProjectPortSetMovedRequest;
use vibex_core::workspace_snapshot::WorkspaceSnapshotManifest;
use vibex_core::{ProjectId, ProjectRecord};

use self::engine::{
    MoveSummary, PortControl, PortJournal, PortMode, PortOutcome, PortPhase, PortPreview,
    PortProgress, PortRequest, PortStop, PortTarget, TargetConflict,
};
use super::session_clone::{
    CloneTargetInstance, CloneTargetKind, EphemeralTargetLease, connect_instance_backend,
};
use super::{VibexWorkbench, format_bytes, sidebar_icon};
use crate::gpui_ext::{PinnedScrollbar as _, ScrollGutter as _};
use crate::locale;
use crate::remote_client::LOCAL_RUNTIME_ID;
use crate::spinner::Spinner;
use crate::theme;

/// How often the progress view re-reads the engine's counters.
const PROGRESS_REFRESH: Duration = Duration::from_millis(200);
/// Possible secrets listed by path before the rest are only counted.
const SECRET_PATHS_SHOWN: usize = 5;
/// Branch names listed before the rest are only counted.
const BRANCHES_SHOWN: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PortDialogPhase {
    PickSource,
    Connecting,
    PickProject,
    Preparing,
    Preview,
    Transferring,
    Paused,
    Completed,
    Error(String),
}

/// A project the source machine offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SourceProject {
    pub id: ProjectId,
    pub name: String,
    pub root: String,
}

struct SourceConnection {
    runtime_id: String,
    label: String,
    backend: BackendFacade,
    _lease: Option<Arc<EphemeralTargetLease>>,
    supports_port: bool,
    /// The source advertises `project_port.move.v1`.
    supports_move: bool,
}

/// What the workbench hands the dialog.
pub(super) struct ProjectPortDialogInit {
    pub sources: Vec<CloneTargetInstance>,
    pub target: Option<PortTarget>,
    /// The connected active runtime, reused instead of a second connection.
    pub active: Option<(String, String, BackendFacade)>,
    /// Open straight on this machine and project.
    pub preselect: Option<(String, ProjectId)>,
    /// This machine as a source names it in its "moved" marker.
    pub target_label: String,
}

pub(super) struct ProjectPortDialog {
    pub(super) sources: Vec<CloneTargetInstance>,
    target: Option<PortTarget>,
    active: Option<(String, String, BackendFacade)>,
    connection: Option<SourceConnection>,
    pub(super) projects: Vec<SourceProject>,
    pub(super) selected_project: Option<usize>,
    pub(super) include_sessions: bool,
    pub(super) mode: PortMode,
    target_label: String,
    pub(super) journals: Vec<PortJournal>,
    pub(super) journal: Option<PortJournal>,
    pub(super) preview: Option<PortPreview>,
    manifest: Option<Arc<WorkspaceSnapshotManifest>>,
    target_input: Entity<InputState>,
    pub(super) conflicts: Vec<TargetConflict>,
    pub(super) phase: PortDialogPhase,
    control: Arc<PortControl>,
    progress: Arc<Mutex<PortProgress>>,
    pub(super) progress_view: PortProgress,
    pub(super) outcome: Option<PortOutcome>,
    /// Shown above the unfinished imports, e.g. why one cannot be touched yet.
    pub(super) notice: Option<String>,
    body_scroll: ScrollHandle,
    active_task: Option<Task<()>>,
    ticker: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

fn user_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// `<home>/<source folder name>`, the default place a project lands.
pub(super) fn suggested_target(
    home: Option<&Path>,
    source_root: &str,
    project_name: &str,
) -> String {
    let name = source_root
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty() && !name.contains(':'))
        .unwrap_or(project_name);
    match home {
        Some(home) => home.join(name).to_string_lossy().into_owned(),
        None => String::new(),
    }
}

fn import_busy_message() -> String {
    locale::text(
        "This import is still restoring files in the background. Try again in a moment.",
        "此导入仍在后台恢复文件，请稍后再试。",
        "此匯入仍在背景還原檔案，請稍後再試。",
    )
    .to_string()
}

fn stop_message(stop: &PortStop) -> String {
    match stop {
        PortStop::Failed { code, .. } if code == engine::IMPORT_BUSY_CODE => import_busy_message(),
        // The message lists the running sessions' titles.
        PortStop::Failed { code, message } if code == engine::PORT_SESSION_BUSY => {
            locale::text_filled(
                "A session in this project is still working: {sessions}. Wait until it finishes, then move the project.",
                "此项目中有会话仍在运行：{sessions}。请等待其完成后再移动项目。",
                "此專案中有會話仍在執行：{sessions}。請等待其完成後再移動專案。",
                &[("sessions", message.clone())],
            )
        }
        PortStop::Failed { code, message } => format!("{code}: {message}"),
        other => other.code().to_string(),
    }
}

impl ProjectPortDialog {
    pub(super) fn new(
        init: ProjectPortDialogInit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let target_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "/path/to/project",
                "/项目目录路径",
                "/專案目錄路徑",
            ))
        });
        let sub = cx.subscribe_in(&target_input, window, |this, _, _: &InputEvent, _, cx| {
            this.refresh_conflicts(cx);
            cx.notify();
        });
        let journals = init
            .target
            .as_ref()
            .map(|target| engine::list_journals(&target.staging_root))
            .unwrap_or_default();
        let mut dialog = Self {
            sources: init.sources,
            target: init.target,
            active: init.active,
            connection: None,
            projects: Vec::new(),
            selected_project: None,
            include_sessions: true,
            mode: PortMode::Copy,
            target_label: init.target_label,
            journals,
            journal: None,
            preview: None,
            manifest: None,
            target_input,
            conflicts: Vec::new(),
            phase: PortDialogPhase::PickSource,
            control: Arc::new(PortControl::default()),
            progress: Arc::new(Mutex::new(PortProgress::default())),
            progress_view: PortProgress::default(),
            outcome: None,
            notice: None,
            body_scroll: ScrollHandle::new(),
            active_task: None,
            ticker: None,
            _subscriptions: vec![sub],
        };
        if let Some((runtime_id, project_id)) = init.preselect {
            dialog.connect(runtime_id, Some(project_id), None, window, cx);
        }
        dialog
    }

    fn source_label(&self, runtime_id: &str) -> String {
        self.sources
            .iter()
            .find(|source| source.id == runtime_id)
            .map(|source| source.label.clone())
            .or_else(|| {
                self.active
                    .as_ref()
                    .filter(|(id, _, _)| id == runtime_id)
                    .map(|(_, label, _)| label.clone())
            })
            .unwrap_or_else(|| runtime_id.to_string())
    }

    /// Connects to a source machine, then lists its projects (or, when
    /// resuming, goes straight back to where the journal stopped).
    fn connect(
        &mut self,
        runtime_id: String,
        preselect: Option<ProjectId>,
        resume: Option<PortJournal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self.source_label(&runtime_id);
        let active = self
            .active
            .as_ref()
            .filter(|(id, _, _)| *id == runtime_id)
            .map(|(_, _, backend)| backend.clone());
        let instance = self
            .sources
            .iter()
            .find(|source| source.id == runtime_id)
            .cloned();
        if active.is_none() && instance.is_none() {
            self.phase = PortDialogPhase::Error(
                locale::text(
                    "The machine this import came from is no longer paired.",
                    "此导入的来源设备已不再配对。",
                    "此匯入的來源裝置已不再配對。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        self.phase = PortDialogPhase::Connecting;
        self.connection = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let (backend, lease) = match active {
                Some(backend) => (backend, None),
                None => connect_instance_backend(instance.as_ref().expect("checked above")).await?,
            };
            let supports_port = backend.workspace().supports_project_port();
            let supports_move = supports_port && backend.workspace().supports_project_port_move();
            let projects = if supports_port {
                backend
                    .workspace()
                    .list_workspaces()
                    .await
                    .map_err(|error| format!("{}: {}", error.code, error.message))?
            } else {
                Vec::new()
            };
            Ok::<_, String>((backend, lease, supports_port, supports_move, projects))
        });
        self.active_task = Some(cx.spawn_in(
            window,
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncWindowContext| {
                let outcome = runner.await;
                let _ = entity.update_in(cx, |this, window, cx| {
                    match outcome {
                        Ok(Ok((backend, lease, supports_port, supports_move, workspaces))) => {
                            let mut projects: Vec<SourceProject> = Vec::new();
                            for summary in workspaces {
                                // A project moved away already is not offered
                                // again until it is shown on its machine.
                                if summary.project.is_temporary()
                                    || summary.project.is_moved()
                                    || projects.iter().any(|known| known.id == summary.project.id)
                                {
                                    continue;
                                }
                                projects.push(SourceProject {
                                    id: summary.project.id.clone(),
                                    name: summary.project.name.clone(),
                                    root: summary.project.root_path.clone(),
                                });
                            }
                            this.selected_project = preselect.as_ref().and_then(|id| {
                                projects.iter().position(|project| &project.id == id)
                            });
                            this.projects = projects;
                            this.connection = Some(SourceConnection {
                                runtime_id,
                                label,
                                backend,
                                _lease: lease,
                                supports_port,
                                supports_move,
                            });
                            if !supports_move {
                                this.mode = PortMode::Copy;
                            }
                            this.phase = PortDialogPhase::PickProject;
                            if let Some(journal) = resume
                                && supports_port
                            {
                                this.resume_journal(journal, window, cx);
                            }
                        }
                        Ok(Err(error)) => this.phase = PortDialogPhase::Error(error),
                        Err(error) => this.phase = PortDialogPhase::Error(error.to_string()),
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    fn port_target(&self) -> Option<PortTarget> {
        self.target.clone()
    }

    /// Starts the export on the source and stops at the preview.
    fn start_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(connection), Some(target), Some(project)) = (
            self.connection.as_ref(),
            self.port_target(),
            self.selected_project
                .and_then(|index| self.projects.get(index))
                .cloned(),
        ) else {
            return;
        };
        let source = connection.backend.clone();
        let request = PortRequest {
            source_runtime_id: connection.runtime_id.clone(),
            source_label: connection.label.clone(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            selection: Default::default(),
            include_sessions: self.include_sessions || self.mode == PortMode::Move,
            mode: self.mode,
            target_label: self.target_label.clone(),
        };
        self.control = Arc::new(PortControl::default());
        let control = self.control.clone();
        self.phase = PortDialogPhase::Preparing;
        let suggested = suggested_target(user_home().as_deref(), &project.root, &project.name);
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let (journal, preview) = engine::prepare(&source, &target, request, &control).await?;
            let manifest = engine::stored_manifest(&target, &journal.import_id)?;
            Ok::<_, PortStop>((journal, preview, manifest))
        });
        self.active_task = Some(cx.spawn_in(
            window,
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncWindowContext| {
                let outcome = runner.await;
                let _ = entity.update_in(cx, |this, window, cx| {
                    match outcome {
                        Ok(Ok((journal, preview, manifest))) => {
                            this.show_preview(journal, preview, manifest, suggested, window, cx);
                        }
                        Ok(Err(stop)) => this.phase = PortDialogPhase::Error(stop_message(&stop)),
                        Err(error) => this.phase = PortDialogPhase::Error(error.to_string()),
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    fn show_preview(
        &mut self,
        journal: PortJournal,
        preview: PortPreview,
        manifest: Option<WorkspaceSnapshotManifest>,
        suggested: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.journal = Some(journal);
        self.preview = Some(preview);
        self.manifest = manifest.map(Arc::new);
        self.target_input
            .update(cx, |input, cx| input.set_value(suggested, window, cx));
        self.phase = PortDialogPhase::Preview;
        self.refresh_conflicts(cx);
    }

    fn target_path(&self, cx: &gpui::App) -> PathBuf {
        PathBuf::from(self.target_input.read(cx).value().trim())
    }

    fn refresh_conflicts(&mut self, cx: &gpui::App) {
        let path = self.target_path(cx);
        self.conflicts = match self.manifest.as_deref() {
            Some(manifest) => engine::target_conflicts(&path, manifest),
            None => Vec::new(),
        };
    }

    pub(super) fn can_start(&self) -> bool {
        self.phase == PortDialogPhase::Preview
            && self.conflicts.is_empty()
            && self.journal.is_some()
    }

    fn confirm_and_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_conflicts(cx);
        if !self.can_start() {
            cx.notify();
            return;
        }
        let path = self.target_path(cx);
        let (Some(target), Some(journal)) = (self.port_target(), self.journal.as_mut()) else {
            return;
        };
        if let Err(stop) = engine::confirm_target(&target, journal, &path) {
            self.phase = PortDialogPhase::Error(stop_message(&stop));
            cx.notify();
            return;
        }
        self.run(window, cx);
    }

    /// Runs (or resumes) the confirmed import.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(connection), Some(target), Some(journal)) = (
            self.connection.as_ref(),
            self.port_target(),
            self.journal.clone(),
        ) else {
            return;
        };
        // A restore this import started before the dialog was last closed
        // may still be running; it finishes on its own.
        if engine::import_busy(&journal.import_id) {
            self.phase = PortDialogPhase::Error(import_busy_message());
            cx.notify();
            return;
        }
        let source = connection.backend.clone();
        self.control = Arc::new(PortControl::default());
        self.progress = Arc::new(Mutex::new(PortProgress::default()));
        self.progress_view = PortProgress::default();
        self.phase = PortDialogPhase::Transferring;
        let control = self.control.clone();
        let progress = self.progress.clone();
        let import_id = journal.import_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let result = engine::run(&source, &target, &import_id, &control, &progress).await;
            if matches!(result, Err(PortStop::Cancelled)) {
                // Reloads `job.json`: the run may have renewed the transfer.
                let _ = engine::discard(&source, &target, &journal).await;
            }
            result
        });
        self.active_task = Some(cx.spawn_in(
            window,
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncWindowContext| {
                let outcome = runner.await;
                let _ = entity.update_in(cx, |this, window, cx| {
                    this.refresh_progress();
                    this.ticker = None;
                    this.sync_journal();
                    match outcome {
                        Ok(Ok(outcome)) => {
                            this.outcome = Some(outcome);
                            this.phase = PortDialogPhase::Completed;
                        }
                        Ok(Err(PortStop::Paused)) => this.phase = PortDialogPhase::Paused,
                        Ok(Err(PortStop::Cancelled)) => window.close_dialog(cx),
                        Ok(Err(stop)) => this.phase = PortDialogPhase::Error(stop_message(&stop)),
                        Err(error) => this.phase = PortDialogPhase::Error(error.to_string()),
                    }
                    cx.notify();
                });
            },
        ));
        self.ticker = Some(cx.spawn_in(
            window,
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncWindowContext| {
                loop {
                    cx.background_executor().timer(PROGRESS_REFRESH).await;
                    let running = entity
                        .update(cx, |this, cx| {
                            this.refresh_progress();
                            cx.notify();
                            this.phase == PortDialogPhase::Transferring
                        })
                        .unwrap_or(false);
                    if !running {
                        break;
                    }
                }
            },
        ));
        cx.notify();
    }

    /// Re-reads the journal the run kept on disk (a renewed source export
    /// changes its transfer), so a later cancel releases the right one.
    fn sync_journal(&mut self) {
        let latest = match (self.port_target(), self.journal.as_ref()) {
            (Some(target), Some(journal)) => engine::load_journal(&target, &journal.import_id),
            _ => None,
        };
        if let Some(latest) = latest {
            self.journal = Some(latest);
        }
    }

    fn refresh_progress(&mut self) {
        if let Ok(progress) = self.progress.lock() {
            self.progress_view = progress.clone();
        }
    }

    /// Resumes an unfinished import from its journal: back to the preview
    /// when no target was confirmed, otherwise straight to the transfer.
    fn resume_journal(
        &mut self,
        journal: PortJournal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.port_target() else {
            return;
        };
        let confirmed = journal.target_primary.clone();
        let manifest = engine::stored_manifest(&target, &journal.import_id)
            .ok()
            .flatten();
        self.journal = Some(journal.clone());
        match (confirmed, manifest) {
            (Some(primary), manifest) => {
                self.manifest = manifest.map(Arc::new);
                self.target_input
                    .update(cx, |input, cx| input.set_value(primary, window, cx));
                self.run(window, cx);
            }
            (None, Some(manifest)) => {
                let preview = PortPreview::from_manifest(&manifest, 0);
                let suggested = suggested_target(
                    user_home().as_deref(),
                    manifest
                        .source
                        .roots
                        .first()
                        .map(|root| root.path.as_str())
                        .unwrap_or_default(),
                    &journal.request.project_name,
                );
                self.show_preview(journal, preview, Some(manifest), suggested, window, cx);
            }
            (None, None) => {
                self.discard_journal_local(&journal);
                self.phase = PortDialogPhase::PickProject;
            }
        }
        cx.notify();
    }

    fn discard_journal_local(&mut self, journal: &PortJournal) {
        if let Some(target) = self.port_target()
            && engine::discard_local(&target, &journal.import_id).is_err()
        {
            self.notice = Some(import_busy_message());
            return;
        }
        self.notice = None;
        self.journals
            .retain(|known| known.import_id != journal.import_id);
    }

    fn pause(&mut self, cx: &mut Context<Self>) {
        self.control.pause();
        cx.notify();
    }

    /// Cancels the import: a running transfer stops at its next chunk and
    /// is discarded; anything else is discarded at once.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase == PortDialogPhase::Transferring {
            self.control.cancel();
            cx.notify();
            return;
        }
        if self
            .journal
            .as_ref()
            .is_some_and(|journal| engine::import_busy(&journal.import_id))
        {
            self.phase = PortDialogPhase::Error(import_busy_message());
            cx.notify();
            return;
        }
        if let (Some(journal), Some(connection), Some(target)) = (
            self.journal.clone(),
            self.connection.as_ref(),
            self.port_target(),
        ) {
            let source = connection.backend.clone();
            gpui_tokio::Tokio::spawn(cx, async move {
                let _ = engine::discard(&source, &target, &journal).await;
            })
            .detach();
        }
        window.close_dialog(cx);
    }

    fn render_section_title(label: &'static str, cx: &Context<Self>) -> AnyElement {
        div()
            .text_xs()
            .font_medium()
            .text_color(cx.theme().foreground)
            .child(label)
            .into_any_element()
    }

    fn render_pick_source(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mut column = v_flex().w_full().gap_2().child(Self::render_section_title(
            locale::text("Source machine", "源设备", "來源裝置"),
            cx,
        ));
        if self.target.is_none() {
            return column
                .child(Alert::error(
                    "project-port-no-local-runtime",
                    locale::text(
                        "This window has no local runtime to import into.",
                        "此窗口没有可导入的本地运行时。",
                        "此視窗沒有可匯入的本機執行環境。",
                    ),
                ))
                .into_any_element();
        }
        let mut choices: Vec<(String, String)> = self
            .active
            .iter()
            .map(|(id, label, _)| (id.clone(), label.clone()))
            .collect();
        for source in &self.sources {
            if !choices.iter().any(|(id, _)| id == &source.id) {
                choices.push((source.id.clone(), source.label.clone()));
            }
        }
        if choices.is_empty() {
            column = column.child(div().text_xs().text_color(muted).child(locale::text(
                "No other machine is paired yet. Pair one in Remote access first.",
                "尚未配对其他设备。请先在远程访问中配对。",
                "尚未配對其他裝置。請先在遠端存取中配對。",
            )));
        }
        for (index, (id, label)) in choices.into_iter().enumerate() {
            column = column.child(
                Button::new(("project-port-source", index))
                    .small()
                    .secondary()
                    .w_full()
                    .justify_start()
                    .icon(sidebar_icon("icons/vibex/monitor.svg"))
                    .label(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.connect(id.clone(), None, None, window, cx);
                    })),
            );
        }
        if !self.journals.is_empty() {
            column = column.child(div().pt_2().child(Self::render_section_title(
                locale::text("Unfinished imports", "未完成的导入", "未完成的匯入"),
                cx,
            )));
            if let Some(notice) = self.notice.clone() {
                column = column.child(Alert::warning("project-port-notice", notice));
            }
            for (index, journal) in self.journals.clone().into_iter().enumerate() {
                let title = locale::text_filled(
                    "{project} from {machine}",
                    "{project}（来自 {machine}）",
                    "{project}（來自 {machine}）",
                    &[
                        ("project", journal.request.project_name.clone()),
                        ("machine", journal.request.source_label.clone()),
                    ],
                );
                let resume = journal.clone();
                let discard = journal.clone();
                column = column.child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().min_w_0().text_xs().truncate().child(title))
                        .child(
                            Button::new(("project-port-resume", index))
                                .small()
                                .primary()
                                .label(locale::text("Resume", "继续", "繼續"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    if engine::import_busy(&resume.import_id) {
                                        this.notice = Some(import_busy_message());
                                        cx.notify();
                                        return;
                                    }
                                    this.notice = None;
                                    let runtime_id = resume.request.source_runtime_id.clone();
                                    this.connect(
                                        runtime_id,
                                        None,
                                        Some(resume.clone()),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new(("project-port-discard", index))
                                .small()
                                .ghost()
                                .label(locale::text("Discard", "丢弃", "捨棄"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.discard_journal_local(&discard);
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        column.into_any_element()
    }

    fn render_pick_project(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let Some(connection) = self.connection.as_ref() else {
            return div().into_any_element();
        };
        let machine = connection.label.clone();
        if !connection.supports_port {
            return Alert::warning(
                "project-port-unsupported",
                locale::text_filled(
                    "{machine} runs an older Vibex that cannot send projects. Update it to import its projects.",
                    "{machine} 运行的 Vibex 版本较旧，无法发送项目。请先更新它。",
                    "{machine} 執行的 Vibex 版本較舊，無法傳送專案。請先更新它。",
                    &[("machine", machine)],
                ),
            )
            .into_any_element();
        }
        let mut column = v_flex()
            .w_full()
            .gap_2()
            .debug_selector(|| "project-port-projects".to_string())
            .child(Self::render_section_title(
                locale::text("Project", "项目", "專案"),
                cx,
            ));
        if self.projects.is_empty() {
            column = column.child(div().text_xs().text_color(muted).child(locale::text(
                "No projects to import on this machine.",
                "此设备上没有可导入的项目。",
                "此裝置上沒有可匯入的專案。",
            )));
        }
        for (index, project) in self.projects.iter().enumerate() {
            let selected = self.selected_project == Some(index);
            let button = Button::new(("project-port-project", index))
                .small()
                .w_full()
                .justify_start()
                .icon(sidebar_icon("icons/vibex/folder.svg"))
                .label(format!("{}  ·  {}", project.name, project.root))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.selected_project = Some(index);
                    cx.notify();
                }));
            column = column.child(if selected {
                button.primary()
            } else {
                button.ghost()
            });
        }
        let moving = self.mode == PortMode::Move;
        column
            .child(div().pt_2().child(Self::render_section_title(
                locale::text("After the import", "导入之后", "匯入之後"),
                cx,
            )))
            .child(self.render_mode_choice(connection.supports_move, &machine, cx))
            .child(
                Checkbox::new("project-port-include-sessions")
                    .checked(self.include_sessions || moving)
                    .disabled(moving)
                    .label(locale::text(
                        "Include agent sessions",
                        "包含 Agent 会话",
                        "包含 Agent 會話",
                    ))
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.include_sessions = *checked;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// Copy or move. Move is offered only by a source that can finish it.
    pub(super) fn render_mode_choice(
        &self,
        supports_move: bool,
        machine: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let choice =
            |id: &'static str, label: &'static str, mode: PortMode, cx: &mut Context<Self>| {
                let button = Button::new(id).small().label(label).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.mode = mode;
                        cx.notify();
                    },
                ));
                if self.mode == mode {
                    button.primary()
                } else {
                    button.ghost()
                }
            };
        let explanation = match (self.mode, supports_move) {
            (PortMode::Move, _) => locale::text_filled(
                "When everything has arrived, {machine} archives the project's sessions and hides the project. Its files stay on {machine}. Sessions that change in the meantime stay active there.",
                "全部到达后，{machine} 会归档该项目的会话并隐藏项目。文件仍保留在 {machine} 上。期间有变化的会话会在那里保持活动。",
                "全部到達後，{machine} 會封存該專案的會話並隱藏專案。檔案仍保留在 {machine} 上。期間有變化的會話會在那裡保持活動。",
                &[("machine", machine.to_string())],
            ),
            (PortMode::Copy, true) => locale::text_filled(
                "{machine} keeps the project and its sessions as they are.",
                "{machine} 会保留项目及其会话不变。",
                "{machine} 會保留專案及其會話不變。",
                &[("machine", machine.to_string())],
            ),
            (PortMode::Copy, false) => locale::text_filled(
                "{machine} keeps the project. Moving needs a newer Vibex on {machine}.",
                "{machine} 会保留项目。移动需要 {machine} 上较新的 Vibex。",
                "{machine} 會保留專案。移動需要 {machine} 上較新的 Vibex。",
                &[("machine", machine.to_string())],
            ),
        };
        v_flex()
            .w_full()
            .gap_1()
            .debug_selector(|| "project-port-mode".to_string())
            .child(
                h_flex()
                    .gap_2()
                    .child(choice(
                        "project-port-mode-copy",
                        locale::text("Copy", "复制", "複製"),
                        PortMode::Copy,
                        cx,
                    ))
                    .child(
                        choice(
                            "project-port-mode-move",
                            locale::text("Move", "移动", "移動"),
                            PortMode::Move,
                            cx,
                        )
                        .disabled(!supports_move),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(explanation))
            .into_any_element()
    }

    fn stat_row(
        label: &'static str,
        value: String,
        selector: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        h_flex()
            .w_full()
            .justify_between()
            .gap_3()
            .text_xs()
            .debug_selector(move || selector.to_string())
            .child(div().text_color(cx.theme().muted_foreground).child(label))
            .child(div().text_color(cx.theme().foreground).child(value))
            .into_any_element()
    }

    pub(super) fn render_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(preview) = self.preview.clone() else {
            return div().into_any_element();
        };
        let border = cx.theme().border;
        let mut branches = preview
            .branches
            .iter()
            .take(BRANCHES_SHOWN)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if preview.branches.len() > BRANCHES_SHOWN {
            branches.push_str(&format!(" +{}", preview.branches.len() - BRANCHES_SHOWN));
        }
        let worktrees = preview.roots.len().saturating_sub(1);
        let stats = v_flex()
            .w_full()
            .gap_1()
            .p_3()
            .rounded(px(8.0))
            .border_1()
            .border_color(border)
            .debug_selector(|| "project-port-preview".to_string())
            .child(Self::stat_row(
                locale::text("Files to copy", "要复制的文件", "要複製的檔案"),
                locale::text_filled(
                    "{count} files · {size}",
                    "{count} 个文件 · {size}",
                    "{count} 個檔案 · {size}",
                    &[
                        ("count", preview.file_count.to_string()),
                        ("size", format_bytes(preview.file_bytes)),
                    ],
                ),
                "project-port-preview-files",
                cx,
            ))
            .child(Self::stat_row(
                locale::text("Download size", "下载大小", "下載大小"),
                format_bytes(preview.download_bytes),
                "project-port-preview-download",
                cx,
            ))
            .child(Self::stat_row(
                locale::text("Branches", "分支", "分支"),
                format!("{} ({branches})", preview.branches.len()),
                "project-port-preview-branches",
                cx,
            ))
            .child(Self::stat_row(
                locale::text("Stashes", "贮藏", "儲藏"),
                preview.stash_count.to_string(),
                "project-port-preview-stashes",
                cx,
            ))
            .child(Self::stat_row(
                locale::text("Worktrees", "工作树", "工作樹"),
                worktrees.to_string(),
                "project-port-preview-worktrees",
                cx,
            ))
            .when(
                self.journal
                    .as_ref()
                    .is_some_and(|journal| journal.request.include_sessions),
                |stats| {
                    stats.child(Self::stat_row(
                        locale::text("Agent sessions", "Agent 会话", "Agent 會話"),
                        preview.session_count.to_string(),
                        "project-port-preview-sessions",
                        cx,
                    ))
                },
            )
            .when(
                self.journal
                    .as_ref()
                    .is_some_and(|journal| journal.request.mode == PortMode::Move),
                |stats| {
                    stats.child(Self::stat_row(
                        locale::text("After the import", "导入之后", "匯入之後"),
                        locale::text(
                            "Move: archive and hide on the source",
                            "移动：在源设备上归档并隐藏",
                            "移動：在來源裝置上封存並隱藏",
                        )
                        .to_string(),
                        "project-port-preview-mode",
                        cx,
                    ))
                },
            )
            .when(preview.exclusion_count > 0, |stats| {
                stats.child(Self::stat_row(
                    locale::text("Excluded files", "排除的文件", "排除的檔案"),
                    preview.exclusion_count.to_string(),
                    "project-port-preview-excluded",
                    cx,
                ))
            });
        let secrets = (!preview.secret_findings.is_empty()).then(|| {
            let mut paths: Vec<String> = preview
                .secret_findings
                .iter()
                .map(|finding| finding.rel_path.clone())
                .collect();
            paths.dedup();
            let shown = paths.iter().take(SECRET_PATHS_SHOWN).cloned().collect::<Vec<_>>().join(", ");
            Alert::warning(
                "project-port-secrets",
                format!(
                    "{} {shown}",
                    locale::text_filled(
                        "{count} possible secrets will be copied. Check these files before you continue:",
                        "将复制 {count} 处疑似密钥。继续前请检查这些文件：",
                        "將複製 {count} 處疑似金鑰。繼續前請檢查這些檔案：",
                        &[("count", preview.secret_findings.len().to_string())],
                    )
                ),
            )
        });
        let conflict = self.conflicts.first().map(|conflict| {
            let message = match conflict {
                TargetConflict::Invalid(_) => locale::text(
                    "Enter an absolute folder path.",
                    "请输入绝对文件夹路径。",
                    "請輸入絕對資料夾路徑。",
                ),
                TargetConflict::NotEmpty(_) | TargetConflict::NotADirectory(_) => locale::text(
                    "This folder already exists and is not empty. Choose another folder.",
                    "此文件夹已存在且不为空。请选择其他文件夹。",
                    "此資料夾已存在且不為空。請選擇其他資料夾。",
                ),
            };
            let path = match conflict {
                TargetConflict::Invalid(path)
                | TargetConflict::NotEmpty(path)
                | TargetConflict::NotADirectory(path) => path.display().to_string(),
            };
            Alert::error("project-port-conflict", format!("{message} ({path})"))
        });
        v_flex()
            .w_full()
            .gap_3()
            .child(stats)
            .when_some(secrets, |column, alert| column.child(alert))
            .child(Self::render_section_title(
                locale::text(
                    "Target folder on this machine",
                    "本机目标文件夹",
                    "本機目標資料夾",
                ),
                cx,
            ))
            .child(Input::new(&self.target_input).small())
            .when_some(conflict, |column, alert| column.child(alert))
            .into_any_element()
    }

    pub(super) fn progress_fraction(&self) -> f32 {
        let progress = &self.progress_view;
        match progress.phase {
            Some(PortPhase::Completed) => 1.0,
            Some(PortPhase::Sessions) if progress.sessions_total > 0 => {
                progress.sessions_done as f32 / progress.sessions_total as f32
            }
            Some(PortPhase::Restoring | PortPhase::Sessions | PortPhase::Finalizing) => 1.0,
            _ if progress.bytes_total > 0 => {
                (progress.bytes_done as f64 / progress.bytes_total as f64).clamp(0.0, 1.0) as f32
            }
            _ => 0.0,
        }
    }

    pub(super) fn render_progress(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let progress = self.progress_view.clone();
        let status = match progress.phase {
            Some(PortPhase::Restoring) => locale::text(
                "Restoring files and Git history…",
                "正在恢复文件与 Git 历史…",
                "正在還原檔案與 Git 歷史…",
            )
            .to_string(),
            Some(PortPhase::Finalizing) => locale::text(
                "Archiving the moved sessions on the source…",
                "正在源设备上归档已移动的会话…",
                "正在來源裝置上封存已移動的會話…",
            )
            .to_string(),
            Some(PortPhase::Sessions) => locale::text_filled(
                "Importing sessions {done} of {total}",
                "正在导入会话 {done} / {total}",
                "正在匯入會話 {done} / {total}",
                &[
                    ("done", progress.sessions_done.to_string()),
                    ("total", progress.sessions_total.to_string()),
                ],
            ),
            _ => locale::text_filled(
                "Downloading {done} of {total}",
                "正在下载 {done} / {total}",
                "正在下載 {done} / {total}",
                &[
                    ("done", format_bytes(progress.bytes_done)),
                    ("total", format_bytes(progress.bytes_total)),
                ],
            ),
        };
        let paused = self.phase == PortDialogPhase::Paused;
        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .when(!paused, |row| row.child(Spinner::new().small()))
                    .child(
                        div()
                            .debug_selector(|| "project-port-status".to_string())
                            .child(status),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(6.0))
                    .rounded(px(3.0))
                    .bg(cx.theme().muted)
                    .debug_selector(|| "project-port-progress-track".to_string())
                    .child(
                        div()
                            .h_full()
                            .w(relative(self.progress_fraction()))
                            .rounded(px(3.0))
                            .bg(cx.theme().primary)
                            .debug_selector(|| "project-port-progress-fill".to_string()),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(if paused {
                locale::text(
                    "Paused. You can resume later, even after restarting Vibex.",
                    "已暂停。稍后可继续，重启 Vibex 后也可以。",
                    "已暫停。稍後可繼續，重新啟動 Vibex 後也可以。",
                )
            } else {
                locale::text(
                    "Closing this dialog pauses the import.",
                    "关闭此对话框会暂停导入。",
                    "關閉此對話框會暫停匯入。",
                )
            }))
            .into_any_element()
    }

    pub(super) fn render_completed(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(outcome) = self.outcome.clone() else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let primary = outcome
            .layout
            .roots
            .iter()
            .find(|root| root.kind == vibex_core::workspace_snapshot::SnapshotRootKind::Primary)
            .map(|root| root.target_path.clone())
            .unwrap_or_default();
        let mut column = v_flex()
            .w_full()
            .gap_2()
            .debug_selector(|| "project-port-completed".to_string())
            .child(div().text_sm().font_medium().child(locale::text_filled(
                "Project imported to {path}",
                "项目已导入到 {path}",
                "專案已匯入到 {path}",
                &[("path", primary)],
            )));
        for root in
            outcome.layout.roots.iter().filter(|root| {
                root.kind != vibex_core::workspace_snapshot::SnapshotRootKind::Primary
            })
        {
            column = column.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{} → {}", root.source_path, root.target_path)),
            );
        }
        if outcome.sessions_imported > 0 {
            column = column.child(div().text_xs().child(locale::text_filled(
                "{count} sessions imported",
                "已导入 {count} 个会话",
                "已匯入 {count} 個會話",
                &[("count", outcome.sessions_imported.to_string())],
            )));
        }
        if outcome.sessions_failed > 0 {
            column = column.child(Alert::warning(
                "project-port-sessions-failed",
                locale::text_filled(
                    "{count} sessions could not be imported",
                    "{count} 个会话未能导入",
                    "{count} 個會話未能匯入",
                    &[("count", outcome.sessions_failed.to_string())],
                ),
            ));
        }
        if !outcome.layout.verified {
            column = column.child(Alert::warning(
                "project-port-unverified",
                locale::text(
                    "Some restored files differ from the source. Review the project before you use it.",
                    "部分恢复的文件与源不一致。使用前请检查项目。",
                    "部分還原的檔案與來源不一致。使用前請檢查專案。",
                ),
            ));
        }
        if !outcome.layout.skipped_symlinks.is_empty() {
            column = column.child(div().text_xs().text_color(muted).child(locale::text_filled(
                "Symlinks skipped: {count}",
                "已跳过的符号链接：{count}",
                "已略過的符號連結：{count}",
                &[("count", outcome.layout.skipped_symlinks.len().to_string())],
            )));
        }
        if let Some(moved) = outcome.moved.as_ref() {
            let machine = self
                .journal
                .as_ref()
                .map(|journal| journal.request.source_label.clone())
                .unwrap_or_default();
            column = column.child(Self::render_move_summary(moved, &machine, cx));
        }
        column.into_any_element()
    }

    /// What the move did on the source: sessions archived there, sessions
    /// that changed after the export and stay active, and whether the
    /// project is hidden there now.
    pub(super) fn render_move_summary(
        moved: &MoveSummary,
        machine: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let titles = |titles: &[String]| titles.join(", ");
        let mut column = v_flex()
            .w_full()
            .gap_2()
            .pt_1()
            .debug_selector(|| "project-port-move-summary".to_string());
        if moved.blocked.is_some() {
            return column
                .child(Alert::warning(
                    "project-port-move-blocked",
                    locale::text_filled(
                        "The restored files did not verify, so nothing was archived or hidden on {machine}.",
                        "恢复的文件未通过校验，因此 {machine} 上没有归档或隐藏任何内容。",
                        "還原的檔案未通過驗證，因此 {machine} 上沒有封存或隱藏任何內容。",
                        &[("machine", machine.to_string())],
                    ),
                ))
                .into_any_element();
        }
        if !moved.archived.is_empty() {
            column = column.child(
                div()
                    .text_xs()
                    .debug_selector(|| "project-port-move-archived".to_string())
                    .child(locale::text_filled(
                        "{count} sessions archived on {machine}",
                        "已在 {machine} 上归档 {count} 个会话",
                        "已在 {machine} 上封存 {count} 個會話",
                        &[
                            ("count", moved.archived.len().to_string()),
                            ("machine", machine.to_string()),
                        ],
                    )),
            );
        }
        if !moved.changed.is_empty() {
            column = column.child(Alert::warning(
                "project-port-move-changed",
                locale::text_filled(
                    "{count} sessions changed on {machine} after they were copied and stay active there: {sessions}. Their copies here are from before the change.",
                    "{count} 个会话在复制后于 {machine} 上有变化，将在那里保持活动：{sessions}。此处的副本是变化之前的版本。",
                    "{count} 個會話在複製後於 {machine} 上有變化，將在那裡保持活動：{sessions}。此處的副本是變化之前的版本。",
                    &[
                        ("count", moved.changed.len().to_string()),
                        ("machine", machine.to_string()),
                        ("sessions", titles(&moved.changed)),
                    ],
                ),
            ));
        }
        if !moved.not_moved.is_empty() {
            column = column.child(Alert::warning(
                "project-port-move-not-moved",
                locale::text_filled(
                    "{count} sessions were not moved and stay active on {machine}: {sessions}",
                    "{count} 个会话未移动，将在 {machine} 上保持活动：{sessions}",
                    "{count} 個會話未移動，將在 {machine} 上保持活動：{sessions}",
                    &[
                        ("count", moved.not_moved.len().to_string()),
                        ("machine", machine.to_string()),
                        ("sessions", titles(&moved.not_moved)),
                    ],
                ),
            ));
        }
        column = column.child(div().text_xs().text_color(muted).child(if moved.marked {
            locale::text_filled(
                "The project is hidden on {machine}. Its files are still there; show it again from Moved projects in the sidebar.",
                "该项目已在 {machine} 上隐藏。文件仍在那里；可在侧栏的“已移动的项目”中重新显示。",
                "該專案已在 {machine} 上隱藏。檔案仍在那裡；可在側欄的「已移動的專案」中重新顯示。",
                &[("machine", machine.to_string())],
            )
        } else {
            locale::text_filled(
                "The project stays visible on {machine} because some of its sessions are still active there.",
                "由于部分会话仍在 {machine} 上活动，该项目在那里保持可见。",
                "由於部分會話仍在 {machine} 上活動，該專案在那裡保持可見。",
                &[("machine", machine.to_string())],
            )
        }));
        column.into_any_element()
    }

    fn render_footer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let close = || {
            Button::new("project-port-close")
                .small()
                .ghost()
                .label(locale::text("Close", "关闭", "關閉"))
                .on_click(|_, window, cx| window.close_dialog(cx))
        };
        let cancel = |cx: &mut Context<Self>| {
            Button::new("project-port-cancel")
                .small()
                .ghost()
                .label(locale::text("Cancel", "取消", "取消"))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.cancel(window, cx)))
        };
        let row = h_flex().w_full().justify_end().gap_2();
        match &self.phase {
            PortDialogPhase::PickSource | PortDialogPhase::Connecting => row.child(close()),
            PortDialogPhase::PickProject => row
                .child(
                    Button::new("project-port-back")
                        .small()
                        .ghost()
                        .label(locale::text("Back", "返回", "返回"))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.phase = PortDialogPhase::PickSource;
                            this.connection = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("project-port-preview")
                        .small()
                        .primary()
                        .disabled(
                            self.selected_project.is_none()
                                || !self
                                    .connection
                                    .as_ref()
                                    .is_some_and(|connection| connection.supports_port),
                        )
                        .label(locale::text("Preview", "预览", "預覽"))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.start_preview(window, cx)
                        })),
                ),
            PortDialogPhase::Preparing => row.child(cancel(cx)),
            PortDialogPhase::Preview => row.child(cancel(cx)).child(
                Button::new("project-port-start")
                    .small()
                    .primary()
                    .disabled(!self.can_start())
                    .label(locale::text("Start Import", "开始导入", "開始匯入"))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.confirm_and_run(window, cx)
                    })),
            ),
            PortDialogPhase::Transferring => row.child(cancel(cx)).child(
                Button::new("project-port-pause")
                    .small()
                    .secondary()
                    .label(locale::text("Pause", "暂停", "暫停"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pause(cx))),
            ),
            PortDialogPhase::Paused => row.child(cancel(cx)).child(
                Button::new("project-port-resume-now")
                    .small()
                    .primary()
                    .label(locale::text("Resume", "继续", "繼續"))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.run(window, cx))),
            ),
            PortDialogPhase::Completed => row.child(close()),
            PortDialogPhase::Error(_) => {
                let retry = self
                    .journal
                    .as_ref()
                    .is_some_and(|journal| journal.target_primary.is_some())
                    && self.connection.is_some();
                row.child(close()).when(retry, |row| {
                    row.child(
                        Button::new("project-port-retry")
                            .small()
                            .primary()
                            .label(locale::text("Retry", "重试", "重試"))
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.run(window, cx)
                                }),
                            ),
                    )
                })
            }
        }
        .into_any_element()
    }

    fn render_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let waiting = |label: String| {
            h_flex()
                .w_full()
                .justify_center()
                .items_center()
                .gap_2()
                .py_6()
                .text_sm()
                .text_color(muted)
                .child(Spinner::new().small())
                .child(label)
                .into_any_element()
        };
        let machine = self
            .connection
            .as_ref()
            .map(|connection| connection.label.clone())
            .unwrap_or_default();
        match self.phase.clone() {
            PortDialogPhase::PickSource => self.render_pick_source(cx),
            PortDialogPhase::Connecting => waiting(locale::text_filled(
                "Connecting to {machine}…",
                "正在连接 {machine}…",
                "正在連線 {machine}…",
                &[("machine", machine)],
            )),
            PortDialogPhase::PickProject => self.render_pick_project(cx),
            PortDialogPhase::Preparing => waiting(locale::text_filled(
                "Packing the project on {machine}…",
                "正在 {machine} 上打包项目…",
                "正在 {machine} 上打包專案…",
                &[("machine", machine)],
            )),
            PortDialogPhase::Preview => self.render_preview(cx),
            PortDialogPhase::Transferring | PortDialogPhase::Paused => self.render_progress(cx),
            PortDialogPhase::Completed => self.render_completed(cx),
            PortDialogPhase::Error(message) => Alert::error("project-port-error", message)
                .title(locale::text("Import failed", "导入失败", "匯入失敗"))
                .into_any_element(),
        }
    }
}

impl Drop for ProjectPortDialog {
    /// The dialog's tasks are dropped with it, which stops a transfer where
    /// it is; recording that as a pause keeps the intent explicit for any
    /// step still holding the control (a restore runs on to completion).
    fn drop(&mut self) {
        self.control.pause();
    }
}

impl gpui::Render for ProjectPortDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.render_body(cx);
        let footer = self.render_footer(cx);
        v_flex()
            .size_full()
            .min_h_0()
            .gap_3()
            .child(
                div()
                    .id("project-port-dialog-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.body_scroll)
                    .scroll_gutter()
                    .child(v_flex().w_full().gap_3().pb_2().child(body))
                    .pinned_scrollbar(&self.body_scroll, ScrollbarAxis::Vertical),
            )
            .child(footer)
    }
}

impl VibexWorkbench {
    /// Paired machines a project can be imported from: every registered
    /// remote runtime, the active one included.
    fn project_port_sources(&mut self) -> Vec<CloneTargetInstance> {
        let remotes = self.runtime_registry.runtimes.clone();
        remotes
            .into_iter()
            .map(|remote| {
                let ssh_profile = self.ssh_profile_for_runtime(&remote.id);
                let reuse_active_tunnel = ssh_profile
                    .as_ref()
                    .is_some_and(|profile| self.ssh_tunnel_reaches_profile(profile));
                CloneTargetInstance {
                    id: remote.id.clone(),
                    label: remote.display_label(),
                    authority_key: super::remote_authority_key(&remote.credential),
                    kind: CloneTargetKind::Remote {
                        registered: Box::new(remote),
                        ssh_profile: ssh_profile.map(Box::new),
                        reuse_active_tunnel,
                    },
                }
            })
            .collect()
    }

    /// Whether "Import Project from Another Machine" has anything to offer.
    pub(super) fn has_project_port_sources(&self) -> bool {
        self.runtime.is_some() && !self.runtime_registry.runtimes.is_empty()
    }

    /// Whether the active runtime is a paired machine that can send its
    /// projects here.
    pub(super) fn can_port_active_project_here(&self) -> bool {
        self.runtime.is_some()
            && self.runtime_registry.active_runtime_id() != LOCAL_RUNTIME_ID
            && self
                .backend
                .as_ref()
                .is_some_and(|backend| backend.workspace().supports_project_port())
    }

    pub(super) fn open_project_port_dialog(
        &mut self,
        preselect: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let target = self.runtime.clone().map(|runtime| PortTarget {
            staging_root: engine::staging_root(&runtime.config().home_dir),
            backend: Arc::new(NativeBackend::new(runtime)).facade(),
        });
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        let active = (active_id != LOCAL_RUNTIME_ID)
            .then(|| {
                self.backend.clone().map(|backend| {
                    (
                        active_id.clone(),
                        self.runtime_display_label(&active_id),
                        backend,
                    )
                })
            })
            .flatten();
        let init = ProjectPortDialogInit {
            sources: self.project_port_sources(),
            target,
            preselect: preselect
                .filter(|_| active.is_some())
                .map(|id| (active_id, id)),
            active,
            target_label: self.local_runtime_label(),
        };
        let view = cx.new(|cx| ProjectPortDialog::new(init, window, cx));
        let title = locale::text(
            "Import Project from Another Machine",
            "从其他设备导入项目",
            "從其他裝置匯入專案",
        )
        .to_string();
        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) - 32.0).clamp(360.0, 600.0);
        let height = (f32::from(viewport.height) - 32.0).clamp(260.0, 600.0);
        window.open_dialog(cx, move |dialog, _, cx| {
            let is_dark = cx.theme().is_dark();
            let content = view.clone();
            let closing = view.downgrade();
            dialog
                .on_close(move |_, _, cx| {
                    // Closing mid-transfer pauses the import.
                    let _ = closing.update(cx, |dialog, _| dialog.control.pause());
                })
                .title(title.clone())
                .w(px(width))
                .max_w(px(width))
                .h(px(height))
                .rounded(px(14.0))
                .bg(theme::semantic_color("popover", is_dark))
                .text_color(theme::semantic_color("popover-foreground", is_dark))
                .overlay(true)
                .content(move |content_el, _, _| {
                    content_el
                        .min_h_0()
                        .overflow_hidden()
                        .pt(px(4.0))
                        .child(content.clone())
                })
        });
        cx.notify();
    }

    /// Projects of the live runtime a Project Port moved to another machine,
    /// hidden from the default sidebar. One entry per project.
    pub(super) fn moved_projects(&self) -> Vec<ProjectRecord> {
        let mut projects: Vec<ProjectRecord> = Vec::new();
        for (project, workspace) in &self.workspaces {
            if project.is_moved()
                && !self.is_bot_home_workspace_record(workspace)
                && !projects.iter().any(|known| known.id == project.id)
            {
                projects.push(project.clone());
            }
        }
        projects
    }

    /// The muted "Moved projects" row under the live runtime's projects, or
    /// nothing when no project moved away.
    pub(super) fn render_moved_projects_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.moved_projects().len();
        if count == 0 {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        Some(
            h_flex()
                .id("sidebar-moved-projects")
                .debug_selector(|| "sidebar-moved-projects".to_string())
                .w_full()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded(px(6.0))
                .cursor_pointer()
                .text_xs()
                .text_color(muted.opacity(0.85))
                .hover(|style| style.bg(cx.theme().sidebar_accent.opacity(0.35)))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_moved_projects_dialog(window, cx);
                }))
                .child(sidebar_icon("icons/vibex/package.svg").small())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(locale::text_filled(
                            "Moved projects ({count})",
                            "已移动的项目（{count}）",
                            "已移動的專案（{count}）",
                            &[("count", count.to_string())],
                        )),
                )
                .into_any_element(),
        )
    }

    /// Lists the moved projects with where they went, each with a button
    /// that shows it in the sidebar again (clears its "moved" marker on the
    /// runtime that owns it).
    pub(super) fn open_moved_projects_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let projects = self.moved_projects();
        if projects.is_empty() {
            return;
        }
        let workbench = cx.weak_entity();
        let title = locale::text("Moved projects", "已移动的项目", "已移動的專案").to_string();
        window.open_dialog(cx, move |dialog, _, cx| {
            let is_dark = cx.theme().is_dark();
            let muted = cx.theme().muted_foreground;
            let mut list = v_flex()
                .w_full()
                .gap_2()
                .debug_selector(|| "moved-projects-dialog".to_string())
                .child(div().text_xs().text_color(muted).child(locale::text(
                    "These projects were moved to another machine. Their files are still here. Showing one again puts it back in the sidebar; its archived sessions stay archived.",
                    "这些项目已移动到其他设备，文件仍在此处。重新显示后会回到侧栏；已归档的会话保持归档。",
                    "這些專案已移動到其他裝置，檔案仍在此處。重新顯示後會回到側欄；已封存的會話保持封存。",
                )));
            for (index, project) in projects.iter().enumerate() {
                let marker = project.moved.clone();
                let detail = marker
                    .map(|marker| {
                        locale::text_filled(
                            "Moved to {machine} on {date}",
                            "已于 {date} 移动到 {machine}",
                            "已於 {date} 移動到 {machine}",
                            &[
                                ("machine", marker.target_label),
                                ("date", moved_at_label(marker.moved_at_ms)),
                            ],
                        )
                    })
                    .unwrap_or_default();
                let project_id = project.id.clone();
                let workbench = workbench.clone();
                list = list.child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().truncate().child(project.name.clone()))
                                .child(div().text_xs().text_color(muted).truncate().child(detail)),
                        )
                        .child(
                            Button::new(("moved-project-show", index))
                                .small()
                                .secondary()
                                .label(locale::text("Show again", "重新显示", "重新顯示"))
                                .on_click(move |_, window, cx| {
                                    let _ = workbench.update(cx, |this, cx| {
                                        this.show_moved_project(project_id.clone(), cx);
                                    });
                                    window.close_dialog(cx);
                                }),
                        ),
                );
            }
            dialog
                .title(title.clone())
                .w(px(440.0))
                .rounded(px(14.0))
                .bg(theme::semantic_color("popover", is_dark))
                .text_color(theme::semantic_color("popover-foreground", is_dark))
                .overlay(true)
                .child(list)
        });
        cx.notify();
    }

    /// Clears the project's "moved" marker on the runtime that owns it and
    /// shows the project in the sidebar again.
    pub(super) fn show_moved_project(&mut self, project_id: ProjectId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .workspace()
                .project_port_set_moved(MutationRequest::new(ProjectPortSetMovedRequest {
                    project_id,
                    moved_to: None,
                }))
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    match outcome {
                        Ok(Ok(updated)) => this.apply_project_record(updated),
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => this.agent_error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Replaces the live runtime's copy of a project with `updated`.
    pub(super) fn apply_project_record(&mut self, updated: ProjectRecord) {
        let mut changed = false;
        for (project, _) in &mut self.workspaces {
            if project.id == updated.id && *project != updated {
                *project = updated.clone();
                changed = true;
            }
        }
        if changed {
            self.invalidate_sidebar_projection_cache();
            self.publish_sidebar_invalidation();
        }
    }
}

/// A move time as the user's local date and time.
fn moved_at_label(moved_at_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(moved_at_ms)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
