use std::collections::{HashMap, VecDeque};
#[cfg(target_os = "linux")]
use std::ffi::OsStr;
use std::fmt;
use std::io::Read;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, PtySystem, native_pty_system};
use serde::Serialize;
use vibex_core::{
    TerminalCreateRequest, TerminalId, TerminalOutputChunk, TerminalResizeRequest, TerminalSession,
    TerminalSnapshot, TerminalStatus, TerminalSwitchShellRequest, TerminalWriteRequest, VibexError,
    VibexResult, WorkspaceId, unix_timestamp_ms,
};

mod emulator;
mod feasibility;

pub use emulator::*;
pub use feasibility::{TerminalFeasibilityRun, run_terminal_feasibility};

const MARKER: &str = "vibex-pty-smoke-ok";
const DEFAULT_RING_CAPACITY: usize = 2000;
const MIN_RAW_OBSERVATION_CAPACITY: usize = 4096;
const PRIMARY_DEVICE_ATTRIBUTES_RESPONSE: &[u8] = b"\x1b[?1;2c";
const PRIMARY_DEVICE_ATTRIBUTES_QUERIES: [&[u8]; 2] = [b"\x1b[c", b"\x1b[0c"];
/// How long a terminal gets to exit on SIGTERM before the process group is
/// killed outright. Long enough for a shell to run its traps, short enough
/// that an agent waiting on `terminal/kill` is not left hanging.
const TERMINAL_KILL_ESCALATION_TIMEOUT: Duration = Duration::from_millis(500);
const TERMINAL_KILL_POLL_INTERVAL: Duration = Duration::from_millis(20);
/// SIGKILL cannot be caught, so this only covers the reap landing in
/// `exit_status`.
const TERMINAL_KILL_REAP_TIMEOUT: Duration = Duration::from_millis(500);

type PtyWriter = Box<dyn Write + Send>;
type PtyMaster = Box<dyn MasterPty + Send>;
type PtyChild = Box<dyn Child + Send + Sync>;

#[derive(Clone)]
pub struct TerminalManager {
    sessions: Arc<Mutex<HashMap<TerminalId, RegisteredTerminal>>>,
    next_generation: Arc<AtomicU64>,
    ring_capacity: usize,
    raw_observation_capacity: Option<usize>,
    /// The runtime's dev-server detector. Installed after composition, because
    /// the browser service it reports to is built after the terminals are.
    output_observer: Arc<Mutex<Option<TerminalOutputObserver>>>,
    /// Byte taps registered by session observers, keyed by terminal.
    output_taps: Arc<Mutex<HashMap<TerminalId, OutputTapEntry>>>,
}

#[derive(Clone)]
struct RegisteredTerminal {
    generation: u64,
    handle: TerminalRuntimeHandle,
}

struct OutputTapEntry {
    tap: TerminalOutputTap,
    generation: Option<u64>,
}

/// Observes raw terminal output as it arrives.
///
/// Called on the PTY reader thread with the bytes of one read, so an
/// implementation must not block: the dev-server detector scans a bounded tail
/// and hands any readiness probe to the runtime's own executor.
pub type TerminalOutputObserver =
    Arc<dyn Fn(&TerminalId, &WorkspaceId, &[u8]) + Send + Sync + 'static>;

/// Per-terminal byte taps, for callers that need the stream rather than a tail.
///
/// The dev-server detector above wants one scan of a bounded tail. A terminal
/// session's observer has to feed an emulator byte for byte, on a thread that
/// cannot block, so registration is separate and delivery is a `try_send` into
/// the caller's own bounded queue: a slow consumer loses bytes instead of
/// stalling the PTY.
pub type TerminalOutputTap = Arc<dyn Fn(&TerminalId, &[u8]) + Send + Sync + 'static>;

type TerminalRuntimeHandle = Arc<Mutex<TerminalRuntime>>;

struct TerminalRuntime {
    session: TerminalSession,
    writer: Arc<Mutex<PtyWriter>>,
    child: PtyChild,
    master: PtyMaster,
    buffer: Arc<Mutex<TerminalBuffer>>,
    exit_status: Option<TerminalProcessExitStatus>,
    persist_on_shutdown: bool,
}

/// Explicit command launch used by trusted desktop integrations such as ACP
/// terminal tools and terminal-based authentication. Arguments are passed
/// directly to the child process; no shell interpolation is performed.
#[derive(Clone, PartialEq, Eq)]
pub struct TerminalCommandRequest {
    pub workspace_id: WorkspaceId,
    pub title: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: Vec<(String, String)>,
    pub rows: u16,
    pub cols: u16,
}

impl fmt::Debug for TerminalCommandRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerminalCommandRequest")
            .field("workspace_id", &self.workspace_id)
            .field("has_command", &!self.command.trim().is_empty())
            .field("argument_count", &self.args.len())
            .field("has_cwd", &self.cwd.is_some())
            .field(
                "env_keys",
                &self.env.iter().map(|(key, _)| key).collect::<Vec<_>>(),
            )
            .field("rows", &self.rows)
            .field("cols", &self.cols)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalProcessExitStatus {
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
}

#[derive(Debug)]
struct TerminalBuffer {
    chunks: VecDeque<TerminalOutputChunk>,
    next_sequence: i64,
    capacity: usize,
    raw: Option<RawTerminalBuffer>,
}

#[derive(Debug)]
struct RawTerminalBuffer {
    chunks: VecDeque<TerminalRawOutputChunk>,
    next_sequence: i64,
    retained_bytes: usize,
    capacity_bytes: usize,
    dropped_chunks: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRawOutputChunk {
    pub sequence: i64,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRawSnapshot {
    pub session: TerminalSession,
    pub chunks: Vec<TerminalRawOutputChunk>,
    pub next_sequence: i64,
    pub retained_bytes: usize,
    pub dropped_chunks: u64,
}

#[derive(Debug)]
pub struct TerminalShutdownReport {
    pub sessions: Vec<TerminalSession>,
    pub failures: Vec<VibexError>,
}

impl TerminalManager {
    pub fn new() -> Self {
        Self::with_ring_capacity(DEFAULT_RING_CAPACITY)
    }

    pub fn with_ring_capacity(ring_capacity: usize) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            next_generation: Arc::new(AtomicU64::new(1)),
            ring_capacity: ring_capacity.max(1),
            raw_observation_capacity: None,
            output_observer: Arc::new(Mutex::new(None)),
            output_taps: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_raw_observation_capacity(
        ring_capacity: usize,
        raw_observation_capacity: usize,
    ) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            next_generation: Arc::new(AtomicU64::new(1)),
            ring_capacity: ring_capacity.max(1),
            raw_observation_capacity: Some(
                raw_observation_capacity.max(MIN_RAW_OBSERVATION_CAPACITY),
            ),
            output_observer: Arc::new(Mutex::new(None)),
            output_taps: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn allocate_generation(&self) -> u64 {
        self.next_generation.fetch_add(1, Ordering::Relaxed)
    }

    fn advance_output_tap_generation(&self, terminal_id: &TerminalId, generation: u64) {
        let mut taps = self
            .output_taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = taps.get_mut(terminal_id) {
            entry.generation = Some(generation);
        }
    }

    fn restore_output_tap_generation(
        &self,
        terminal_id: &TerminalId,
        expected_generation: u64,
        previous_generation: u64,
    ) {
        let mut taps = self
            .output_taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = taps.get_mut(terminal_id)
            && entry.generation == Some(expected_generation)
        {
            entry.generation = Some(previous_generation);
        }
    }

    fn clear_output_tap_for_generation(&self, terminal_id: &TerminalId, expected_generation: u64) {
        let mut taps = self
            .output_taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if taps.get(terminal_id).is_some_and(|entry| {
            entry.generation == Some(expected_generation) || entry.generation.is_none()
        }) {
            taps.remove(terminal_id);
        }
    }

    pub fn raw_observation_capacity(&self) -> Option<usize> {
        self.raw_observation_capacity
    }

    /// Installs the observer that sees raw output as it arrives.
    ///
    /// Late-bound rather than a constructor argument: the composition root
    /// builds terminals before the browser service they report to, and the
    /// reader threads already running pick the observer up from the shared slot.
    pub fn set_output_observer(&self, observer: TerminalOutputObserver) {
        *self
            .output_observer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(observer);
    }

    /// Registers a byte tap for one terminal.
    ///
    /// Replaces any previous tap for that terminal. The tap runs on the PTY
    /// reader thread, so it must hand the bytes to its own queue and return.
    pub fn set_output_tap(&self, terminal_id: &TerminalId, tap: TerminalOutputTap) {
        let generation = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(terminal_id)
            .map(|entry| entry.generation);
        self.output_taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(terminal_id.clone(), OutputTapEntry { tap, generation });
    }

    pub fn clear_output_tap(&self, terminal_id: &TerminalId) {
        self.output_taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(terminal_id);
    }

    pub fn list(&self, workspace_id: &WorkspaceId) -> VibexResult<Vec<TerminalSession>> {
        let runtimes = self
            .lock_sessions()?
            .values()
            .map(|entry| Arc::clone(&entry.handle))
            .collect::<Vec<_>>();
        let mut visible = Vec::new();
        for handle in runtimes {
            let mut runtime = lock_runtime(&handle)?;
            refresh_exit_status(&mut runtime)?;
            if &runtime.session.workspace_id == workspace_id {
                visible.push(runtime.session.clone());
            }
        }
        Ok(visible)
    }

    /// Counts currently running PTY sessions across all workspaces.
    pub fn active_count(&self) -> usize {
        let Ok(sessions) = self.lock_sessions() else {
            return 0;
        };
        let runtimes = sessions
            .values()
            .map(|entry| Arc::clone(&entry.handle))
            .collect::<Vec<_>>();
        drop(sessions);
        let mut running = 0;
        for handle in runtimes {
            let Ok(mut runtime) = lock_runtime(&handle) else {
                continue;
            };
            let _ = refresh_exit_status(&mut runtime);
            if runtime.session.status == TerminalStatus::Running {
                running += 1;
            }
        }
        running
    }

    pub fn create(
        &self,
        workspace_root: impl AsRef<Path>,
        request: TerminalCreateRequest,
    ) -> VibexResult<TerminalSession> {
        let workspace_root = canonical_workspace_root(workspace_root.as_ref())?;
        let cwd = resolve_cwd(&workspace_root, request.cwd.as_deref())?;
        let rows = if request.rows == 0 { 24 } else { request.rows };
        let cols = if request.cols == 0 { 80 } else { request.cols };
        let shell = request
            .shell
            .map(|value| normalize_shell(&value))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(default_shell);
        let title = request
            .title
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| shell_title(&shell));

        let now = unix_timestamp_ms();
        let terminal_id = TerminalId::new();
        let session = TerminalSession {
            id: terminal_id.clone(),
            workspace_id: request.workspace_id,
            title,
            shell,
            cwd: cwd.to_string_lossy().to_string(),
            rows,
            cols,
            status: TerminalStatus::Running,
            created_at_ms: now,
            updated_at_ms: now,
            closed_at_ms: None,
        };
        self.spawn_runtime(cwd, session)
    }

    pub fn create_command(
        &self,
        workspace_root: impl AsRef<Path>,
        request: TerminalCommandRequest,
    ) -> VibexResult<TerminalSession> {
        // ACP host terminals are parked for the agent to read and release; they
        // are not part of any workspace the reader returns to, so they do not
        // join the persisted session set.
        self.create_command_inner(workspace_root, request, false)
    }

    /// Starts an explicit command that survives a runtime restart.
    ///
    /// A terminal-mode Agent session is a place the reader returns to, unlike
    /// the tool terminals the ACP host owns, so its process is persisted with
    /// the other interactive terminals.
    pub fn create_command_persistent(
        &self,
        workspace_root: impl AsRef<Path>,
        request: TerminalCommandRequest,
    ) -> VibexResult<TerminalSession> {
        self.create_command_inner(workspace_root, request, true)
    }

    fn create_command_inner(
        &self,
        workspace_root: impl AsRef<Path>,
        request: TerminalCommandRequest,
        persist_on_shutdown: bool,
    ) -> VibexResult<TerminalSession> {
        let command_name = request.command.trim();
        if command_name.is_empty() || command_name.contains(['\0', '\n', '\r']) {
            return Err(VibexError::validation(
                "terminal_command_invalid",
                "terminal command must be non-empty and single-line",
            ));
        }
        let mut seen_env = std::collections::HashSet::new();
        for (key, _) in &request.env {
            if !valid_terminal_env_key(key) || !seen_env.insert(key.as_str()) {
                return Err(VibexError::validation(
                    "terminal_command_env_invalid",
                    "terminal command environment contains an invalid or duplicate key",
                ));
            }
        }
        let workspace_root = canonical_workspace_root(workspace_root.as_ref())?;
        let cwd = resolve_cwd(&workspace_root, request.cwd.as_deref())?;
        let rows = if request.rows == 0 { 24 } else { request.rows };
        let cols = if request.cols == 0 { 80 } else { request.cols };
        let title = request
            .title
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| shell_title(command_name));
        let now = unix_timestamp_ms();
        let terminal_id = TerminalId::new();
        let session = TerminalSession {
            id: terminal_id,
            workspace_id: request.workspace_id,
            title,
            shell: command_name.to_string(),
            cwd: cwd.to_string_lossy().into_owned(),
            rows,
            cols,
            status: TerminalStatus::Running,
            created_at_ms: now,
            updated_at_ms: now,
            closed_at_ms: None,
        };
        let mut command = CommandBuilder::new(command_name);
        command.args(&request.args);
        command.cwd(cwd.as_os_str());
        // The caller's environment first, then the two rewrites: a requested
        // variable may describe the launch, but neither the AppImage markers
        // nor the terminal's identity are the caller's to override — an
        // integration that passed `TERM_PROGRAM=kitty` would hand the child a
        // pixel layer this emulator does not have.
        for (key, value) in request.env {
            command.env(key, value);
        }
        sanitize_terminal_environment(&mut command);
        declare_pty_terminal_environment(&mut command);
        let generation = self.allocate_generation();
        self.spawn_runtime_with_command(cwd, session, command, persist_on_shutdown, generation)
    }

    pub fn restore(
        &self,
        workspace_root: impl AsRef<Path>,
        mut session: TerminalSession,
    ) -> VibexResult<TerminalSession> {
        {
            let existing = self
                .lock_sessions()?
                .get(&session.id)
                .map(|entry| Arc::clone(&entry.handle));
            if let Some(handle) = existing {
                let mut runtime = lock_runtime(&handle)?;
                refresh_exit_status(&mut runtime)?;
                if runtime.session.status == TerminalStatus::Running {
                    return Ok(runtime.session.clone());
                }
                drop(runtime);
                self.lock_sessions()?.remove(&session.id);
            }
        }

        let workspace_root = canonical_workspace_root(workspace_root.as_ref())?;
        let cwd = restore_cwd(&workspace_root, &session.cwd);
        let shell = if session.shell.trim().is_empty() {
            default_shell()
        } else {
            normalize_shell(&session.shell)
        };
        let title = if session.title.trim().is_empty() {
            shell_title(&shell)
        } else {
            session.title
        };
        let now = unix_timestamp_ms();
        session.title = title;
        session.shell = shell;
        session.cwd = cwd.to_string_lossy().to_string();
        session.rows = if session.rows == 0 { 24 } else { session.rows };
        session.cols = if session.cols == 0 { 80 } else { session.cols };
        session.status = TerminalStatus::Running;
        session.updated_at_ms = now;
        session.closed_at_ms = None;
        let generation = self.allocate_generation();
        self.advance_output_tap_generation(&session.id, generation);
        self.spawn_runtime_with_generation(cwd, session, generation)
    }

    /// Rebuilds an explicit-command terminal from its recorded argv.
    ///
    /// [`Self::restore`] only knows a shell name, which is all a plain terminal
    /// tab has. A terminal-mode Agent was started with arguments — a resume id,
    /// a model override — and rebuilding it without them would silently start a
    /// different session, so this path takes the argv back.
    pub fn restore_command(
        &self,
        workspace_root: impl AsRef<Path>,
        session: TerminalSession,
        argv: &[String],
        env: Vec<(String, String)>,
    ) -> VibexResult<TerminalSession> {
        self.restore_command_inner(workspace_root, session, argv, env, true)
    }

    /// Rebuilds an explicit-command terminal that is not a workspace tab.
    ///
    /// Used for a terminal-mode session whose entry was already removed: the
    /// reader is looking at the session, not at the terminal list, so it must
    /// not resurface there.
    pub fn restore_session_command(
        &self,
        workspace_root: impl AsRef<Path>,
        session: TerminalSession,
        argv: &[String],
        env: Vec<(String, String)>,
    ) -> VibexResult<TerminalSession> {
        self.restore_command_inner(workspace_root, session, argv, env, true)
    }

    fn restore_command_inner(
        &self,
        workspace_root: impl AsRef<Path>,
        session: TerminalSession,
        argv: &[String],
        env: Vec<(String, String)>,
        persist_on_shutdown: bool,
    ) -> VibexResult<TerminalSession> {
        let mut session = session;
        let (command_name, args) = argv.split_first().ok_or_else(|| {
            VibexError::validation(
                "terminal_command_invalid",
                "a restored terminal command needs at least an executable",
            )
        })?;
        if command_name.trim().is_empty() || command_name.contains(['\0', '\n', '\r']) {
            return Err(VibexError::validation(
                "terminal_command_invalid",
                "terminal command must be non-empty and single-line",
            ));
        }
        {
            let existing = self
                .lock_sessions()?
                .get(&session.id)
                .map(|entry| Arc::clone(&entry.handle));
            if let Some(handle) = existing {
                let mut runtime = lock_runtime(&handle)?;
                refresh_exit_status(&mut runtime)?;
                if runtime.session.status == TerminalStatus::Running {
                    return Ok(runtime.session.clone());
                }
                drop(runtime);
                self.lock_sessions()?.remove(&session.id);
            }
        }
        let workspace_root = canonical_workspace_root(workspace_root.as_ref())?;
        let cwd = restore_cwd(&workspace_root, &session.cwd);
        let now = unix_timestamp_ms();
        session.title = if session.title.trim().is_empty() {
            shell_title(command_name)
        } else {
            session.title
        };
        session.shell = command_name.to_string();
        session.cwd = cwd.to_string_lossy().to_string();
        session.rows = if session.rows == 0 { 24 } else { session.rows };
        session.cols = if session.cols == 0 { 80 } else { session.cols };
        session.status = TerminalStatus::Running;
        session.updated_at_ms = now;
        session.closed_at_ms = None;
        let mut command = CommandBuilder::new(command_name);
        command.args(args);
        command.cwd(cwd.as_os_str());
        for (key, value) in env {
            command.env(key, value);
        }
        sanitize_terminal_environment(&mut command);
        declare_pty_terminal_environment(&mut command);
        let generation = self.allocate_generation();
        self.advance_output_tap_generation(&session.id, generation);
        self.spawn_runtime_with_command(cwd, session, command, persist_on_shutdown, generation)
    }

    fn spawn_runtime(
        &self,
        cwd: PathBuf,
        session: TerminalSession,
    ) -> VibexResult<TerminalSession> {
        let generation = self.allocate_generation();
        self.spawn_runtime_with_generation(cwd, session, generation)
    }

    fn spawn_runtime_with_generation(
        &self,
        cwd: PathBuf,
        session: TerminalSession,
        generation: u64,
    ) -> VibexResult<TerminalSession> {
        let shell = session.shell.clone();
        let mut command = CommandBuilder::new(&shell);
        configure_interactive_shell(&mut command, &shell);
        command.cwd(cwd.as_os_str());
        sanitize_terminal_environment(&mut command);
        declare_pty_terminal_environment(&mut command);
        self.spawn_runtime_with_command(cwd, session, command, true, generation)
    }

    fn spawn_runtime_with_command(
        &self,
        cwd: PathBuf,
        session: TerminalSession,
        command: CommandBuilder,
        persist_on_shutdown: bool,
        generation: u64,
    ) -> VibexResult<TerminalSession> {
        let terminal_id = session.id.clone();
        let rows = session.rows;
        let cols = session.cols;
        let buffer = Arc::new(Mutex::new(TerminalBuffer {
            chunks: VecDeque::new(),
            next_sequence: 1,
            capacity: self.ring_capacity,
            raw: self
                .raw_observation_capacity
                .map(|capacity_bytes| RawTerminalBuffer {
                    chunks: VecDeque::new(),
                    next_sequence: 1,
                    retained_bytes: 0,
                    capacity_bytes,
                    dropped_chunks: 0,
                }),
        }));
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| {
                VibexError::process("pty_open_failed", "failed to open PTY")
                    .with_diagnostic("error", err.to_string())
            })?;

        let mut child = pair.slave.spawn_command(command).map_err(|err| {
            let reason = err.to_string();
            let lower_reason = reason.to_ascii_lowercase();
            let mut has_not_found_source = false;
            let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&err);
            while let Some(current) = source {
                if current
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io_err| io_err.kind() == std::io::ErrorKind::NotFound)
                {
                    has_not_found_source = true;
                    break;
                }
                source = current.source();
            }
            let missing_executable = has_not_found_source
                || lower_reason.contains("no such file or directory")
                || lower_reason.contains("not on your path")
                || lower_reason.contains("not found in path")
                || lower_reason.contains("cannot find the file");
            let message = if missing_executable {
                format!(
                    "terminal executable '{}' was not found: {}",
                    session.shell, reason
                )
            } else {
                format!(
                    "failed to spawn PTY process '{}': {}",
                    session.shell, reason
                )
            };
            VibexError::process("pty_spawn_failed", message)
                .with_diagnostic("command", session.shell.clone())
                .with_diagnostic("cwd", cwd.display().to_string())
                .with_diagnostic("error", reason)
        })?;
        let reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(err) => {
                let _ = child.kill();
                reap_killed_child(child.as_mut());
                return Err(
                    VibexError::process("pty_reader_failed", "failed to clone PTY reader")
                        .with_diagnostic("error", err.to_string()),
                );
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(err) => {
                let _ = child.kill();
                reap_killed_child(child.as_mut());
                return Err(
                    VibexError::process("pty_writer_failed", "failed to take PTY writer")
                        .with_diagnostic("error", err.to_string()),
                );
            }
        };
        let writer = Arc::new(Mutex::new(writer));
        let writer_weak = Arc::downgrade(&writer);
        let reader_buffer = Arc::clone(&buffer);
        let runtime = TerminalRuntime {
            session: session.clone(),
            writer,
            child,
            master: pair.master,
            buffer,
            exit_status: None,
            persist_on_shutdown,
        };
        self.lock_sessions()?.insert(
            terminal_id.clone(),
            RegisteredTerminal {
                generation,
                handle: Arc::new(Mutex::new(runtime)),
            },
        );
        self.advance_output_tap_generation(&terminal_id, generation);
        spawn_reader_thread(
            terminal_id,
            session.workspace_id.clone(),
            generation,
            reader,
            writer_weak,
            reader_buffer,
            Arc::clone(&self.output_observer),
            Arc::clone(&self.output_taps),
        );
        Ok(session)
    }

    pub fn snapshot(&self, terminal_id: &TerminalId) -> VibexResult<TerminalSnapshot> {
        let handle = self.runtime_handle(terminal_id)?;
        let mut runtime = lock_runtime(&handle)?;
        refresh_exit_status(&mut runtime)?;
        let buffer = runtime
            .buffer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(TerminalSnapshot {
            session: runtime.session.clone(),
            chunks: buffer.chunks.iter().cloned().collect(),
            next_sequence: buffer.next_sequence,
        })
    }

    pub fn raw_snapshot(&self, terminal_id: &TerminalId) -> VibexResult<TerminalRawSnapshot> {
        self.raw_snapshot_from(terminal_id, 1)
    }

    /// Returns only raw chunks at or after `next_sequence`. If the requested
    /// sequence was evicted or belongs to an older runtime, the retained ring
    /// is returned so the consumer can rebuild safely.
    pub fn raw_snapshot_from(
        &self,
        terminal_id: &TerminalId,
        next_sequence: i64,
    ) -> VibexResult<TerminalRawSnapshot> {
        if next_sequence < 1 {
            return Err(VibexError::validation(
                "terminal_raw_sequence_invalid",
                "terminal raw snapshot sequence must be positive",
            ));
        }
        let handle = self.runtime_handle(terminal_id)?;
        let mut runtime = lock_runtime(&handle)?;
        refresh_exit_status(&mut runtime)?;
        let buffer = runtime
            .buffer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let raw = buffer.raw.as_ref().ok_or_else(|| {
            VibexError::capability(
                "terminal_raw_observation_disabled",
                "raw terminal output observation is disabled",
            )
        })?;
        let (chunks, retained_bytes) = raw_chunks_from(raw, next_sequence);
        Ok(TerminalRawSnapshot {
            session: runtime.session.clone(),
            chunks,
            next_sequence: raw.next_sequence,
            retained_bytes,
            dropped_chunks: raw.dropped_chunks,
        })
    }

    pub fn write(&self, request: &TerminalWriteRequest) -> VibexResult<()> {
        self.write_bytes(&request.terminal_id, request.data.as_bytes())
    }

    pub fn write_bytes(&self, terminal_id: &TerminalId, data: &[u8]) -> VibexResult<()> {
        let handle = self.runtime_handle(terminal_id)?;
        let runtime = lock_runtime(&handle)?;
        if runtime.session.status != TerminalStatus::Running {
            return Err(VibexError::conflict(
                "terminal_not_running",
                "terminal session is not running",
            ));
        }
        let writer = Arc::clone(&runtime.writer);
        drop(runtime);
        let mut writer = writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        writer.write_all(data).map_err(|err| {
            VibexError::process("terminal_write_failed", "failed to write to terminal")
                .with_diagnostic("error", err.to_string())
        })?;
        writer.flush().map_err(|err| {
            VibexError::process("terminal_flush_failed", "failed to flush terminal input")
                .with_diagnostic("error", err.to_string())
        })?;
        Ok(())
    }

    pub fn resize(&self, request: &TerminalResizeRequest) -> VibexResult<TerminalSession> {
        let handle = self.runtime_handle(&request.terminal_id)?;
        let mut runtime = lock_runtime(&handle)?;
        let rows = request.rows.max(1);
        let cols = request.cols.max(1);
        runtime
            .master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| {
                VibexError::process("pty_resize_failed", "failed to resize PTY")
                    .with_diagnostic("error", err.to_string())
            })?;
        runtime.session.rows = rows;
        runtime.session.cols = cols;
        runtime.session.updated_at_ms = unix_timestamp_ms();
        Ok(runtime.session.clone())
    }

    pub fn switch_shell(
        &self,
        request: &TerminalSwitchShellRequest,
    ) -> VibexResult<TerminalSession> {
        let shell = normalize_shell(&request.shell);
        if shell.is_empty() {
            return Err(VibexError::validation(
                "terminal_shell_missing",
                "terminal shell is required",
            ));
        }

        let entry = {
            let mut sessions = self.lock_sessions()?;
            let entry = sessions.get(&request.terminal_id).cloned().ok_or_else(|| {
                VibexError::validation("terminal_not_found", "terminal session was not found")
            })?;
            if !lock_runtime(&entry.handle)?.persist_on_shutdown {
                return Err(VibexError::capability(
                    "terminal_shell_switch_unsupported",
                    "explicit command terminals do not support shell switching",
                ));
            }
            sessions.remove(&request.terminal_id);
            entry
        };
        let old_generation = entry.generation;
        let new_generation = self.allocate_generation();
        // Claim any active tap for the replacement runtime before killing the
        // previous child so the exiting PTY reader thread does not drop it.
        self.advance_output_tap_generation(&request.terminal_id, new_generation);

        let mut runtime = lock_runtime(&entry.handle)?;
        refresh_exit_status(&mut runtime)?;
        if runtime.session.status == TerminalStatus::Running {
            if let Err(err) = runtime.child.kill() {
                drop(runtime);
                self.lock_sessions()?
                    .insert(request.terminal_id.clone(), entry);
                self.restore_output_tap_generation(
                    &request.terminal_id,
                    new_generation,
                    old_generation,
                );
                return Err(VibexError::process(
                    "terminal_shell_switch_kill_failed",
                    "failed to stop existing terminal process",
                )
                .with_diagnostic("error", err.to_string()));
            }
            reap_killed_child(runtime.child.as_mut());
        }

        let cwd = match PathBuf::from(&runtime.session.cwd).canonicalize() {
            Ok(cwd) if cwd.is_dir() => cwd,
            Ok(_) => {
                drop(runtime);
                self.clear_output_tap_for_generation(&request.terminal_id, new_generation);
                return Err(VibexError::validation(
                    "terminal_cwd_not_directory",
                    "terminal cwd must be a directory",
                ));
            }
            Err(err) => {
                let cwd_str = runtime.session.cwd.clone();
                drop(runtime);
                self.clear_output_tap_for_generation(&request.terminal_id, new_generation);
                return Err(VibexError::validation(
                    "terminal_cwd_missing",
                    "terminal cwd does not exist",
                )
                .with_diagnostic("path", cwd_str)
                .with_diagnostic("error", err.to_string()));
            }
        };

        let mut session = runtime.session.clone();
        drop(runtime);
        drop(entry);
        session.shell = shell;
        session.status = TerminalStatus::Running;
        session.updated_at_ms = unix_timestamp_ms();
        session.closed_at_ms = None;
        let result = self.spawn_runtime_with_generation(cwd, session, new_generation);
        if result.is_err() {
            self.clear_output_tap_for_generation(&request.terminal_id, new_generation);
        }
        result
    }

    pub fn kill(&self, terminal_id: &TerminalId) -> VibexResult<TerminalSession> {
        // Remove the runtime before touching the child. Windows ConPTY cleanup
        // can block while the reader thread is unwinding, and the registry
        // lock must remain available to that thread and to UI polling.
        let entry = self.lock_sessions()?.remove(terminal_id).ok_or_else(|| {
            VibexError::validation("terminal_not_found", "terminal session was not found")
        })?;
        let mut runtime = lock_runtime(&entry.handle)?;
        refresh_exit_status(&mut runtime)?;
        if runtime.session.status == TerminalStatus::Running {
            if let Err(err) = runtime.child.kill() {
                drop(runtime);
                self.lock_sessions()?.insert(terminal_id.clone(), entry);
                return Err(VibexError::process(
                    "terminal_kill_failed",
                    "failed to kill terminal process",
                )
                .with_diagnostic("error", err.to_string()));
            }
            reap_killed_child(runtime.child.as_mut());
        }
        runtime.session.status = TerminalStatus::Killed;
        runtime.session.updated_at_ms = unix_timestamp_ms();
        runtime.session.closed_at_ms = Some(runtime.session.updated_at_ms);
        let session = runtime.session.clone();
        drop(runtime);
        self.clear_output_tap(terminal_id);
        Ok(session)
    }

    /// Kills the child process while keeping the terminal registered.
    ///
    /// ACP defines `terminal/kill` as "kill a terminal without releasing it",
    /// so an agent may still call `terminal/output` and
    /// `terminal/wait_for_exit` afterwards and only `terminal/release` retires
    /// the handle. Dropping the registry entry on kill turns those follow-up
    /// calls into `terminal_not_found`, which the agent surfaces as a generic
    /// transport failure with the command output lost.
    ///
    /// The session deliberately stays `Running` until the child is reaped:
    /// `refresh_exit_status` is the only writer of `exit_status`, and it skips
    /// terminals that already left the running state. Marking the session
    /// killed here would strand `wait_for_exit` on a status that never
    /// resolves.
    ///
    /// Blocking: an unresponsive child is escalated over up to
    /// [`TERMINAL_KILL_ESCALATION_TIMEOUT`]. Callers on an async runtime must
    /// offload this to a blocking task.
    pub fn kill_retaining(&self, terminal_id: &TerminalId) -> VibexResult<TerminalSession> {
        let handle = self.runtime_handle(terminal_id)?;
        // Signal the whole foreground process group. A PTY child is a session
        // leader, so its descendants share its group id: signalling only the
        // leader leaves shells, watchers and grandchildren behind holding the
        // PTY open.
        if let Some(session) =
            self.signal_running_terminal(&handle, TerminationSignal::Term, "terminal_kill_failed")?
        {
            return Ok(session);
        }
        // Waiting happens without the runtime lock: the reader thread and UI
        // polling must keep making progress while the child winds down.
        if let Some(session) =
            self.await_terminal_exit(&handle, TERMINAL_KILL_ESCALATION_TIMEOUT)?
        {
            return Ok(session);
        }
        // SIGTERM was ignored or the child is wedged.
        if let Some(session) =
            self.signal_running_terminal(&handle, TerminationSignal::Kill, "terminal_kill_failed")?
        {
            return Ok(session);
        }
        // SIGKILL cannot be caught, so the child is already gone; this only
        // waits for the reap to land in `exit_status`.
        if let Some(session) = self.await_terminal_exit(&handle, TERMINAL_KILL_REAP_TIMEOUT)? {
            return Ok(session);
        }
        let runtime = lock_runtime(&handle)?;
        Ok(runtime.session.clone())
    }

    /// Deliver `signal` to a still-running terminal. Returns the session when
    /// it had already exited and nothing needed signalling.
    fn signal_running_terminal(
        &self,
        handle: &TerminalRuntimeHandle,
        signal: TerminationSignal,
        failure_code: &'static str,
    ) -> VibexResult<Option<TerminalSession>> {
        let mut runtime = lock_runtime(handle)?;
        refresh_exit_status(&mut runtime)?;
        if runtime.session.status != TerminalStatus::Running {
            return Ok(Some(runtime.session.clone()));
        }
        // Fall back to the leader when the group cannot be signalled at all.
        if !signal_process_group(runtime.child.process_id(), signal)
            && let Err(err) = runtime.child.kill()
        {
            return Err(
                VibexError::process(failure_code, "failed to kill terminal process")
                    .with_diagnostic("error", err.to_string()),
            );
        }
        refresh_exit_status(&mut runtime)?;
        Ok((runtime.session.status != TerminalStatus::Running).then(|| runtime.session.clone()))
    }

    /// Poll for the child to be reaped, returning `None` on timeout.
    fn await_terminal_exit(
        &self,
        handle: &TerminalRuntimeHandle,
        timeout: Duration,
    ) -> VibexResult<Option<TerminalSession>> {
        let deadline = Instant::now() + timeout;
        loop {
            thread::sleep(TERMINAL_KILL_POLL_INTERVAL);
            let mut runtime = lock_runtime(handle)?;
            refresh_exit_status(&mut runtime)?;
            if runtime.session.status != TerminalStatus::Running {
                return Ok(Some(runtime.session.clone()));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
        }
    }

    /// Returns `None` while the child is still running and a stable exit
    /// result after it has terminated.
    pub fn process_exit_status(
        &self,
        terminal_id: &TerminalId,
    ) -> VibexResult<Option<TerminalProcessExitStatus>> {
        let handle = self.runtime_handle(terminal_id)?;
        let mut runtime = lock_runtime(&handle)?;
        refresh_exit_status(&mut runtime)?;
        Ok(runtime.exit_status.clone())
    }

    /// Releases an exited PTY from the bounded in-memory registry. Running
    /// children must be killed explicitly so dropping a handle never silently
    /// abandons a process.
    pub fn release(&self, terminal_id: &TerminalId) -> VibexResult<TerminalSession> {
        let handle = self.runtime_handle(terminal_id)?;
        let mut runtime = lock_runtime(&handle)?;
        refresh_exit_status(&mut runtime)?;
        if runtime.session.status == TerminalStatus::Running {
            return Err(VibexError::conflict(
                "terminal_release_running",
                "running terminal process must be stopped before release",
            ));
        }
        let session = runtime.session.clone();
        drop(runtime);
        let removed = {
            let mut sessions = self.lock_sessions()?;
            if sessions
                .get(terminal_id)
                .is_some_and(|candidate| Arc::ptr_eq(&candidate.handle, &handle))
            {
                sessions.remove(terminal_id);
                true
            } else {
                false
            }
        };
        if removed {
            self.clear_output_tap(terminal_id);
        }
        Ok(session)
    }

    /// Stops every owned PTY and returns the final session snapshots for
    /// persistence by the desktop composition root.
    pub fn shutdown_all(&self) -> VibexResult<TerminalShutdownReport> {
        let runtimes = {
            let mut sessions = self.lock_sessions()?;
            std::mem::take(&mut *sessions)
        };
        let mut stopped = Vec::with_capacity(runtimes.len());
        let mut stopped_ids = Vec::with_capacity(runtimes.len());
        let mut failures = Vec::new();
        for (terminal_id, entry) in runtimes {
            let mut runtime = lock_runtime(&entry.handle)?;
            let _ = refresh_exit_status(&mut runtime);
            if runtime.session.status == TerminalStatus::Running {
                if let Err(error) = runtime.child.kill() {
                    failures.push(
                        VibexError::process(
                            "terminal_shutdown_failed",
                            "failed to stop a terminal during desktop shutdown",
                        )
                        .with_diagnostic("terminalId", terminal_id.to_string())
                        .with_diagnostic("error", error.to_string()),
                    );
                    drop(runtime);
                    self.lock_sessions()?.insert(terminal_id, entry);
                    continue;
                }
                reap_killed_child(runtime.child.as_mut());
            }
            runtime.session.status = TerminalStatus::Killed;
            runtime.session.updated_at_ms = unix_timestamp_ms();
            runtime.session.closed_at_ms = Some(runtime.session.updated_at_ms);
            if runtime.persist_on_shutdown {
                stopped.push(runtime.session.clone());
            }
            stopped_ids.push(terminal_id);
        }
        {
            let mut taps = self
                .output_taps
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for terminal_id in stopped_ids {
                taps.remove(&terminal_id);
            }
        }
        stopped.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(TerminalShutdownReport {
            sessions: stopped,
            failures,
        })
    }

    fn lock_sessions(
        &self,
    ) -> VibexResult<std::sync::MutexGuard<'_, HashMap<TerminalId, RegisteredTerminal>>> {
        Ok(self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()))
    }

    fn runtime_handle(&self, terminal_id: &TerminalId) -> VibexResult<TerminalRuntimeHandle> {
        self.lock_sessions()?
            .get(terminal_id)
            .map(|entry| Arc::clone(&entry.handle))
            .ok_or_else(|| {
                VibexError::validation("terminal_not_found", "terminal session was not found")
            })
    }
}

fn lock_runtime(
    handle: &TerminalRuntimeHandle,
) -> VibexResult<std::sync::MutexGuard<'_, TerminalRuntime>> {
    Ok(handle
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()))
}

fn raw_chunks_from(
    raw: &RawTerminalBuffer,
    requested_sequence: i64,
) -> (Vec<TerminalRawOutputChunk>, usize) {
    let rebuild = requested_sequence > raw.next_sequence
        || raw
            .chunks
            .front()
            .is_some_and(|chunk| chunk.sequence > requested_sequence);
    let chunks = raw
        .chunks
        .iter()
        .filter(|chunk| rebuild || chunk.sequence >= requested_sequence)
        .cloned()
        .collect::<Vec<_>>();
    let retained_bytes = chunks.iter().map(|chunk| chunk.data.len()).sum();
    (chunks, retained_bytes)
}

impl Default for TerminalManager {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_reader_thread(
    terminal_id: TerminalId,
    workspace_id: WorkspaceId,
    generation: u64,
    mut reader: Box<dyn Read + Send>,
    writer: Weak<Mutex<PtyWriter>>,
    buffer: Arc<Mutex<TerminalBuffer>>,
    output_observer: Arc<Mutex<Option<TerminalOutputObserver>>>,
    output_taps: Arc<Mutex<HashMap<TerminalId, OutputTapEntry>>>,
) {
    thread::spawn(move || {
        let mut bytes = [0_u8; 4096];
        let mut compatibility_responder = TerminalCompatibilityResponder::default();
        loop {
            match reader.read(&mut bytes) {
                Ok(0) => break,
                Ok(count) => {
                    push_raw_output(&buffer, &bytes[..count]);
                    let observer = output_observer
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .as_ref()
                        .map(Arc::clone);
                    if let Some(observer) = observer {
                        observer(&terminal_id, &workspace_id, &bytes[..count]);
                    }
                    // A tap must only enqueue: this is the PTY reader thread.
                    let tap = output_taps
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .get(&terminal_id)
                        .filter(|entry| {
                            entry.generation.is_none_or(|tap_gen| tap_gen == generation)
                        })
                        .map(|entry| Arc::clone(&entry.tap));
                    if let Some(tap) = tap {
                        tap(&terminal_id, &bytes[..count]);
                    }
                    let Some(writer) = writer.upgrade() else {
                        break;
                    };
                    let output = {
                        let mut writer = writer
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        compatibility_responder.filter(&bytes[..count], writer.as_mut())
                    };
                    push_output_chunk(&terminal_id, &buffer, output);
                }
                Err(_) => break,
            }
        }
        push_output_chunk(&terminal_id, &buffer, compatibility_responder.flush());
        let mut taps = output_taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if taps
            .get(&terminal_id)
            .is_some_and(|entry| entry.generation == Some(generation))
        {
            taps.remove(&terminal_id);
        }
    });
}

/// Reaps a child after `kill()` using bounded `try_wait` polling so killed
/// terminals do not leave `<defunct>` zombie processes behind.
fn reap_killed_child(child: &mut dyn Child) {
    let deadline = Instant::now() + TERMINAL_KILL_REAP_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) => {
                if Instant::now() >= deadline {
                    return;
                }
                thread::sleep(TERMINAL_KILL_POLL_INTERVAL);
            }
        }
    }
}

fn push_raw_output(buffer: &Arc<Mutex<TerminalBuffer>>, output: &[u8]) {
    if output.is_empty() {
        return;
    }
    let mut buffer = buffer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(raw) = buffer.raw.as_mut() else {
        return;
    };
    if output.len() > raw.capacity_bytes {
        raw.dropped_chunks += 1;
        return;
    }
    while raw.retained_bytes.saturating_add(output.len()) > raw.capacity_bytes {
        let Some(dropped) = raw.chunks.pop_front() else {
            break;
        };
        raw.retained_bytes = raw.retained_bytes.saturating_sub(dropped.data.len());
        raw.dropped_chunks += 1;
    }
    let sequence = raw.next_sequence;
    raw.next_sequence += 1;
    raw.retained_bytes += output.len();
    raw.chunks.push_back(TerminalRawOutputChunk {
        sequence,
        data: output.to_vec(),
    });
}

fn push_output_chunk(
    terminal_id: &TerminalId,
    buffer: &Arc<Mutex<TerminalBuffer>>,
    output: Vec<u8>,
) {
    if output.is_empty() {
        return;
    }

    let data = String::from_utf8_lossy(&output).to_string();
    let mut buffer = buffer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let sequence = buffer.next_sequence;
    buffer.next_sequence += 1;
    buffer.chunks.push_back(TerminalOutputChunk {
        terminal_id: terminal_id.clone(),
        sequence,
        data,
        timestamp_ms: unix_timestamp_ms(),
    });
    while buffer.chunks.len() > buffer.capacity {
        buffer.chunks.pop_front();
    }
}

#[derive(Default)]
struct TerminalCompatibilityResponder {
    pending: Vec<u8>,
}

impl TerminalCompatibilityResponder {
    fn filter(&mut self, input: &[u8], writer: &mut dyn Write) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.pending.len() + input.len());
        bytes.append(&mut self.pending);
        bytes.extend_from_slice(input);

        let mut output = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            let remaining = &bytes[index..];
            if let Some(query_length) = primary_device_attributes_query_length(remaining) {
                let _ = writer.write_all(PRIMARY_DEVICE_ATTRIBUTES_RESPONSE);
                let _ = writer.flush();
                index += query_length;
                continue;
            }

            // The Program Status Protocol handshake: a program that reports its
            // own state asks first and stays silent when nobody answers.
            match vibex_terminal_ui::probe_length(remaining) {
                Some(Some(query_length)) => {
                    let _ = writer.write_all(vibex_terminal_ui::PROGRAM_STATUS_PROBE_REPLY);
                    let _ = writer.flush();
                    index += query_length;
                    continue;
                }
                Some(None) => {
                    self.pending.extend_from_slice(remaining);
                    break;
                }
                None => {}
            }

            if is_primary_device_attributes_query_prefix(remaining)
                || vibex_terminal_ui::is_probe_prefix(remaining)
            {
                self.pending.extend_from_slice(remaining);
                break;
            }

            output.push(bytes[index]);
            index += 1;
        }

        output
    }

    fn flush(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

fn primary_device_attributes_query_length(bytes: &[u8]) -> Option<usize> {
    PRIMARY_DEVICE_ATTRIBUTES_QUERIES
        .iter()
        .find(|query| bytes.starts_with(query))
        .map(|query| query.len())
}

fn is_primary_device_attributes_query_prefix(bytes: &[u8]) -> bool {
    PRIMARY_DEVICE_ATTRIBUTES_QUERIES
        .iter()
        .any(|query| bytes.len() < query.len() && query.starts_with(bytes))
}

/// Signal delivered to a terminal's whole process group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TerminationSignal {
    Term,
    Kill,
}

/// Deliver `signal` to the process group led by `pid`.
///
/// A PTY child is spawned as a session leader, so its group id equals its pid
/// and every descendant it did not deliberately detach shares that group.
/// Returns false when the group cannot be signalled, so the caller can fall
/// back to the leader alone.
#[cfg(unix)]
fn signal_process_group(pid: Option<u32>, signal: TerminationSignal) -> bool {
    let Some(pid) = pid
        .and_then(|pid| i32::try_from(pid).ok())
        .filter(|pid| *pid > 1)
    else {
        return false;
    };
    let signal = match signal {
        TerminationSignal::Term => libc::SIGTERM,
        TerminationSignal::Kill => libc::SIGKILL,
    };
    // SAFETY: `killpg` only reads the arguments and takes no ownership.
    let result = unsafe { libc::killpg(pid, signal) };
    if result == 0 {
        return true;
    }
    // The group is already gone, which is the outcome the caller wanted.
    std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Windows has no process groups in this sense; the job-object teardown that
/// `Child::kill` performs is the escalation path.
#[cfg(not(unix))]
fn signal_process_group(_pid: Option<u32>, _signal: TerminationSignal) -> bool {
    false
}

fn refresh_exit_status(runtime: &mut TerminalRuntime) -> VibexResult<()> {
    if runtime.session.status != TerminalStatus::Running {
        return Ok(());
    }
    if let Some(status) = runtime.child.try_wait().map_err(|err| {
        VibexError::process("terminal_wait_failed", "failed to inspect terminal process")
            .with_diagnostic("error", err.to_string())
    })? {
        let signal = status.signal().map(str::to_string);
        runtime.exit_status = Some(TerminalProcessExitStatus {
            exit_code: signal
                .is_none()
                .then(|| status.exit_code().try_into().ok())
                .flatten(),
            signal,
        });
        runtime.session.status = TerminalStatus::Exited;
        runtime.session.updated_at_ms = unix_timestamp_ms();
        runtime.session.closed_at_ms = Some(runtime.session.updated_at_ms);
    }
    Ok(())
}

fn valid_terminal_env_key(value: &str) -> bool {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn canonical_workspace_root(root: &Path) -> VibexResult<PathBuf> {
    if !root.exists() || !root.is_dir() {
        return Err(VibexError::validation(
            "workspace_root_missing",
            "workspace root does not exist",
        )
        .with_diagnostic("path", root.display().to_string()));
    }
    root.canonicalize().map_err(|err| {
        VibexError::storage(
            "workspace_root_canonicalize_failed",
            "failed to resolve workspace root",
        )
        .with_diagnostic("path", root.display().to_string())
        .with_diagnostic("error", err.to_string())
    })
}

fn resolve_cwd(workspace_root: &Path, cwd: Option<&str>) -> VibexResult<PathBuf> {
    let candidate = match cwd {
        Some(value) if !value.trim().is_empty() => {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                workspace_root.join(path)
            }
        }
        _ => workspace_root.to_path_buf(),
    };
    let candidate = candidate.canonicalize().map_err(|err| {
        VibexError::validation("terminal_cwd_missing", "terminal cwd does not exist")
            .with_diagnostic("path", candidate.display().to_string())
            .with_diagnostic("error", err.to_string())
    })?;
    if !candidate.starts_with(workspace_root) {
        return Err(VibexError::validation(
            "terminal_cwd_outside_workspace",
            "terminal cwd must stay inside the workspace root",
        )
        .with_diagnostic("cwd", candidate.display().to_string())
        .with_diagnostic("root", workspace_root.display().to_string()));
    }
    if !candidate.is_dir() {
        return Err(VibexError::validation(
            "terminal_cwd_not_directory",
            "terminal cwd must be a directory",
        ));
    }
    Ok(candidate)
}

fn restore_cwd(workspace_root: &Path, cwd: &str) -> PathBuf {
    resolve_cwd(workspace_root, Some(cwd)).unwrap_or_else(|_| workspace_root.to_path_buf())
}

fn default_shell() -> String {
    #[cfg(target_os = "windows")]
    {
        std::env::var("COMSPEC")
            .ok()
            .map(|shell| normalize_shell(&shell))
            .filter(|shell| !shell.is_empty())
            .unwrap_or_else(|| {
                std::env::var("SystemRoot")
                    .map(|root| format!(r#"{root}\System32\cmd.exe"#))
                    .unwrap_or_else(|_| "cmd.exe".to_string())
            })
    }

    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
    }
}

fn normalize_shell(shell: &str) -> String {
    let shell = shell.trim();
    #[cfg(target_os = "windows")]
    {
        shell.trim_matches('"').to_string()
    }
    #[cfg(not(target_os = "windows"))]
    {
        shell.to_string()
    }
}

#[cfg(target_os = "windows")]
fn configure_interactive_shell(command: &mut CommandBuilder, shell: &str) {
    let shell_name = Path::new(shell)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(shell);
    if shell_name.eq_ignore_ascii_case("cmd") || shell_name.eq_ignore_ascii_case("cmd.exe") {
        command.arg("/K");
    }
}

#[cfg(not(target_os = "windows"))]
fn configure_interactive_shell(_: &mut CommandBuilder, _: &str) {}

#[cfg(target_os = "linux")]
fn sanitize_terminal_environment(command: &mut CommandBuilder) {
    let Some(app_dir) = command.get_env("APPDIR").map(PathBuf::from) else {
        return;
    };
    if !app_dir.is_absolute() {
        return;
    }

    // linuxdeploy/AppImage adds package-private runtime paths and Python
    // overrides to the application process. They are required by the desktop
    // binary, but leaking them into an interactive PTY makes host programs use
    // the AppImage runtime (for example Python then cannot import `encodings`).
    //
    // The key lists and the filter are `vibex_core::process_environment`'s: the
    // ACP and computer-use children strip the same mount, and one policy for
    // all of them is what keeps a new key from being handled in only one place.
    for key in vibex_core::process_environment::APPIMAGE_PATH_LIST_KEYS {
        filter_app_dir_paths(command, key, &app_dir);
    }

    for key in vibex_core::process_environment::APPIMAGE_LAUNCHER_KEYS {
        command.env_remove(key);
    }
}

#[cfg(not(target_os = "linux"))]
fn sanitize_terminal_environment(_: &mut CommandBuilder) {}

/// The terminal a child must believe it is writing to.
///
/// The PTY this process holds is an emulator that knows about cells, colours and
/// cursor shapes — not about pictures. A client that writes an image protocol
/// into it gets nothing drawn: the APC the escape travels in is swallowed, and
/// the cells the picture was supposed to cover stay blank. That is what a brand
/// mark in the TUI looks like inside a Vibex terminal tab today.
///
/// The problem is that the child is told otherwise. The desktop inherits the
/// environment of whatever launched *it* — kitty's `TERM=xterm-kitty`,
/// `KITTY_WINDOW_ID`, `LC_TERMINAL`, `TERM_PROGRAM` — and every spawned shell
/// inherits that environment again. So a TUI running in the tab reads the outer
/// terminal's identity, concludes it can draw pixels, and spends the cells on
/// escapes this emulator drops. A name that says "no pictures" is the honest
/// one: the client then falls back to the character it already has for a mark,
/// which is the answer that renders.
///
/// What to say is the emulator's own statement
/// ([`vibex_terminal_ui::child_environment`]) rather than a list kept here: the
/// grid is what a child draws into, so the grid is what decides. This function
/// only applies it, in the one order that leaves the image override set.
fn declare_pty_terminal_environment(command: &mut CommandBuilder) {
    let declared = vibex_terminal_ui::child_environment();
    for key in declared.removed() {
        command.env_remove(key);
    }
    for (key, value) in declared.written() {
        command.env(key, value);
    }
}

#[cfg(target_os = "linux")]
fn filter_app_dir_paths(command: &mut CommandBuilder, key: &str, app_dir: &Path) {
    let Some(value) = command.get_env(key).map(OsStr::to_os_string) else {
        return;
    };
    match vibex_core::process_environment::retain_host_paths(&value, app_dir) {
        // Nothing mount-local: the inherited value stays exactly as it was.
        None => {}
        // Every entry was mount-local: an empty path list would resolve to the
        // current directory, so the variable goes instead.
        Some(retained) if retained.is_empty() => {
            command.env_remove(key);
        }
        Some(retained) => {
            command.env(key, retained);
        }
    }
}

fn shell_title(shell: &str) -> String {
    Path::new(shell)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(shell)
        .to_string()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PtySmokeResult {
    pub command: String,
    pub output: String,
    pub resized: bool,
    pub marker_seen: bool,
}

pub fn run_pty_smoke() -> VibexResult<PtySmokeResult> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|err| {
            VibexError::process("pty_open_failed", "failed to open PTY")
                .with_diagnostic("error", err.to_string())
        })?;

    let command = smoke_command();
    let command_label = command_label();
    let mut child = pair.slave.spawn_command(command).map_err(|err| {
        VibexError::process("pty_spawn_failed", "failed to spawn PTY command")
            .with_diagnostic("error", err.to_string())
    })?;

    pair.master
        .resize(PtySize {
            rows: 30,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|err| {
            VibexError::process("pty_resize_failed", "failed to resize PTY")
                .with_diagnostic("error", err.to_string())
        })?;

    let mut reader = pair.master.try_clone_reader().map_err(|err| {
        VibexError::process("pty_reader_failed", "failed to clone PTY reader")
            .with_diagnostic("error", err.to_string())
    })?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut output = String::new();
        let mut buf = [0_u8; 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(count) => {
                    output.push_str(&String::from_utf8_lossy(&buf[..count]));
                    if output.contains(MARKER) {
                        let _ = tx.send(output);
                        return;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(output);
    });

    child.wait().map_err(|err| {
        VibexError::process("pty_wait_failed", "failed waiting for PTY command")
            .with_diagnostic("error", err.to_string())
    })?;

    let output = rx.recv_timeout(Duration::from_secs(5)).map_err(|err| {
        VibexError::process("pty_read_timeout", "timed out reading PTY output")
            .with_diagnostic("error", err.to_string())
    })?;
    let marker_seen = output.contains(MARKER);
    if !marker_seen {
        return Err(VibexError::process(
            "pty_marker_missing",
            "PTY command completed but expected marker was not captured",
        )
        .with_diagnostic("output", output.trim()));
    }

    Ok(PtySmokeResult {
        command: command_label,
        output: output.trim().to_string(),
        resized: true,
        marker_seen,
    })
}

fn smoke_command() -> CommandBuilder {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = CommandBuilder::new("cmd.exe");
        cmd.arg("/C");
        cmd.arg(format!("echo {MARKER}"));
        cmd
    }

    #[cfg(not(target_os = "windows"))]
    {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.arg("-lc");
        cmd.arg(format!("printf {MARKER}"));
        cmd
    }
}

fn command_label() -> String {
    #[cfg(target_os = "windows")]
    {
        format!("cmd.exe /C echo {MARKER}")
    }

    #[cfg(not(target_os = "windows"))]
    {
        format!("/bin/sh -lc 'printf {MARKER}'")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The crate imports `OsStr` for Linux alone, while the environment
    // assertions below run on every platform.
    use std::ffi::OsStr;

    #[cfg(unix)]
    #[test]
    fn kill_retaining_keeps_output_and_exit_status_readable() {
        let manager = TerminalManager::new();
        let root = std::env::temp_dir();
        let session = manager
            .create_command(
                &root,
                TerminalCommandRequest {
                    workspace_id: WorkspaceId::new(),
                    title: None,
                    command: "sleep".to_string(),
                    args: vec!["30".to_string()],
                    cwd: Some(root.to_string_lossy().into_owned()),
                    env: Vec::new(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();

        manager.kill_retaining(&session.id).unwrap();

        // ACP kill does not release: output and the exit status stay
        // available until the agent calls release explicitly.
        manager.snapshot(&session.id).unwrap();
        let mut exit_status = None;
        for _ in 0..200 {
            if let Some(status) = manager.process_exit_status(&session.id).unwrap() {
                exit_status = Some(status);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(exit_status.is_some(), "killed child should report an exit");

        manager.release(&session.id).unwrap();
        assert_eq!(
            manager.snapshot(&session.id).unwrap_err().code,
            "terminal_not_found"
        );
    }

    /// Locate an interpreter for the signal-handling fixtures. Shell `trap`
    /// is not dependable here: several `sh` implementations still exit when a
    /// signal arrives while they wait on a foreground child.
    #[cfg(unix)]
    fn fixture_python() -> Option<String> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|directory| directory.join("python3"))
            .find(|candidate| candidate.is_file())
            .map(|candidate| candidate.display().to_string())
    }

    /// Spawn the fixture and wait for it to announce that its signal
    /// handlers are installed. Killing before that would measure the race, not
    /// the escalation.
    #[cfg(unix)]
    fn spawn_signal_ignoring_terminal(
        manager: &TerminalManager,
        program: &str,
        script: String,
    ) -> TerminalSession {
        let root = std::env::temp_dir();
        let session = manager
            .create_command(
                &root,
                TerminalCommandRequest {
                    workspace_id: WorkspaceId::new(),
                    title: None,
                    command: program.to_string(),
                    args: vec!["-c".to_string(), script],
                    cwd: Some(root.to_string_lossy().into_owned()),
                    env: Vec::new(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
        for _ in 0..300 {
            let ready = manager
                .snapshot(&session.id)
                .map(|snapshot| {
                    snapshot
                        .chunks
                        .iter()
                        .any(|chunk| chunk.data.contains("ready"))
                })
                .unwrap_or(false);
            if ready {
                return session;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("signal fixture never reported readiness");
    }

    /// The underlying PTY child killer only sends SIGHUP to the leader and has
    /// no escalation, so a child ignoring both signals used to survive
    /// `terminal/kill` outright.
    #[cfg(unix)]
    #[test]
    fn kill_escalates_to_sigkill_when_termination_signals_are_ignored() {
        let Some(python) = fixture_python() else {
            eprintln!("skipping escalation test: python3 not found on PATH");
            return;
        };
        let manager = TerminalManager::new();
        let session = spawn_signal_ignoring_terminal(
            &manager,
            &python,
            "import signal, time\n\
             signal.signal(signal.SIGTERM, signal.SIG_IGN)\n\
             signal.signal(signal.SIGHUP, signal.SIG_IGN)\n\
             print('ready', flush=True)\n\
             time.sleep(600)\n"
                .to_string(),
        );

        let killed = manager.kill_retaining(&session.id).unwrap();
        assert_ne!(
            killed.status,
            TerminalStatus::Running,
            "a signal-ignoring child must still be reaped by the escalation"
        );
        let status = manager
            .process_exit_status(&session.id)
            .unwrap()
            .expect("the escalated kill must produce an exit status");
        let signal = status.signal.unwrap_or_default();
        assert!(
            signal.to_ascii_lowercase().contains("kill"),
            "escalation must end in SIGKILL, saw {signal:?}"
        );
        manager.release(&session.id).unwrap();
    }

    /// A descendant that ignores SIGHUP is never reached by the leader's own
    /// teardown; only signalling the process group sweeps it.
    #[cfg(unix)]
    #[test]
    fn kill_sweeps_descendants_that_ignore_the_leader_teardown() {
        let Some(python) = fixture_python() else {
            eprintln!("skipping descendant sweep test: python3 not found on PATH");
            return;
        };
        let manager = TerminalManager::new();
        let marker = std::env::temp_dir().join(format!(
            "vibex-terminal-kill-{}-{}.pid",
            std::process::id(),
            unix_timestamp_ms()
        ));
        let _ = std::fs::remove_file(&marker);
        let session = spawn_signal_ignoring_terminal(
            &manager,
            &python,
            format!(
                "import os, signal, time\n\
                 if os.fork() == 0:\n\
                 \x20   signal.signal(signal.SIGHUP, signal.SIG_IGN)\n\
                 \x20   open({marker:?}, 'w').write(str(os.getpid()))\n\
                 \x20   time.sleep(600)\n\
                 else:\n\
                 \x20   print('ready', flush=True)\n\
                 \x20   time.sleep(600)\n",
                marker = marker.display().to_string()
            ),
        );

        let descendant = (|| {
            for _ in 0..300 {
                if let Ok(contents) = std::fs::read_to_string(&marker)
                    && let Ok(pid) = contents.trim().parse::<i32>()
                {
                    return Some(pid);
                }
                thread::sleep(Duration::from_millis(10));
            }
            None
        })()
        .expect("the descendant must report its pid");

        manager.kill_retaining(&session.id).unwrap();

        let swept = (0..300).any(|_| {
            // SAFETY: signal 0 only probes for existence.
            if unsafe { libc::kill(descendant, 0) } != 0 {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
            false
        });
        if !swept {
            // SAFETY: reap the leak so the test run does not strand it.
            unsafe { libc::kill(descendant, libc::SIGKILL) };
        }
        let _ = std::fs::remove_file(&marker);
        assert!(swept, "killing the terminal must sweep its descendants");
        manager.release(&session.id).unwrap();
    }

    #[test]
    fn pty_smoke_captures_marker() {
        let result = run_pty_smoke().unwrap();
        assert!(result.marker_seen);
        assert!(result.output.contains(MARKER));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn terminal_environment_removes_appimage_runtime_overrides() {
        let app_dir = Path::new("/tmp/.mount_vibex-test");
        let mut command = CommandBuilder::new("/bin/sh");
        command.env("APPDIR", app_dir);
        command.env("APPIMAGE", "/tmp/vibex.AppImage");
        command.env(
            "PATH",
            "/tmp/.mount_vibex-test/usr/bin:/home/test/.local/bin:/usr/bin",
        );
        command.env(
            "LD_LIBRARY_PATH",
            "/tmp/.mount_vibex-test/usr/lib:/opt/host/lib",
        );
        command.env("PYTHONHOME", "/tmp/.mount_vibex-test/usr");
        command.env("PYTHONPATH", "/tmp/.mount_vibex-test/usr/share/pyshared");
        command.env("PYTHONDONTWRITEBYTECODE", "1");
        command.env("VIBEX_TEST_SENTINEL", "preserved");

        sanitize_terminal_environment(&mut command);

        assert_eq!(
            command.get_env("PATH"),
            Some(OsStr::new("/home/test/.local/bin:/usr/bin"))
        );
        assert_eq!(
            command.get_env("LD_LIBRARY_PATH"),
            Some(OsStr::new("/opt/host/lib"))
        );
        for key in [
            "APPDIR",
            "APPIMAGE",
            "PYTHONHOME",
            "PYTHONPATH",
            "PYTHONDONTWRITEBYTECODE",
        ] {
            assert_eq!(command.get_env(key), None, "{key} should not leak");
        }
        assert_eq!(
            command.get_env("VIBEX_TEST_SENTINEL"),
            Some(OsStr::new("preserved"))
        );
    }

    /// A child of this PTY draws into a cell-only emulator, so it must not be
    /// told it has a graphics terminal.
    ///
    /// The case this exists for: the reader runs the desktop inside kitty, opens
    /// a terminal tab, and starts the TUI there. The tab inherits kitty's
    /// identity, the TUI believes it can place brand marks as pictures, and
    /// every mark — the new-session sentence's, the composer's, the session
    /// list's — comes out as blank cells because the emulator drops the APC.
    #[test]
    fn a_pty_child_is_not_told_it_has_a_graphics_terminal() {
        let mut command = CommandBuilder::new("/bin/sh");
        command.env("TERM", "xterm-kitty");
        command.env("KITTY_WINDOW_ID", "1");
        command.env("KITTY_PUBLIC_KEY", "1:abc");
        command.env("TERM_PROGRAM", "iTerm.app");
        command.env("LC_TERMINAL", "WezTerm");
        command.env("WT_SESSION", "session");
        command.env("VIBEX_TUI_IMAGE", "kitty");
        command.env("COLORTERM", "truecolor");
        command.env("VIBEX_TEST_SENTINEL", "preserved");

        declare_pty_terminal_environment(&mut command);

        assert_eq!(
            command.get_env("TERM"),
            Some(OsStr::new("xterm-256color")),
            "a cell-only emulator must not claim the outer terminal's name"
        );
        assert_eq!(
            command.get_env("VIBEX_TUI_IMAGE"),
            Some(OsStr::new("off")),
            "the TUI's own override is the one variable this sets, not clears"
        );
        for key in [
            "KITTY_WINDOW_ID",
            "KITTY_PUBLIC_KEY",
            "TERM_PROGRAM",
            "LC_TERMINAL",
            "WT_SESSION",
        ] {
            assert_eq!(
                command.get_env(key),
                None,
                "{key} describes the outer terminal, not this PTY"
            );
        }
        // Colour does survive the emulator, and so does everything the reader
        // exported for their own reasons. The reader's `COLORTERM` is left as it
        // was; an unset one is filled in, because `xterm-256color` alone would
        // drop the client to the 256-colour cube.
        assert_eq!(command.get_env("COLORTERM"), Some(OsStr::new("truecolor")));
        assert_eq!(
            command.get_env("VIBEX_TEST_SENTINEL"),
            Some(OsStr::new("preserved"))
        );
    }

    #[test]
    fn a_pty_child_gets_a_colour_tier_its_plain_name_would_hide() {
        let mut command = CommandBuilder::new("/bin/sh");
        command.env("TERM", "xterm-kitty");

        declare_pty_terminal_environment(&mut command);

        assert_eq!(
            command.get_env("COLORTERM"),
            Some(OsStr::new("truecolor")),
            "a cell emulator draws 24-bit, whatever its TERM name spells"
        );
    }

    /// The same claim, measured through a real child rather than a builder: the
    /// shell spawned in a tab must agree with what the emulator will draw.
    ///
    /// The request deliberately asks for the outer terminal's identity, which is
    /// what an integration that hard-codes its own spawn environment does. The
    /// declaration is applied after the caller's variables for exactly this
    /// case, so the child must still report a cell terminal.
    #[cfg(unix)]
    #[test]
    fn a_spawned_shell_reports_a_cell_terminal_to_its_programs() {
        let manager = TerminalManager::new();
        let session = manager
            .create_command(
                std::env::temp_dir(),
                TerminalCommandRequest {
                    workspace_id: WorkspaceId::new(),
                    title: None,
                    command: "sh".to_string(),
                    args: vec![
                        "-c".to_string(),
                        // Print the three values the declaration is about, then
                        // the two names it must have cleared.
                        "printf 'term=%s colorterm=%s image=%s program=%s kitty=%s\\n' \
                         \"$TERM\" \"$COLORTERM\" \"$VIBEX_TUI_IMAGE\" \
                         \"${TERM_PROGRAM:-}\" \"${KITTY_WINDOW_ID:-}\""
                            .to_string(),
                    ],
                    cwd: Some(std::env::temp_dir().display().to_string()),
                    env: vec![
                        ("TERM".to_string(), "xterm-kitty".to_string()),
                        ("TERM_PROGRAM".to_string(), "iTerm.app".to_string()),
                        ("KITTY_WINDOW_ID".to_string(), "1".to_string()),
                        ("VIBEX_TUI_IMAGE".to_string(), "kitty".to_string()),
                    ],
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();

        let mut output = String::new();
        for _ in 0..300 {
            output = manager
                .snapshot(&session.id)
                .map(|snapshot| {
                    snapshot
                        .chunks
                        .iter()
                        .map(|chunk| chunk.data.as_str())
                        .collect()
                })
                .unwrap_or_default();
            if output.contains("kitty=") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = manager.release(&session.id);

        assert!(
            output.contains("term=xterm-256color"),
            "the child was not told what the emulator is: {output:?}"
        );
        assert!(
            output.contains("image=off"),
            "the client's picture override did not reach the child: {output:?}"
        );
        assert!(
            output.contains("program= kitty="),
            "a caller-supplied graphics claim reached the child: {output:?}"
        );
    }

    /// The probe is answered over a real PTY, not only through the filter.
    ///
    /// A program that reports its own state only does so once a terminal
    /// answers, so this measures the handshake end to end: a child writes the
    /// probe, and what comes back on its stdin has to be the reply. Measuring
    /// the filter alone would pass even if the reader thread never installed
    /// it.
    #[cfg(unix)]
    #[test]
    fn a_spawned_child_has_its_status_probe_answered() {
        let manager = TerminalManager::new();
        let session = manager
            .create_command(
                std::env::temp_dir(),
                TerminalCommandRequest {
                    workspace_id: WorkspaceId::new(),
                    title: None,
                    command: "sh".to_string(),
                    args: vec![
                        "-c".to_string(),
                        // Ask, then read exactly the reply and dump it as hex.
                        // The reply is byte-identical to the question, so a
                        // readable echo would prove nothing; the dump is what
                        // only an answered probe can produce. The terminal has
                        // to leave canonical mode first: the reply has no
                        // newline, so the line discipline would otherwise hold
                        // it back forever.
                        "stty -echo -icanon min 1 time 0; \
                         printf '\\033]7501;?\\033\\\\'; \
                         dd bs=1 count=10 2>/dev/null | od -An -tx1 | tr -d '\\n'"
                            .to_string(),
                    ],
                    cwd: Some(std::env::temp_dir().display().to_string()),
                    env: Vec::new(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();

        let mut output = String::new();
        for _ in 0..300 {
            output = manager
                .snapshot(&session.id)
                .map(|snapshot| {
                    snapshot
                        .chunks
                        .iter()
                        .map(|chunk| chunk.data.as_str())
                        .collect()
                })
                .unwrap_or_default();
            if output.len() > 8 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = manager.release(&session.id);

        // The reply is the probe echoed back, so the child's own dump of what
        // it read from stdin has to show the introducer and the question.
        let hex = output
            .split_whitespace()
            .filter(|token| token.len() == 2 && token.chars().all(|c| c.is_ascii_hexdigit()))
            .map(|token| u8::from_str_radix(token, 16).expect("two hex digits"))
            .collect::<Vec<_>>();
        assert!(
            hex.starts_with(&[0x1b, b']', b'7', b'5', b'0', b'1', b';', b'?']),
            "the child's status probe went unanswered: {output:?} ({hex:?})"
        );
    }

    #[test]
    fn compatibility_responder_answers_primary_device_attributes() {
        let mut responder = TerminalCompatibilityResponder::default();
        let mut response = Vec::new();

        let output = responder.filter(b"before\x1b[cafter", &mut response);

        assert_eq!(output, b"beforeafter");
        assert_eq!(response, PRIMARY_DEVICE_ATTRIBUTES_RESPONSE);
        assert!(responder.flush().is_empty());
    }

    #[test]
    fn compatibility_responder_answers_split_primary_device_attributes() {
        let mut responder = TerminalCompatibilityResponder::default();
        let mut response = Vec::new();

        let first_output = responder.filter(b"before\x1b[", &mut response);
        let second_output = responder.filter(b"0cafter", &mut response);

        assert_eq!(first_output, b"before");
        assert_eq!(second_output, b"after");
        assert_eq!(response, PRIMARY_DEVICE_ATTRIBUTES_RESPONSE);
        assert!(responder.flush().is_empty());
    }

    /// A program that reports its own state asks first, and stays silent when
    /// nobody answers.
    ///
    /// This is the handshake that makes OSC 7501 usable at all: Claude Code
    /// emits `ESC ] 7501 ; ? ESC \\` on startup and sends no state report if
    /// the terminal does not echo the query back. Parsing reports without
    /// answering the probe is a terminal that never receives one.
    #[test]
    fn compatibility_responder_answers_the_program_status_probe() {
        let mut responder = TerminalCompatibilityResponder::default();
        let mut response = Vec::new();

        let output = responder.filter(b"before\x1b]7501;?\x1b\\after", &mut response);

        assert_eq!(output, b"beforeafter");
        assert_eq!(response, vibex_terminal_ui::PROGRAM_STATUS_PROBE_REPLY);
        assert!(responder.flush().is_empty());
    }

    /// Both terminator spellings ask the same question.
    #[test]
    fn compatibility_responder_answers_a_bel_terminated_probe() {
        let mut responder = TerminalCompatibilityResponder::default();
        let mut response = Vec::new();

        responder.filter(b"\x1b]7501;?\x07", &mut response);

        assert_eq!(response, vibex_terminal_ui::PROGRAM_STATUS_PROBE_REPLY);
    }

    /// The probe can land on a read boundary like any other sequence.
    #[test]
    fn compatibility_responder_answers_a_split_probe() {
        let mut responder = TerminalCompatibilityResponder::default();
        let mut response = Vec::new();

        let first_output = responder.filter(b"before\x1b]75", &mut response);
        let second_output = responder.filter(b"01;?\x1b\\after", &mut response);

        assert_eq!(first_output, b"before");
        assert_eq!(second_output, b"after");
        assert_eq!(response, vibex_terminal_ui::PROGRAM_STATUS_PROBE_REPLY);
        assert!(responder.flush().is_empty());
    }

    /// A state report is a program talking to the terminal, not to the reader:
    /// it must reach the screen's parser untouched and draw nothing.
    #[test]
    fn compatibility_responder_passes_a_state_report_through() {
        let mut responder = TerminalCompatibilityResponder::default();
        let mut response = Vec::new();

        let report = b"\x1b]7501;state=working:app=claude-code\x1b\\";
        let output = responder.filter(b"before", &mut response);
        assert_eq!(output, b"before");
        let output = responder.filter(report, &mut response);

        assert_eq!(output, report);
        assert!(response.is_empty());
        assert!(responder.flush().is_empty());
    }

    #[test]
    fn compatibility_responder_preserves_other_escape_sequences() {
        let mut responder = TerminalCompatibilityResponder::default();
        let mut response = Vec::new();

        let first_output = responder.filter(b"\x1b[", &mut response);
        let second_output = responder.filter(b"?25h", &mut response);

        assert!(first_output.is_empty());
        assert_eq!(second_output, b"\x1b[?25h");
        assert!(response.is_empty());
        assert!(responder.flush().is_empty());
    }

    #[test]
    fn shell_command_ignores_outer_whitespace() {
        assert_eq!(normalize_shell("  shell  "), "shell");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_shell_command_ignores_outer_quotes() {
        assert_eq!(
            normalize_shell(r#""C:\Windows\System32\cmd.exe""#),
            r#"C:\Windows\System32\cmd.exe"#
        );
    }

    #[test]
    fn terminal_manager_captures_output_and_kills_session() {
        let manager = TerminalManager::new();
        let workspace_id = WorkspaceId::new();
        let session = manager
            .create(
                std::env::temp_dir(),
                TerminalCreateRequest {
                    workspace_id: workspace_id.clone(),
                    title: Some("test".to_string()),
                    shell: Some(default_shell()),
                    cwd: None,
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
        manager
            .write(&TerminalWriteRequest {
                terminal_id: session.id.clone(),
                data: terminal_marker_input(),
            })
            .unwrap();
        let mut marker_seen = false;
        let mut observed_output = String::new();
        let mut observed_status = TerminalStatus::Running;
        for _ in 0..20 {
            let snapshot = manager.snapshot(&session.id).unwrap();
            observed_output = snapshot
                .chunks
                .iter()
                .map(|chunk| chunk.data.as_str())
                .collect();
            observed_status = snapshot.session.status;
            marker_seen = observed_output.contains(MARKER);
            if marker_seen {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if !marker_seen {
            let _ = manager.kill(&session.id);
        }
        assert!(
            marker_seen,
            "terminal status {observed_status:?}, output {observed_output:?}"
        );
        assert_eq!(
            observed_status,
            TerminalStatus::Running,
            "interactive shell exited after one command: {observed_output:?}"
        );
        let resized = manager
            .resize(&TerminalResizeRequest {
                terminal_id: session.id.clone(),
                rows: 30,
                cols: 100,
            })
            .unwrap();
        assert_eq!(resized.rows, 30);
        let killed = manager.kill(&session.id).unwrap();
        assert_eq!(killed.status, TerminalStatus::Killed);
    }

    #[cfg(unix)]
    #[test]
    fn one_terminal_runtime_lock_does_not_block_another_terminal() {
        let manager = TerminalManager::new();
        let workspace_id = WorkspaceId::new();
        let create_terminal = || {
            manager
                .create_command(
                    std::env::temp_dir(),
                    TerminalCommandRequest {
                        workspace_id: workspace_id.clone(),
                        title: None,
                        command: "sh".to_string(),
                        args: vec!["-c".to_string(), "sleep 5".to_string()],
                        cwd: Some(std::env::temp_dir().display().to_string()),
                        env: Vec::new(),
                        rows: 24,
                        cols: 80,
                    },
                )
                .unwrap()
        };
        let first = create_terminal();
        let second = create_terminal();
        let first_handle = manager.runtime_handle(&first.id).unwrap();
        let first_runtime = lock_runtime(&first_handle).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let other_manager = manager.clone();
        let second_id = second.id.clone();
        let worker = std::thread::spawn(move || {
            sender.send(other_manager.snapshot(&second_id)).unwrap();
        });

        receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("a locked terminal must not block another terminal")
            .unwrap();
        drop(first_runtime);
        worker.join().unwrap();
        manager.kill(&first.id).unwrap();
        manager.kill(&second.id).unwrap();
    }

    #[cfg(target_os = "windows")]
    fn terminal_marker_input() -> String {
        format!("echo {MARKER}\r")
    }

    #[cfg(not(target_os = "windows"))]
    fn terminal_marker_input() -> String {
        format!("printf {MARKER}\n")
    }

    #[test]
    fn terminal_command_debug_redacts_argument_and_environment_values() {
        let request = TerminalCommandRequest {
            workspace_id: WorkspaceId::new(),
            title: Some("auth".to_string()),
            command: "agent".to_string(),
            args: vec!["--token=secret-argument".to_string()],
            cwd: Some("/private/auth-workspace".to_string()),
            env: vec![("API_KEY".to_string(), "secret-environment".to_string())],
            rows: 24,
            cols: 80,
        };
        let debug = format!("{request:?}");
        assert!(debug.contains("argument_count: 1"));
        assert!(debug.contains("API_KEY"));
        assert!(!debug.contains("secret-argument"));
        assert!(!debug.contains("secret-environment"));
        assert!(!debug.contains("/private/auth-workspace"));
    }

    #[cfg(unix)]
    #[test]
    fn explicit_terminal_command_passes_metacharacters_as_literal_arguments() {
        let manager = TerminalManager::new();
        let session = manager
            .create_command(
                std::env::temp_dir(),
                TerminalCommandRequest {
                    workspace_id: WorkspaceId::new(),
                    title: Some("literal argument".to_string()),
                    command: "printf".to_string(),
                    args: vec!["%s".to_string(), "literal;echo-injected".to_string()],
                    cwd: Some(std::env::temp_dir().display().to_string()),
                    env: Vec::new(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();

        for _ in 0..40 {
            let snapshot = manager.snapshot(&session.id).unwrap();
            let output = snapshot
                .chunks
                .iter()
                .map(|chunk| chunk.data.as_str())
                .collect::<String>();
            if output.contains("literal;echo-injected") {
                assert_eq!(output, "literal;echo-injected");
                assert!(manager.process_exit_status(&session.id).unwrap().is_some());
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("explicit command output was not captured");
    }

    #[cfg(unix)]
    #[test]
    fn explicit_terminal_commands_are_not_persisted_on_shutdown() {
        let manager = TerminalManager::new();
        let session = manager
            .create_command(
                std::env::temp_dir(),
                TerminalCommandRequest {
                    workspace_id: WorkspaceId::new(),
                    title: Some("ephemeral command".to_string()),
                    command: "sh".to_string(),
                    args: vec!["-c".to_string(), "sleep 5".to_string()],
                    cwd: Some(std::env::temp_dir().display().to_string()),
                    env: Vec::new(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();

        let shell_switch = manager
            .switch_shell(&TerminalSwitchShellRequest {
                terminal_id: session.id,
                shell: "sh".to_string(),
            })
            .unwrap_err();
        assert_eq!(shell_switch.code, "terminal_shell_switch_unsupported");

        let shutdown = manager.shutdown_all().unwrap();
        assert!(shutdown.sessions.is_empty());
        assert!(shutdown.failures.is_empty());
    }

    /// The runtime's dev-server detector sees output as it arrives, before any
    /// of it is interpreted as terminal control sequences.
    #[test]
    fn the_output_observer_sees_raw_bytes_as_they_arrive() {
        let buffer = Arc::new(Mutex::new(TerminalBuffer {
            chunks: VecDeque::new(),
            next_sequence: 1,
            capacity: 1,
            raw: Some(RawTerminalBuffer {
                chunks: VecDeque::new(),
                next_sequence: 1,
                retained_bytes: 0,
                capacity_bytes: MIN_RAW_OBSERVATION_CAPACITY,
                dropped_chunks: 0,
            }),
        }));
        let seen: Arc<Mutex<Vec<(TerminalId, WorkspaceId, String)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let observer_seen = Arc::clone(&seen);
        let observer: TerminalOutputObserver = Arc::new(move |terminal_id, workspace_id, bytes| {
            observer_seen.lock().unwrap().push((
                terminal_id.clone(),
                workspace_id.clone(),
                String::from_utf8_lossy(bytes).to_string(),
            ));
        });
        let writer: Arc<Mutex<PtyWriter>> = Arc::new(Mutex::new(Box::new(std::io::sink())));
        let terminal_id = TerminalId::new();
        let workspace_id = WorkspaceId::new();

        spawn_reader_thread(
            terminal_id.clone(),
            workspace_id.clone(),
            1,
            Box::new(std::io::Cursor::new(
                b"\x1b[32m  Local:   http://127.0.0.1:5173/\x1b[0m\n".to_vec(),
            )),
            Arc::downgrade(&writer),
            buffer,
            Arc::new(Mutex::new(Some(observer))),
            Arc::new(Mutex::new(HashMap::new())),
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some((seen_terminal, seen_workspace, text)) = seen.lock().unwrap().first() {
                assert_eq!(seen_terminal, &terminal_id);
                assert_eq!(seen_workspace, &workspace_id);
                assert!(
                    text.contains("http://127.0.0.1:5173/"),
                    "the raw bytes reach the observer: {text:?}"
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the observer is called from the reader thread"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn raw_observation_is_opt_in_and_preserves_non_utf8_bytes() {
        let buffer = Arc::new(Mutex::new(TerminalBuffer {
            chunks: VecDeque::new(),
            next_sequence: 1,
            capacity: 1,
            raw: Some(RawTerminalBuffer {
                chunks: VecDeque::new(),
                next_sequence: 1,
                retained_bytes: 0,
                capacity_bytes: MIN_RAW_OBSERVATION_CAPACITY,
                dropped_chunks: 0,
            }),
        }));

        push_raw_output(&buffer, b"valid\xff\xfe");

        let buffer = buffer.lock().unwrap();
        let raw = buffer.raw.as_ref().unwrap();
        assert_eq!(raw.retained_bytes, 7);
        assert_eq!(raw.chunks[0].data, b"valid\xff\xfe");
        assert_eq!(raw.dropped_chunks, 0);
    }

    #[test]
    fn raw_observation_evicts_whole_chunks_at_its_byte_bound() {
        let buffer = Arc::new(Mutex::new(TerminalBuffer {
            chunks: VecDeque::new(),
            next_sequence: 1,
            capacity: 1,
            raw: Some(RawTerminalBuffer {
                chunks: VecDeque::new(),
                next_sequence: 1,
                retained_bytes: 0,
                capacity_bytes: 6,
                dropped_chunks: 0,
            }),
        }));

        push_raw_output(&buffer, b"abcd");
        push_raw_output(&buffer, b"efgh");

        let buffer = buffer.lock().unwrap();
        let raw = buffer.raw.as_ref().unwrap();
        assert_eq!(raw.retained_bytes, 4);
        assert_eq!(raw.chunks.len(), 1);
        assert_eq!(raw.chunks[0].sequence, 2);
        assert_eq!(raw.dropped_chunks, 1);
    }

    #[test]
    fn raw_observation_rejects_a_chunk_larger_than_its_byte_bound() {
        let buffer = Arc::new(Mutex::new(TerminalBuffer {
            chunks: VecDeque::new(),
            next_sequence: 1,
            capacity: 1,
            raw: Some(RawTerminalBuffer {
                chunks: VecDeque::new(),
                next_sequence: 1,
                retained_bytes: 0,
                capacity_bytes: 4,
                dropped_chunks: 0,
            }),
        }));

        push_raw_output(&buffer, b"oversized");

        let buffer = buffer.lock().unwrap();
        let raw = buffer.raw.as_ref().unwrap();
        assert_eq!(raw.retained_bytes, 0);
        assert!(raw.chunks.is_empty());
        assert_eq!(raw.dropped_chunks, 1);
    }

    #[test]
    fn incremental_raw_snapshot_clones_only_unconsumed_chunks_and_preserves_rebuilds() {
        let raw = RawTerminalBuffer {
            chunks: VecDeque::from([
                TerminalRawOutputChunk {
                    sequence: 2,
                    data: b"old".to_vec(),
                },
                TerminalRawOutputChunk {
                    sequence: 3,
                    data: b"new".to_vec(),
                },
            ]),
            next_sequence: 4,
            retained_bytes: 6,
            capacity_bytes: MIN_RAW_OBSERVATION_CAPACITY,
            dropped_chunks: 1,
        };

        let (none, none_bytes) = raw_chunks_from(&raw, 4);
        assert!(none.is_empty());
        assert_eq!(none_bytes, 0);

        let (incremental, incremental_bytes) = raw_chunks_from(&raw, 3);
        assert_eq!(incremental.len(), 1);
        assert_eq!(incremental[0].sequence, 3);
        assert_eq!(incremental_bytes, 3);

        for missing_or_restarted in [1, 5] {
            let (rebuild, rebuild_bytes) = raw_chunks_from(&raw, missing_or_restarted);
            assert_eq!(rebuild.len(), 2);
            assert_eq!(rebuild_bytes, raw.retained_bytes);
        }
    }

    #[cfg(unix)]
    #[test]
    fn kill_cleans_up_output_tap_and_reaps_killed_child() {
        let manager = TerminalManager::new();
        let session = manager
            .create_command(
                std::env::temp_dir(),
                TerminalCommandRequest {
                    workspace_id: WorkspaceId::new(),
                    title: None,
                    command: "/bin/sh".to_string(),
                    args: vec![
                        "-c".to_string(),
                        "trap '' HUP; printf ready; read dummy".to_string(),
                    ],
                    cwd: Some(std::env::temp_dir().display().to_string()),
                    env: Vec::new(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();

        for _ in 0..300 {
            let ready = manager
                .snapshot(&session.id)
                .map(|snap| snap.chunks.iter().any(|chunk| chunk.data.contains("ready")))
                .unwrap_or(false);
            if ready {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        manager.set_output_tap(&session.id, Arc::new(|_, _| {}));
        assert!(
            manager
                .output_taps
                .lock()
                .unwrap()
                .contains_key(&session.id)
        );

        let pid = {
            let handle = manager.runtime_handle(&session.id).unwrap();
            let runtime = lock_runtime(&handle).unwrap();
            runtime.child.process_id().expect("child pid") as i32
        };

        let killed = manager.kill(&session.id).unwrap();
        assert_eq!(killed.status, TerminalStatus::Killed);
        assert!(
            !manager
                .output_taps
                .lock()
                .unwrap()
                .contains_key(&session.id),
            "kill must remove the terminal's output_taps entry"
        );

        // Once reaped by waitpid, the PID no longer exists even as a zombie.
        // SAFETY: signal 0 only probes process existence.
        let probe = unsafe { libc::kill(pid, 0) };
        assert_eq!(
            probe, -1,
            "killed child pid {pid} should be reaped with no zombie lingering"
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }

    #[cfg(unix)]
    #[test]
    fn reader_eof_cleans_up_tap_while_switch_shell_preserves_active_tap() {
        let manager = TerminalManager::new();

        // 1. Natural process exit / EOF must clean up the terminal's tap.
        let short_lived = manager
            .create_command(
                std::env::temp_dir(),
                TerminalCommandRequest {
                    workspace_id: WorkspaceId::new(),
                    title: None,
                    command: "/bin/sh".to_string(),
                    args: vec!["-c".to_string(), "sleep 0.1; printf bye".to_string()],
                    cwd: Some(std::env::temp_dir().display().to_string()),
                    env: Vec::new(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
        manager.set_output_tap(&short_lived.id, Arc::new(|_, _| {}));
        assert!(
            manager
                .output_taps
                .lock()
                .unwrap()
                .contains_key(&short_lived.id)
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        while manager
            .output_taps
            .lock()
            .unwrap()
            .contains_key(&short_lived.id)
        {
            assert!(
                Instant::now() < deadline,
                "output_taps entry should be cleaned up after PTY reader EOF"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let _ = manager.release(&short_lived.id);

        // 2. switch_shell respawns the same TerminalId and must preserve its active tap.
        let interactive = manager
            .create(
                std::env::temp_dir(),
                TerminalCreateRequest {
                    workspace_id: WorkspaceId::new(),
                    title: Some("switch-test".to_string()),
                    shell: Some("/bin/sh".to_string()),
                    cwd: None,
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
        let seen_after_switch = Arc::new(Mutex::new(String::new()));
        let tap_sink = Arc::clone(&seen_after_switch);
        manager.set_output_tap(
            &interactive.id,
            Arc::new(move |_, bytes| {
                tap_sink
                    .lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(bytes));
            }),
        );

        manager
            .switch_shell(&TerminalSwitchShellRequest {
                terminal_id: interactive.id.clone(),
                shell: "/bin/sh".to_string(),
            })
            .unwrap();
        assert!(
            manager
                .output_taps
                .lock()
                .unwrap()
                .contains_key(&interactive.id),
            "switch_shell must keep the active output tap registered"
        );

        manager
            .write(&TerminalWriteRequest {
                terminal_id: interactive.id.clone(),
                data: "printf post-switch-marker\n".to_string(),
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !seen_after_switch
            .lock()
            .unwrap()
            .contains("post-switch-marker")
        {
            assert!(
                Instant::now() < deadline,
                "preserved tap should still receive output after switch_shell"
            );
            thread::sleep(Duration::from_millis(20));
        }

        manager.kill(&interactive.id).unwrap();
        assert!(
            !manager
                .output_taps
                .lock()
                .unwrap()
                .contains_key(&interactive.id)
        );
    }

    #[test]
    fn output_callbacks_run_without_holding_observer_or_tap_locks() {
        let buffer = Arc::new(Mutex::new(TerminalBuffer {
            chunks: VecDeque::new(),
            next_sequence: 1,
            capacity: 4,
            raw: None,
        }));
        let writer: Arc<Mutex<PtyWriter>> = Arc::new(Mutex::new(Box::new(std::io::sink())));
        let terminal_id = TerminalId::new();
        let other_terminal_id = TerminalId::new();
        let workspace_id = WorkspaceId::new();

        let output_observer: Arc<Mutex<Option<TerminalOutputObserver>>> =
            Arc::new(Mutex::new(None));
        let output_taps: Arc<Mutex<HashMap<TerminalId, OutputTapEntry>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let (obs_entered_tx, obs_entered_rx) = mpsc::channel();
        let (obs_release_tx, obs_release_rx) = mpsc::channel();
        let obs_release_rx = Arc::new(Mutex::new(obs_release_rx));
        *output_observer.lock().unwrap() = Some(Arc::new(move |_, _, _| {
            let _ = obs_entered_tx.send(());
            let _ = obs_release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5));
        }));

        let (tap_entered_tx, tap_entered_rx) = mpsc::channel();
        let (tap_release_tx, tap_release_rx) = mpsc::channel();
        let tap_release_rx = Arc::new(Mutex::new(tap_release_rx));
        output_taps.lock().unwrap().insert(
            terminal_id.clone(),
            OutputTapEntry {
                tap: Arc::new(move |_, _| {
                    let _ = tap_entered_tx.send(());
                    let _ = tap_release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5));
                }),
                generation: Some(1),
            },
        );

        spawn_reader_thread(
            terminal_id.clone(),
            workspace_id,
            1,
            Box::new(std::io::Cursor::new(b"hello world\n".to_vec())),
            Arc::downgrade(&writer),
            buffer,
            Arc::clone(&output_observer),
            Arc::clone(&output_taps),
        );

        // While the observer callback is blocked, the global observer lock must be free.
        obs_entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("observer entered");
        assert!(
            output_observer.try_lock().is_ok(),
            "output_observer lock must not be held while observer callback runs"
        );
        let _ = obs_release_tx.send(());

        // While the tap callback is blocked, the global output_taps lock must be free.
        tap_entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("tap entered");
        {
            let mut taps = output_taps
                .try_lock()
                .expect("output_taps lock must not be held while tap callback runs");
            taps.insert(
                other_terminal_id.clone(),
                OutputTapEntry {
                    tap: Arc::new(|_, _| {}),
                    generation: Some(2),
                },
            );
            taps.remove(&other_terminal_id);
        }
        let _ = tap_release_tx.send(());

        // Reader finishes on Cursor EOF and removes this generation's tap entry.
        let deadline = Instant::now() + Duration::from_secs(5);
        while output_taps.lock().unwrap().contains_key(&terminal_id) {
            assert!(
                Instant::now() < deadline,
                "reader EOF should remove its generation's tap entry"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn terminal_manager_and_reader_recover_from_poisoned_mutexes() {
        let manager = TerminalManager::with_raw_observation_capacity(64, 64 * 1024);
        let sessions = Arc::clone(&manager.sessions);
        let _ = thread::spawn(move || {
            let _guard = sessions.lock().unwrap();
            panic!("poison sessions");
        })
        .join();
        let observer = Arc::clone(&manager.output_observer);
        let _ = thread::spawn(move || {
            let _guard = observer.lock().unwrap();
            panic!("poison observer");
        })
        .join();
        let taps = Arc::clone(&manager.output_taps);
        let _ = thread::spawn(move || {
            let _guard = taps.lock().unwrap();
            panic!("poison taps");
        })
        .join();

        assert!(manager.sessions.is_poisoned());
        assert!(manager.output_observer.is_poisoned());
        assert!(manager.output_taps.is_poisoned());

        let workspace_id = WorkspaceId::new();
        assert!(manager.list(&workspace_id).unwrap().is_empty());
        assert_eq!(manager.active_count(), 0);

        let terminal_id = TerminalId::new();
        let seen_obs = Arc::new(Mutex::new(Vec::<u8>::new()));
        let seen_obs_cb = Arc::clone(&seen_obs);
        manager.set_output_observer(Arc::new(move |_, _, bytes| {
            seen_obs_cb.lock().unwrap().extend_from_slice(bytes);
        }));

        let seen_tap = Arc::new(Mutex::new(Vec::<u8>::new()));
        let seen_tap_cb = Arc::clone(&seen_tap);
        manager.set_output_tap(
            &terminal_id,
            Arc::new(move |_, bytes| {
                seen_tap_cb.lock().unwrap().extend_from_slice(bytes);
            }),
        );

        let buffer = Arc::new(Mutex::new(TerminalBuffer {
            chunks: VecDeque::new(),
            next_sequence: 1,
            capacity: 8,
            raw: Some(RawTerminalBuffer {
                chunks: VecDeque::new(),
                next_sequence: 1,
                retained_bytes: 0,
                capacity_bytes: 1024,
                dropped_chunks: 0,
            }),
        }));
        let buf_poison = Arc::clone(&buffer);
        let _ = thread::spawn(move || {
            let _guard = buf_poison.lock().unwrap();
            panic!("poison buffer");
        })
        .join();
        assert!(buffer.is_poisoned());

        let writer: Arc<Mutex<PtyWriter>> = Arc::new(Mutex::new(Box::new(std::io::sink())));
        let writer_poison = Arc::clone(&writer);
        let _ = thread::spawn(move || {
            let _guard = writer_poison.lock().unwrap();
            panic!("poison writer");
        })
        .join();
        assert!(writer.is_poisoned());

        spawn_reader_thread(
            terminal_id.clone(),
            workspace_id,
            1,
            Box::new(std::io::Cursor::new(b"recovered-output\n".to_vec())),
            Arc::downgrade(&writer),
            Arc::clone(&buffer),
            Arc::clone(&manager.output_observer),
            Arc::clone(&manager.output_taps),
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let got = buffer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .chunks
                .iter()
                .map(|c| c.data.as_str())
                .collect::<String>();
            if got.contains("recovered-output") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "reader thread must recover from poisoned locks and deliver output"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(seen_obs.lock().unwrap().as_slice(), b"recovered-output\n");
        assert_eq!(seen_tap.lock().unwrap().as_slice(), b"recovered-output\n");
        manager.clear_output_tap(&terminal_id);
    }
}
