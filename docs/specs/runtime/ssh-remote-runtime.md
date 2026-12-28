# SSH and WSL Remote Runtime

The desktop can provision `vibex-server` on another host over SSH, or inside a
local WSL2 distro, and drive it as the authoritative runtime through Remote v2.
Code lives in `apps/desktop/src/ssh_connection/`; the workbench wiring is in
`apps/desktop/src/app/` (`remote_provisioning.rs`, `workbench_init.rs`, and `foundation_settings.rs`). User-facing behaviour is documented in
[docs/remote/ssh-runtime.md](../../remote/ssh-runtime.md).

## Scenario: Remote instance entry points

### 1. Scope / Trigger

- Any change that adds or renames an SSH/WSL entry point (settings, search,
  palette, Runtime Manager), restores an SSH/WSL runtime, or switches to one.

### 2. Signatures

```rust
// apps/desktop/src/app/workbench_init.rs & helpers_layout_composer.rs
VibexWorkbench::boot_remote_runtime(&self) -> Option<RegisteredRuntime>
settings_search_candidates_for_query(query, strings) -> Vec<SettingsSearchCandidate>
settings_section_for_query(query: &str) -> Option<SettingsSection>
settings_section_label(SettingsSection::Connections) -> &'static str // "Remote instances" / "远程实例"
```

### 3. Contracts

- SSH and WSL remote runtimes are always on; there is no stored preference, no
  `feature.rs` module, and no `VIBEX_SSH_REMOTE_RUNTIME` environment gate.
  `Settings → Remote instances` (`SettingsSection::Connections`) is listed in
  settings navigation, search candidates, the keyword fallback, and the command
  palette unconditionally.
- The sidebar label is `Remote instances` / `远程实例` / `遠端執行個體`; the page
  title uses the same string. The section id stays `Connections` so existing
  widget ids, test hooks, and state files keep working.
- An SSH/WSL active runtime boots and switches like any other remote runtime;
  `switch_to_runtime` goes straight to `begin_ssh_restore` /
  `begin_wsl_restore` with no refusal hint.
- Saved profiles, credentials, registry entries, and the remote runtime are
  ordinary user data and are never deleted by a build change.

### 4. Validation & Error Matrix

| Condition | Behaviour |
| --- | --- |
| active runtime is SSH/WSL at boot | remote boot, provisioning as before |
| user switches to an SSH/WSL runtime | connect/restore immediately |
| query `ssh` / `远程` / `实例` | Remote instances results from the shared candidate list |
| older state file with `sshRemoteRuntime` | loads cleanly; the retired key is ignored |

### 5. Good / Base / Bad

- Good: a new SSH entry point lists `SettingsSection::Connections` like every
  other section and reads no flag.
- Base: render paths read `self.developer(cx)` only for real Developer
  preferences.
- Bad: re-introducing a release flag around the section — see §7.

### 6. Tests Required

- `ui_state::developer_preferences_default_off_and_round_trip` — a state file
  carrying the retired `sshRemoteRuntime` key still loads, and the key is not
  written back.
- `app::tests::remote_instances_are_reachable_from_every_settings_entry_point` —
  navigation, search, palette, boot, and switch carry no flag gate; the
  Developer page has no switch.
- `app::tests::connections_section_is_discoverable_and_uses_the_profile_store` —
  the label reads `Remote instances` and the profile store wiring is intact.
- `app::tests::settings_sections_activate_while_the_workbench_is_leased` — must
  keep passing.

### 7. Wrong vs Correct

#### Wrong

```rust
fn settings_section_visible(&self, section: SettingsSection, cx: &App) -> bool {
    section != SettingsSection::Connections || feature::enabled(...) // hidden again
}
```

A release flag around the section hides it from navigation, search, and the
palette at once, and a stale Developer switch in the UI then lies about it.

#### Correct

Leave `SettingsSection::Connections` in the navigation list and in
`settings_search_candidates_for_query`, and keep activation free of workbench
reads: `open_settings` activates a section *inside* `workbench.update`, so
reading the workbench from `activate_settings_section` panics ("already being
updated").

## Scenario: Trust chain and remote command construction

### 1. Scope / Trigger

- Any new `ssh`/`wsl.exe` invocation, remote script, server start path, or
  copyable command shown to the user.

### 2. Signatures

```rust
SshCommand::for_destination(program, &SshDestination, config_path) -> VibexResult<SshCommand>
SshCommand::remote_script(&mut self, script: &str) -> VibexResult<&mut Self> // sh -s, script on stdin
// positional args pushed onto `args` after remote_script are shell-quoted by append_args
launch::LaunchConfig::new(remote_home, remote_install_root, workspace_roots, port)
```

### 3. Contracts

- Every `ssh` call carries `-o BatchMode=yes -o StrictHostKeyChecking=yes`
  and `--` before the target. No `accept-new`, no `UserKnownHostsFile=/dev/null`.
  Unknown and changed host keys are hard failures; the desktop never writes
  `known_hosts`.
- Remote work is a fixed script on stdin plus quoted positional arguments.
  Never interpolate a host, path, user, or key into the script text.
- The runtime binds `127.0.0.1:<port>` (`VIBEX_BIND_ADDR`); the tunnel is
  `-L 127.0.0.1:<local>:127.0.0.1:<remote>` with `ExitOnForwardFailure=yes`.
- **One home owns one runtime, and both port and `runtime_home` are part of the
  profile contract.** `status --json` is authoritative for the port and data
  directory a runtime actually serves, so `ensure_started` only reuses a running
  runtime when `status.is_healthy_for(profile.remote_port, &profile.runtime_home)`
  (`pid.is_some()`, matching port, matching canonical home). A running server on
  a different port or a different `runtime_home` is stopped *before* rewriting
  `runtime.env`, never adopted: adopting an old-home server leaves `pairing-code`
  emitting the new home's pinned TLS certificate while the tunnel dials the old
  home's listener (`remote_http_unreachable`). When a directory's
  `.vibex-runtime.lock` is held without a live `server-state.json`,
  `vibex-server status --json` inspects the lock owner: if a live
  `vibex-server serve` matching `config.application_id` holds it (during the
  brief startup window before `ServerStateGuard` writes `server-state.json`),
  it reports `health: "starting"` with that PID so callers keep polling;
  otherwise (for example the host's own Vibex desktop app), it reports
  `health: "locked"` with `pid: null, port: 0` instead of probing the configured
  port, and `ensure_started` / `START_SCRIPT` fail fast with
  `ssh_runtime_home_locked` (with a short startup grace window right after
  spawning a fresh server to stay compatible with older server binaries).
- The environment probe reports `port=own_runtime` when the listener on the
  probed port is this home's live runtime (never `health=locked` / `pid=null`),
  or when `runtime.pid` holds a live `vibex-server` verified by `lsof`/`ss` to
  be listening on that port (allowing self-healing if `runtime.env` already
  moved to a new home). That state is not "busy": re-adding a host or switching
  `runtime_home` can reuse the port.
- Every `serve` launch (nohup, LaunchAgent plist, WSL foreground) passes
  `--no-pairing`; the pairing code is fetched only via `pairing-code --json`
  and claimed with the certificate from the same payload.
- Artifacts come only from a `VerifiedManifest` (or dev override); the host
  re-checks SHA-256 and records it in `<install_root>/<version>/.artifact.sha256`.
  `install_artifact` checks whether `current` already points at `<version>` with
  a matching `.artifact.sha256` and skips re-uploading when identical.
- On-host layout: install root `~/.local/share/vibex/server/{<version>,current,previous,home,backups}`,
  state `~/.local/state/vibex/server/{runtime.env (0600),server.log,runtime.pid}`.
  Uninstall refuses any root outside the remote home.
- **The runtime home is a per-profile choice, not always the managed directory.**
  `SshConnectionProfile::runtime_home` (absent = the managed
  `{install_root}/home`, read through `runtime_home_path()`) lets a connection
  adopt a directory that already exists on the host — usually the host's own
  desktop data under `~/.vibex/desktop-<channel>`. `ssh_connection::homes`
  scans for those candidates with a fixed script (probing `.vibex-runtime.lock`
  via `flock`, falling back to `perl` `Fcntl::flock` and `python3` `fcntl.flock`
  on macOS where `flock` CLI is absent) and reports each one's database, lock
  state, and non-secret owner metadata from `.vibex-runtime-owner.json` (never
  reading `controlEndpoint.token`). A legacy locked directory without
  cooperative metadata is not adoptable; a directory held by a cooperative
  owner (`desktop`, `server`, or `tui`) is adoptable and triggers the explicit
  Attach vs Take Over flow below.
  Because `runtime_identity`, TLS certificate, and trusted devices live in that
  directory's database/relay files, a different home is a different server:
  saving a change drops the profile's `registered_runtime_id` so the next
  connect restarts the server on the new directory and pairs again. When a
  headless `vibex-server` adopts a desktop data directory,
  `RemoteConnectivityController` leaves `<home>/remote-access.json` untouched
  on disk — it neither binds the desktop local-client/LAN port (`1429`) nor
  reconciles desktop Tailscale/Direct/LAN/Relay routes that would stop or
  rebind the headless `VIBEX_BIND_ADDR` listener. Uninstall still removes only
  the install root, so an adopted directory survives a remove-everything
  uninstall.

### 4. Validation & Error Matrix

| Condition | Code |
| --- | --- |
| host key unknown / changed | `ssh_host_key_unknown` / `ssh_host_key_changed` |
| script > limit / NUL | `ssh_script_too_large` / `ssh_script_invalid` |
| target `runtime_home` locked by another app | `ssh_runtime_home_locked` |
| uninstall root outside home | `ssh_uninstall_root_invalid` |
| bootstrap user / key shape | `bootstrap_user_invalid` / `bootstrap_key_invalid` |

### 5. Good / Base / Bad

- Good: `command.remote_script("printf '%s' \"$1\"")?; command.args.push(value.into());`
- Base: diagnostics `log_command` is display-only text; the app never runs it.
- Bad: `format!("tail -n 200 {path}")` passed as the script.

### 6. Tests Required

- `command::tests::hostile_arguments_survive_the_remote_shell_verbatim` — fake
  ssh runs `sh -c "$*"` like sshd; `;`, `$()`, backticks, quotes, newlines reach
  the script literally and nothing executes.
- `launch::tests::start_script_never_prints_a_pairing_code_into_the_log`.
- `launch::tests::start_script_requires_the_running_port_to_match_the_env_port`
  and `supervisor::tests::ensure_started_restarts_a_runtime_bound_to_another_port`
  pin the port-ownership rule; `ensure_started_keeps_a_runtime_on_the_requested_port`
  pins the no-restart path;
  `supervisor::tests::ensure_started_stops_previous_home_before_starting_adopted_home`,
  `supervisor::tests::ensure_started_fails_fast_when_target_home_is_locked_by_another_app`,
  and `vibex_server::tests::a_locked_home_without_a_live_server_state_reports_locked_not_ok`
  pin home switching and lock detection;
  `install::tests::skips_upload_when_matching_version_and_digest_are_already_installed`
  pins the digest-checked upload skip; and
  `environment::tests::a_port_served_by_this_homes_runtime_is_not_busy` pins the
  probe's `own_runtime` classification.
- Docker E2E `provisioning_reaches_ready_over_sshd` asserts the real
  `server.log` has no `pairing_code=` / `vibex://pair`.
- `pairing::tests` — `Debug` of `PairingPayload` redacts code, link, cert.

### 7. Wrong vs Correct

#### Wrong

```rust
generate("ubuntu", &key, 22, now) // bootstrap for an assumed account
```

#### Correct

```rust
let user = self.bootstrap_user_input.read(cx).value().trim().to_string();
generate(&user, &key, 22, now)    // validate_user rejects bad names
```

## Scenario: Windows child console windows

### 1. Scope / Trigger

- Any new `ssh` / `ssh-keygen` / `wsl.exe` spawn under
  `apps/desktop/src/ssh_connection/`, and any change to how one of those
  children is started.

### 2. Signatures

```rust
// apps/desktop/src/ssh_connection/console.rs
console::hidden_command(program: impl AsRef<OsStr>) -> std::process::Command
```

### 3. Contracts

- Those three executables are console programs and the desktop is a
  GUI-subsystem binary, so Windows allocates a console of its own for every
  child — a black window over the reader's desktop that piped stdio does not
  prevent. Every production spawn in `ssh_connection` goes through
  `hidden_command`, which passes `CREATE_NO_WINDOW` on Windows and is a plain
  `Command::new` elsewhere.
- The rule covers the whole module, not only `SshCommand`: the `ssh -G` config
  probe, the `ssh-keygen -F` host-key check, the `-N -L` tunnel,
  `WslCommand`, `WslKeepalive`, and `list_distros` all inherit it.

### 4. Validation & Error Matrix

| Condition | Behaviour |
| --- | --- |
| Windows child without the flag | console window appears and stays for the child's lifetime |
| non-Windows build | helper is `Command::new`, no flags, no behaviour change |

### 5. Good / Base / Bad

- Good: `hidden_command(&self.program)` in `SshCommand::run_with_timeout`.
- Base: `Command::new` in a `#[cfg(test)]` block, which never runs on Windows.
- Bad: `Command::new("ssh")` in production code — the test below fails on it.

### 6. Tests Required

- `ssh_connection::console::tests::remote_instance_children_never_use_command_new_directly`
  — scans the production half of every spawning file for a bare `Command::new`
  and fails naming the file.
- `ssh_connection::console::tests::hidden_command_keeps_the_program_it_was_given`
  — the helper still starts the program it was handed.

## Scenario: WSL distro discovery and its failures

### 1. Scope / Trigger

- Any change to how the desktop lists WSL distros, opens the **Add WSL
  runtime** dialog, or reports a `wsl_*` failure.

### 2. Signatures

```rust
// apps/desktop/src/ssh_connection/wsl.rs
wsl::list_distros(program: &Path) -> Result<Vec<String>, WslError> // LIST_TIMEOUT = 15s
wsl::parse_distro_output(bytes: &[u8]) -> Vec<String>

// apps/desktop/src/app/foundation_settings.rs — FoundationSettings
FoundationSettings::load_wsl_distros(&mut self, cx: &mut Context<Self>)
```

### 3. Contracts

- Saying "SSH into WSL" is a category error: the WSL transport is `wsl.exe -d
  <distro> --cd ~ --exec /bin/sh`, so no sshd, key, or agent takes part. A
  reader who reports an SSH failure and a WSL failure at once has hit two
  unrelated paths.
- Every `-d <distro>` invocation passes `--cd ~`. WSL translates the caller's
  *Windows* working directory into the distro before it runs anything, and a
  directory it cannot map — a network drive, a UNC path, a drive excluded from
  automount — makes `wsl.exe` exit before the guest starts. `wsl -l -q` needs no
  translation, so the symptom is "the distro list works, every command in the
  distro fails", and it only reproduces from the app, never from a terminal
  whose cwd is the home directory.
- A failed `wsl -l -q` must carry `wsl.exe`'s own stderr and exit status. The
  class code names the failure; only the child's sentence names the cause.
- A failed `WslCommand` carries **both** streams, decoded through the same
  UTF-16LE-or-UTF-8 decoder the distro list uses. `wsl.exe` prints its usage and
  distribution errors on **stdout**, so a failure that reported stderr alone
  reached the reader as `wsl.exe exited with 2:` with an empty tail.
- A silent non-zero exit is split by one trivial `--exec /bin/true` check: if
  the trivial command runs, the guest command failed (`wsl_command_failed`, the
  message says so); if it fails the same way, the distro refuses to run anything
  (`wsl_exec_refused`, next steps `wsl --update` / `wsl -l -v`). Neither is
  retryable: both name a state the reader has to change.
- The distro read never runs on the UI thread. `wsl.exe` is a process call with
  no bound of its own, and a half-installed WSL used to freeze the settings
  window before the dialog could paint. It runs through
  `gpui_tokio::Tokio::spawn` + `tokio::task::spawn_blocking` (`spawn_blocking`
  panics when polled from the foreground executor), and `list_distros` enforces
  its own deadline with `try_wait`.
- The dialog owns three states — reading, failed with Retry, list — and a
  superseded read is dropped by generation rather than overwriting a newer one.
- Every `wsl_*` code classifies as `SshDiagnosticKind::Wsl`, whose guidance names
  `wsl --update` / `wsl -l -v` and never offers to install an SSH server.
- A non-empty `SshFailure::stderr_tail` survives into `EnvironmentError::message`
  for the same reason: `ssh_auth_failed` alone is identical for a locked key, an
  unloaded agent, a wrong `IdentityFile` and a host that refuses key auth.

### 4. Validation & Error Matrix

| Condition | Behaviour |
| --- | --- |
| `wsl.exe` not on PATH | `wsl_missing` |
| spawn denied / not found at the path | `wsl_list_spawn_failed` with the OS error |
| `-l -q` exits non-zero | `wsl_exec_failed`, message carries stderr + exit code |
| no answer within `LIST_TIMEOUT` | `wsl_list_timeout`, retryable |
| dialog opened, read still running | "Reading WSL distros…", Connect disabled |
| read failed | the child's message stays in the dialog, plus a Retry button |
| read succeeded with no distros | "Install WSL2 and at least one distro first." |
| in-distro command exits non-zero with output | `wsl_command_failed`, message carries stdout + stderr + exit code |
| in-distro command exits silently, `/bin/true` runs | `wsl_command_failed`, message says the command itself failed |
| in-distro command exits silently, `/bin/true` fails too | `wsl_exec_refused`, message names `wsl --update` / `wsl -l -v` |
| guest output is UTF-16LE | decoded before parsing, never reported as malformed |

### 5. Good / Base / Bad

- Good: `list_distros` drains both pipes on reader threads and polls
  `try_wait` against a deadline, then reports `stderr_detail(&stderr)`.
- Base: `parse_distro_output` decoding UTF-16LE only when the stream carries a
  NUL byte; `WslOutput::stdout_lossy` uses the same decoder.
- Bad: `Command::output()` from a dialog opener — no deadline, no stderr, and
  the UI thread blocks on it.
- Bad: reporting only `stderr` for a failed `wsl.exe` — WSL's own messages are
  on stdout, so the reader gets a status and an empty cause.

### 6. Tests Required

- `ssh_connection::wsl::tests::a_failed_list_keeps_the_childs_own_words` — the
  stderr and exit status survive; the error is not marked retryable.
- `ssh_connection::wsl::tests::a_failed_command_keeps_the_childs_stdout` — a
  failed in-distro command carries its stdout, not an empty tail.
- `ssh_connection::wsl::tests::a_utf16_failure_message_is_decoded` — a UTF-16LE
  message is decoded instead of dropped.
- `ssh_connection::wsl::tests::a_silent_failure_separates_the_command_from_the_distro`
  — the trivial-command check splits `wsl_command_failed` from `wsl_exec_refused`.
- `ssh_connection::wsl::tests::builds_exec_shell_arguments_and_sends_the_script_on_stdin`
  — `--cd ~` precedes `--exec`.
- `ssh_connection::wsl::tests::upload_and_keepalive_enter_the_distro_home` — the
  upload path enters the same working directory.
- `ssh_connection::wsl::tests::a_hung_wsl_is_cut_off_at_the_deadline` — a child
  that never returns is killed and reported as `wsl_list_timeout`.
- `ssh_connection::wsl::tests::a_missing_wsl_exe_stays_a_installation_problem`
- `ssh_connection::diagnostics::tests::wsl_failures_get_their_own_card_and_never_ssh_advice`
- `ssh_connection::environment::tests::a_failed_probe_reports_the_openssh_sentence_with_its_class`
- `app::tests::the_wsl_distro_read_runs_off_the_ui_thread_and_reports_every_state`

## Scenario: The runtime a provisioning run borrows

### 1. Scope / Trigger

- Any change to `ProvisioningService` (start, worker thread, cancellation,
  effects handoff), or to where `SshProvisioningEffects::connect` runs.
- A report that an SSH connection establishes and then fails on the next read
  with `Runtime catalog unavailable (remote_socket_write_failed: … A Tokio 1.x
  context was found, but it is being shutdown.)`.

### 2. Signatures

```rust
// apps/desktop/src/ssh_connection/service.rs
ProvisioningService::start(
    runtime: &tokio::runtime::Handle, effects: E, profile_id: String,
    now_ms: i64, retry_failed: bool,
) -> Result<ProvisioningService<E>, ProvisioningServiceError>
ProvisioningService::start_with_cancellation(/* …, cancel: RunCancellation */)

// apps/desktop/src/app/remote_provisioning.rs
VibexWorkbench::start_ssh_provisioning(/* … */)   // gpui_tokio::Tokio::handle(cx)
```

### 3. Contracts

- **A socket belongs to the runtime that created it, for its whole life.** A
  provisioning run ends by handing a *connected* backend to the workbench, and
  every later RPC writes through that socket. So the run must be driven by a
  runtime that outlives the run — the workbench's `gpui_tokio` runtime, not one
  the service builds for itself.
- The service still owns a dedicated `vibex-ssh-provisioning` thread, because
  the effects future is not `Send`. It enters the borrowed runtime from that
  thread; it does not create a runtime.
- Dropping the runtime that opened a socket does not close it visibly: the
  first write to the file descriptor returns
  `io::ErrorKind::Other` with `"A Tokio 1.x context was found, but it is being
  shutdown."` (`tokio::runtime::is_rt_shutdown_err`). That detail reaches the
  UI as the `remote_socket_write_failed` message on the *catalogue* read, which
  is why the symptom names a runtime catalog and not SSH.
- A current-thread runtime is rejected up front
  (`ssh_provisioning_runtime_unsupported`) instead of accepted and hung on:
  `Handle::block_on` cannot drive a current-thread runtime's I/O and timer
  drivers.

### 4. Validation & Error Matrix

| Condition | Behaviour |
| --- | --- |
| caller passes a multi-thread `Handle` | run proceeds on it; the handoff backend stays usable |
| caller passes a current-thread `Handle` | `ssh_provisioning_runtime_unsupported`, no worker spawned |
| worker thread cannot start | `ssh_provisioning_worker_failed` |
| worker panics | `ssh_provisioning_worker_panicked` from `join` |
| service dropped mid-run | cancellation only; the route/supervisor effects keep their own cleanup |

### 5. Good / Base / Bad

- Good: `start_ssh_provisioning` reads `gpui_tokio::Tokio::handle(cx)` and
  passes it to `ProvisioningService::start`.
- Base: the service keeps the `Send`-bound workaround — a thread for the
  future — while borrowing the runtime for its drivers.
- Bad: `Builder::new_current_thread().enable_all()` inside the worker. Every
  effect up to Connect passes, the backend is installed, and the *next* RPC
  fails with the shutdown error because the runtime died with the worker.

### 6. Tests Required

- `ssh_connection::service::tests::a_socket_opened_by_the_run_still_writes_after_the_worker_exits`
  — opens a socket in the connect step, joins the worker, then writes from the
  caller's runtime; fails with the field error if the run owned its runtime.
- `ssh_connection::service::tests::a_current_thread_runtime_is_rejected_instead_of_hanging_the_run`
- `ssh_connection::service::tests::runs_effects_on_the_worker_and_emits_updates`
- `ssh_connection::service::tests::cancel_stops_the_worker_before_the_next_effect`

## Scenario: The window before the coordinator exists

### 1. Scope / Trigger

- Any change to `resolve_ssh_profile_provisioning`, the progress dialog's
  open/dismiss state, or the row's Cancel action.
- A report that adding an SSH connection "does nothing" for a while and only
  later jumps into the step graph, or that Cancel does nothing on a fresh add.

### 2. Signatures

```rust
// apps/desktop/src/ssh_connection/provisioning.rs
ProvisioningSnapshot::preparing(profile_id, attempt_id, detail, now_ms) -> ProvisioningSnapshot

// apps/desktop/src/app/remote_provisioning.rs
const PREPARING_ATTEMPT_ID: u64 = 0;
VibexWorkbench::begin_ssh_provisioning_preparing(profile_id, stage, cx)
VibexWorkbench::poll_ssh_provisioning_preparing(&stage, cx) -> Option<bool>
VibexWorkbench::end_ssh_provisioning_preparing()            // handoff, keeps the placeholder
VibexWorkbench::discard_ssh_provisioning_preparing(cx)      // failure/cancel, removes it
```

### 3. Contracts

- A deployment starts with work the coordinator never sees: the SSH probe, the
  signed manifest, and the ~38 MB artifact download all run **before**
  `ProvisioningService::start`. That window is minutes long on a slow link.
- The preparing placeholder is a `ProvisioningStatus::Running` snapshot at
  `ProvisioningStep::ResolvingHost` carrying `PREPARING_ATTEMPT_ID` (`0`). The
  coordinator's ids start at `1`, so the service's first snapshot *replaces*
  the placeholder rather than reading as a second attempt.
- The placeholder is published **before** the download starts, so the dialog
  and the row's Cancel act from the first frame.
- `ssh_provisioning_resolving` counts as owning the single provisioning slot:
  the pump must not start a second profile beside a start task.
- `cancel_ssh_provisioning` has two paths. With a service, it requests
  cancellation. Without one but with `ssh_provisioning_resolving` set, it drops
  the start task (aborting the download future) and releases the slot.
- The success handoff keeps the placeholder until the worker's first snapshot
  arrives; blanking it there would render "No provisioning is running" for the
  frames in between. A failed or cancelled start has no successor, so it is
  discarded.
- A dismissal during the download survives the handoff: a `dismissed` entry
  keyed to `PREPARING_ATTEMPT_ID` is carried to the service's real `attempt_id`
  when the first snapshot lands.

### 4. Validation & Error Matrix

| Condition | Behaviour |
| --- | --- |
| add submitted, download running | dialog open at step 1/9 with a live detail line |
| Cancel during the download | start task dropped, row returns to Offline |
| Cancel after the service started | service cancellation, as before |
| dialog closed during the download | stays closed when the worker reports step 1 |
| start fails (probe, manifest, download) | placeholder removed, hint carries the error |

### 5. Good / Base / Bad

- Good: `begin_ssh_provisioning_preparing(...)` before
  `release_server_artifact(...)`, with `PreparingStage::new(...)` published at
  each slow step.
- Base: the poller re-reads the shared stage every 120 ms and only calls
  `sync_ssh_provisioning_settings` when the step or detail actually changed.
- Bad: rendering only coordinator snapshots. The dialog then has nothing to
  show until the service starts, which is exactly the "click does nothing"
  report this scenario exists for.

### 6. Tests Required

- `ssh_connection::provisioning::tests::a_preparing_placeholder_renders_before_the_coordinator_exists`
  — the placeholder is running, non-terminal, at step 1, and its id cannot
  collide with a real attempt.
- `app::tests::the_progress_dialog_appears_before_the_artifact_download_finishes`
  — the placeholder is published before the download; the handoff keeps it; a
  dismissed placeholder suppresses the run it became.

## Scenario: A development build resolves the server artifact locally

### 1. Scope / Trigger

- Any change to how a provisioning or upgrade path resolves the headless
  runtime artifact, or to the `VIBEX_DEV_SERVER_ARTIFACT` override.
- A report that `pnpm dev:desktop` or a preview package cannot add a remote
  instance at all, failing with
  `app_update_verification_key_unavailable`.

### 2. Signatures

```rust
// apps/desktop/src/ssh_connection/dev_artifact.rs
pub const ARTIFACT_ENV: &str = "VIBEX_DEV_SERVER_ARTIFACT";
pub const VERSION_ENV: &str = "VIBEX_DEV_SERVER_VERSION";
from_environment(os, arch, fallback_version) -> Result<Option<LocalArtifact>, DevArtifactError>
from_path(path, version, fallback_version, os, arch) -> Result<LocalArtifact, DevArtifactError>

// apps/desktop/src/app/pane_and_workbench_types.rs
development_server_artifact(os, arch) -> Result<Option<ResolvedServerArtifact>, String>
release_server_artifact(runtime, artifact_os, arch, cache_dir, on_stage) -> Result<ResolvedServerArtifact, String>

// apps/desktop/src/ssh_connection/upgrade.rs
upgrade_runtime(command, launch, artifact, channel, reinstall, progress)
validate_reinstall(current, target, channel) -> Result<(), String>
```

### 3. Contracts

- `AppUpdateConfig::public_key_base64` is `option_env!("VIBEX_UPDATE_PUBLIC_KEY")`,
  which only the release workflow injects. A debug or preview build therefore
  answers `latest_verified_manifest()` with
  `app_update_verification_key_unavailable`, and **every** provisioning path
  that starts there is unusable while developing.
- All three paths — `resolve_ssh_profile_provisioning`,
  `start_ssh_runtime_upgrade`, `provision_wsl_distro` — ask
  `development_server_artifact(...)` first and fall back to
  `release_server_artifact(...)`. A new path resolves through the same two
  helpers instead of calling `latest_verified_manifest()` directly.
- The override is enabled for debug builds (`cfg!(debug_assertions)`) and
  unsigned `preview` builds (compiled with `VIBEX_CHANNEL=preview` or no
  compile-time channel running as `preview`, and no non-empty
  `VIBEX_UPDATE_PUBLIC_KEY`). RC, Stable, and any signed release build carrying
  `VIBEX_UPDATE_PUBLIC_KEY` compile `ALLOW_LOCAL_ARTIFACT_OVERRIDE` to `false`,
  so `from_environment` always answers `Ok(None)` and the signed manifest stays
  the sole authority.
- `VIBEX_DEV_SERVER_ARTIFACT` accepts either a single tarball file or a
  directory containing per-target tarballs (`vibex-server-<version>-<os>-<arch>.tar.gz`,
  recognizing both `arm64` and `aarch64`, and `macos`/`darwin`). Target OS and
  architecture are validated before upload (`ssh_dev_artifact_target_mismatch`),
  preventing a Linux binary from ever being pushed onto a macOS host (or vice
  versa) and failing only at launch with `cannot execute binary file`.
- The artifact's size and SHA-256 are computed from the file, so the host
  verifies the same digest a release artifact carries. Nothing is signed,
  because the file never leaves the developer's machine.
- Version precedence: `VIBEX_DEV_SERVER_VERSION`, then the file name
  (`vibex-server-<version>-linux-<arch>.tar.gz`), then the desktop's own
  version. The value must be a safe directory name (letters, digits, `.`, `-`,
  `_`), because the installer turns it into `server/<version>/`.
- The upgrade transaction accepts an **equal** version only for a development
  artifact (`reinstall = true`), because the loop is "rebuild the server,
  Update runtime" at an unchanged version. A downgrade stays refused, and a
  release artifact keeps the strict newer-than rule.
- `VIBEX_WSL_E2E_ARTIFACT` remains a working alias so an existing WSL workflow
  does not break.

### 4. Validation & Error Matrix

| Condition | Behaviour |
| --- | --- |
| no variable set, debug or unsigned preview build | signed manifest, as before |
| variable set, debug or unsigned preview build | installs matching local tarball after verifying digest |
| RC, Stable, or signed release build (`VIBEX_UPDATE_PUBLIC_KEY` embedded) | signed manifest; the override is compiled out |
| file missing or unreadable | `ssh_dev_artifact_unreadable`, naming the variable |
| file empty | `ssh_dev_artifact_empty` |
| file or directory has no matching OS/arch tarball | `ssh_dev_artifact_target_mismatch`, before any upload |
| version not a safe directory name | `ssh_dev_artifact_version_invalid`, before any upload |
| development artifact equal to the installed version | replaced (reinstall) |
| development artifact older than the installed version | `ssh_upgrade_incompatible` |
| development artifact on another channel | `ssh_upgrade_incompatible` |

### 5. Good / Base / Bad

- Good: `development_server_artifact(...)` then `release_server_artifact(...)`,
  both returning the same `ResolvedServerArtifact` so the caller's stage
  publishing stays one shape.
- Base: the tarball keeps the release layout — one top-level `vibex-server` —
  so `INSTALL_SCRIPT` and the upgrade transaction need no development branch.
- Bad: calling `latest_verified_manifest()` directly from a new provisioning
  path. It re-introduces the dead end this scenario exists to remove, and the
  override silently stops covering the new surface.

### 6. Tests Required

- `ssh_connection::dev_artifact::tests::*` — digest and size describe the bytes,
  version precedence, a safe-name rejection, target OS/arch mismatch rejection,
  directory-based target selection, the variable names, and the
  debug/unsigned-preview vs RC/Stable/signed policy matrix.
- `ssh_connection::upgrade::tests::a_development_reinstall_accepts_the_installed_version_but_not_an_older_one`
  — equal installs, older does not, and the channel boundary still applies.
- `app::tests::a_development_build_resolves_the_server_artifact_before_the_manifest`
  — all three paths consult the override before the manifest, and the module
  gates the override on compile-time channel and verification key.

## Scenario: A paired runtime must reach the instance list

### 1. Scope / Trigger

- Any change to `install_remote_client`, `claim_and_register`, the runtime
  registry, or `mark_runtime_active`.
- A report that a newly added SSH connection works but has no row in the
  **Remote instances** panel, so there is nothing to switch to.

### 2. Signatures

```rust
// apps/desktop/src/ssh_connection/pairing.rs — runs on the provisioning worker
claim_and_register(...) -> Result<PairingOutcome, PairingError>  // writes the registry to disk

// apps/desktop/src/remote_client.rs
DesktopRuntimeRegistryStore::load_or_migrate() -> DesktopRuntimeRegistry
DesktopRuntimeRegistry::upsert(credential, now_ms) -> String
DesktopRuntimeRegistry::validate() -> BackendResult<()>

// apps/desktop/src/app/remote_provisioning.rs
VibexWorkbench::install_remote_client(client, cx)
VibexWorkbench::mark_runtime_active(id, cx)
```

### 3. Contracts

- **The registry on disk is the authority for which runtimes exist.** Pairing
  writes it from the provisioning worker thread, on another thread, while the
  workbench holds a copy read once at boot. Every install path must reload it
  before activating anything.
- `install_remote_client` reloads via `runtime_registry_store.load_or_migrate()`
  and, if the id is still absent, `upsert`s the credential in hand. A pairing
  that never reached the store must not produce a runtime the panel cannot
  list.
- The reload has to happen **before** `mark_runtime_active`: `set_active` on an
  id the registry does not contain fails `validate`, and `persist` then rejects
  the whole file — so the row never appears and the active runtime is never
  recorded.
- The panel renders `self.runtime_registry.runtimes`; there is no second source
  of truth and no polling of the file.

### 4. Validation & Error Matrix

| Condition | Behaviour |
| --- | --- |
| pairing wrote the registry | reload finds it; the row appears and can be switched to |
| pairing succeeded but the write failed | `upsert` from the in-hand credential, then persist |
| registry file invalid | `load_or_migrate` falls back to legacy migration or default |
| activation before the reload | `validate` rejects, save fails, no row ever appears |

### 5. Good / Base / Bad

- Good: reload in `install_remote_client` before `mark_runtime_active`, then
  `upsert` only as a fallback.
- Base: the WSL path already reloaded after its own pairing; SSH did not.
- Bad: trusting the boot-time copy. The runtime connects and drives the
  workbench, yet the panel shows only the local runtime and the user cannot
  switch back to it.

### 6. Tests Required

- `app::tests::a_newly_paired_ssh_runtime_reaches_the_remote_instance_list` —
  the reload precedes activation, and the upsert fallback is present.

## Scenario: Cooperative `VIBEX_HOME` ownership handover and attachment

### 1. Scope / Trigger

- Any change to `.vibex-runtime-owner.json`, `vibex-server home` CLI
  subcommands, `RemoteHomeConflictPolicy`, local desktop `HomeLocked` /
  `Yielded` flows, or TUI authority yield and auto-reattach.

### 2. Signatures

```rust
// crates/desktop-runtime/src/home_owner.rs
pub const RUNTIME_OWNER_FILE: &str = ".vibex-runtime-owner.json";
HomeOwnerControlHandle::install(config: HomeOwnerControlConfig, hooks: Arc<dyn HomeOwnerControlHooks>) -> VibexResult<Self>
inspect_home_owner(home: &Path) -> VibexResult<HomeOwnerInspection>
request_home_yield(home: &Path, force: bool, requester: &str, timeout: Duration) -> VibexResult<HomeYieldOutcome>
request_ensure_local_gateway(home: &Path) -> VibexResult<HomeLocalGatewayRecord>
wait_for_home_lock_free(home: &Path, timeout: Duration) -> bool
wait_for_successor_owner(home: &Path, excluded_pid: u32, timeout: Duration) -> Option<HomeOwnerRecord>

// apps/server/src/main.rs
// vibex-server home inspect [--json] [--timeout-ms <ms>]
// vibex-server home yield [--force] [--requester <label>] [--timeout-ms <ms>] [--json]
// vibex-server home ensure-gateway [--timeout-ms <ms>] [--json]

// apps/desktop/src/ssh_connection/supervisor.rs
pub enum RemoteHomeConflictPolicy { Ask, Attach, TakeOver }
inspect_remote_home(command, config) -> Result<RemoteHomeInspection, SupervisorError>
takeover_remote_home(command, config, requester, force, timeout_ms) -> Result<RemoteHomeYieldOutcome, SupervisorError>
ensure_remote_local_gateway(command, config) -> Result<RemoteHomeGateway, SupervisorError>
```

### 3. Contracts

- **Single authority, cooperative handover.** Only one process holds
  `<home>/.vibex-runtime.lock` at a time. Every authoritative host
  (`vibex-desktop`, `vibex-server`, and `vibex` TUI authority) publishes
  `<home>/.vibex-runtime-owner.json` atomically with mode `0600` alongside a
  `127.0.0.1:0` authenticated control server (`inspect`, `ensure_local_gateway`,
  `yield_home`) protected by a 256-bit per-process random token (redacted in
  `Debug`, verified in constant time, never printed or exposed over SSH).
- **Cryptographic identity continuity.** Desktop, `vibex-server`, and TUI
  authority all derive their TLS certificate and `server_id` from the same
  `<home>/relay/desktop-identity.json` and share `trusted_devices` in SQLite
  WAL. Switching between attaching to a live desktop/TUI gateway and running
  `vibex-server` on the same home requires no re-pairing once paired.
- **SSH conflict policy is explicit.** When `SshProvisioningEffects` or
  `begin_ssh_restore` encounters a home held by another cooperative owner:
  - `Ask` (default): inspect the remote owner and return
    `ssh_runtime_home_locked` with `RemoteHomeInspection` so the UI asks the
    user to choose **Attach without interrupting** or **Take over as background
    server**.
  - `Attach`: call `vibex-server home ensure-gateway` (ensuring a loopback
    Remote v2 listener is active, using ephemeral port `0` fallback if the
    preferred port is busy), write `runtime.env` pointing at `runtime_home` so
    `pairing-code --json` reads the right home, and forward the SSH tunnel to
    the returned loopback gateway port without stopping the owner.
  - `TakeOver`: call `vibex-server home yield --force` (falling back to
    verified legacy `server-state.json` termination when appropriate), wait for
    `.vibex-runtime.lock` to clear, then start `vibex-server` normally.
- **Post-yield client reattachment.** When `vibex-desktop` or TUI authority
  yields ownership:
  - If desktop is currently **parked** (viewing a remote instance), it silently
    retires the parked embedded runtime without disturbing the active remote
    view.
  - Otherwise, desktop or TUI releases the lock, waits up to 15 seconds via
    `wait_for_successor_owner` for the new host's loopback `localGateway`, and
    automatically attaches as a local client. Desktop persists its private
    same-machine credential at `<home>/local-clients/desktop-local-attach.json`
    (`0600`) so `DesktopRuntimeRegistry` stays free of synthetic entries, and
    reclaims local ownership automatically if the external host later exits.
- **Supervisor safety.** `launchd` plists inject `VIBEX_SUPERVISOR_KIND=launchd`
  and `VIBEX_SUPERVISOR_AUTO_RESTARTS=false` (`KeepAlive: false`), so a yielded
  LaunchAgent server exits cleanly without respawning and fighting the new
  owner for the lock.

### 4. Validation & Error Matrix

| Condition | Behaviour |
| --- | --- |
| Remote home held by cooperative owner, policy `Ask` | `ssh_runtime_home_locked` + `RemoteHomeInspection` → user choice dialog |
| Remote home held by cooperative owner, policy `Attach` | `ensure-gateway` → tunnel forwards to live owner's loopback gateway |
| Remote home held by cooperative owner, policy `TakeOver` | `home yield --force` → wait lock free → start `vibex-server` |
| Local desktop launch sees locked home | `RuntimeStatus::HomeLocked` with activity summary + Attach / Take over / Retry |
| Active desktop/TUI yields to successor | waits up to 15s for successor `localGateway` → auto-attaches as local client |
| Successor does not expose a gateway in time | desktop enters `RuntimeStatus::Yielded` with Reattach / Reclaim actions |

### 5. Good / Base / Bad

- Good: inspect via `vibex-server home inspect --json` (which reads the
  `0600` owner file locally on the remote host) and never ship
  `controlEndpoint.token` over stdout or SSH.
- Base: `HOME_SCAN_SCRIPT` parses only non-secret owner fields (`ownerKind`,
  `version`, `localGateway.port`, `controlEndpoint.port`).
- Bad: killing an arbitrary PID from `.vibex-runtime.lock`, or reading/printing
  `controlEndpoint.token` in any scan script or log.

### 6. Tests Required

- `vibex_desktop_runtime::home_owner::tests::*` — `0600` permissions, constant-time
  token auth, `inspect` / `ensure_local_gateway` / `yield_home`, safe `Drop`,
  and `wait_for_successor_owner`.
- `vibex_desktop::local_home_attach::tests::probe_and_take_over_work_against_cooperative_owner`.
- `vibex_desktop::ssh_connection::homes::tests::cooperative_busy_home_parses_metadata_and_is_adoptable`.
- `vibex_client::seat::tests::locked_home_message_offers_every_way_out`.

## Testing Gotchas

- Fake executables (`ssh`, `ssh-keygen`, `wsl.exe`) must be written with
  `test_support::write_executable` at a `test_support::unique_path`, and spawned
  under `test_support::process_guard()`. Writing in place and executing races
  `ETXTBSY` under the parallel test binary.
- A "port is not listening" assertion must hold the port with a bound,
  non-listening socket (`tokio::net::TcpSocket::bind`), not probe a port whose
  listener was just dropped.
- `scripts/e2e-ssh-docker.sh` needs a server tarball built from the current
  tree; an old artifact without `status --json` fails as
  `ssh_runtime_status_invalid`. Build it in `deploy/server/Dockerfile.build`
  (Debian 12, glibc ≤ 2.35) and check with `scripts/check-server-artifact.mjs`.
- Building a second checkout with a shared `CARGO_TARGET_DIR` duplicates every
  workspace crate (package ids include the source path), roughly 25 GB for the
  desktop test and clippy set. Clean those artifacts before removing the
  checkout.
