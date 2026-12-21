# Local Workbench Services

Durable Rust service contracts for the shared GPUI `BackendFacade`, workspace
file safety, Git operations, PTY observation, and terminal stress/resource
budgets.

For full managed-worktree coordinator sagas, restart recovery, and remote
worktree mutation contracts, see [Worktree Coordinator](./worktree-coordinator.md).

## Scenario: Shared GPUI Backend Facade, Terminal Reset, And Safe Debug

### 1. Scope / Trigger

- Trigger: adding or changing a shared GPUI Backend trait, `BackendFacade`, the
  native `DesktopRuntime` adapter, or a Terminal frame subscription.
- The shared contract is compiled for native and single-threaded WASM consumers;
  target-specific executor bounds and sensitive diagnostics are part of the API.

### 2. Signatures

```text
BackendFacade {
  capabilities: Arc<Mutex<BackendCapabilitySnapshot>>,
  agent: Arc<dyn AgentBackend>,
  workspace: Arc<dyn WorkspaceBackend>,
  file: Arc<dyn FileBackend>,
  git: Arc<dyn GitBackend>,
  terminal: Arc<dyn TerminalBackend>,
  browser: Arc<dyn BrowserBackend>,
  management: Arc<dyn ManagementBackend>,
  device: Arc<dyn DeviceBackend>,
  sidebar: Arc<dyn SidebarBackend>,
  bot: Arc<dyn BotBackend>, // defaults to DisconnectedBackend in new_shared; attached via with_bot(...)
}

native BackendFuture<T> = Future<Output = BackendResult<T>> + Send
wasm   BackendFuture<T> = Future<Output = BackendResult<T>>

TerminalBackend::subscribe_terminal(terminal_id, next_sequence)
  -> BackendResult<Box<dyn TerminalFrameSubscription>>
TerminalFrameSubscription::next()
  -> BackendFuture<Option<TerminalFrameBatch>>
TerminalFrameBatch {
  terminal_id, frames, next_sequence, dropped_frames, reset_required
}
```

### 3. Contracts

- Keep Agent, Workspace, File, Git, Terminal, Browser, Management, Device,
  Sidebar, and Bot as separate capability traits (`crates/vibex-backend/src/facade.rs`).
  `BackendFacade` aggregates those ten traits and a shared capability snapshot;
  it does not become a second giant behavior trait.
- `BackendFacade::new` and `BackendFacade::new_shared` initialize `bot` to
  `Arc::new(DisconnectedBackend)` so callers without a bot runtime remain valid;
  callers with an active bot service attach it via `BackendFacade::with_bot(...)`.
- The default `vibex-backend` graph is WASM-safe. Native composition is behind
  the `native` feature and excluded on `target_family = "wasm"`. Native futures
  and trait objects are `Send + Sync`; WASM futures remain local to the
  single-threaded executor.
- `NativeBackend` delegates to the existing `DesktopRuntime` and domain services.
  It may validate and translate errors/events, but it does not duplicate storage,
  PTY ownership, Git semantics, or authoritative mutation state.
- A Terminal batch sets `reset_required` when the requested sequence is ahead of
  the server's next sequence after a runtime restart, when the first available
  frame is later than requested, or when the dropped-frame counter increases.
  Consumers must invalidate incremental parser/buffer state before applying more
  output; a sequence rewind must not be treated as an empty contiguous poll.
- Serialized Terminal frames retain their bytes for transport. Their `Debug`
  implementations expose only bounded metadata: sequence/byte length for a frame,
  and terminal id/frame count/cursors/drop/reset fields for a batch. Raw output
  bytes must not enter logs, panic reports, snapshots, or evidence through
  derived `Debug`.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| A shared Backend unconditionally requires Tokio, native I/O, or `Send + Sync` on WASM | `wasm32-unknown-unknown` check or graph gate fails. |
| Native adapter reimplements a domain mutation instead of delegating to `DesktopRuntime` | Reject in dependency/data-flow review. |
| Requested Terminal sequence is greater than the server's next sequence | Return the next non-empty batch with `reset_required = true`. |
| First available sequence skips the requested cursor, or dropped count increases | Return `reset_required = true`; never silently append across the gap. |
| Cursor is contiguous and drop count did not increase | Return `reset_required = false`. |
| Formatting a frame or batch with `Debug` reveals Terminal bytes | Redaction regression fails. |

### 5. Good / Base / Bad Cases

- Good: a server restart rewinds `next_sequence` from 9 to 4; the next batch
  carries `reset_required = true`, so the controller discards its stale
  incremental state.
- Base: cursor 4 receives frame 4 with an unchanged dropped count and no reset.
- Bad: decide reset only from buffer eviction, derive `Debug` on raw byte
  payloads, or add one Backend trait that owns all ten domains.

### 6. Tests Required

- `cargo test -p vibex-backend --locked` asserts safe frame `Debug` output.
- `cargo test -p vibex-backend --features native --locked` covers eviction,
  dropped-frame growth, normal continuity, and server sequence rewind.
- `cargo check -p vibex-ui --target wasm32-unknown-unknown --locked` proves the
  shared default graph remains WASM-isolated.
- `pnpm check:rust` remains the full workspace fmt/check/Clippy/test gate.

### 7. Wrong vs Correct

#### Wrong

```rust
#[derive(Debug)]
struct TerminalFrame { sequence: i64, bytes: Vec<u8> }

let reset = first_sequence.is_some_and(|first| first > requested_sequence)
    || dropped_frames > previous_dropped_frames;
```

#### Correct

```rust
impl fmt::Debug for TerminalFrame {
    // Emit sequence and byte_len only; never format bytes.
}

let reset = requested_sequence > server_next_sequence
    || first_sequence.is_some_and(|first| first > requested_sequence)
    || dropped_frames > previous_dropped_frames;
```

## Scenario: Git Worktree Path Identity

### 1. Scope / Trigger

- Trigger: Git worktree create/list/remove code compares paths returned by
  native Git commands with paths selected by Vibex.

### 2. Signatures

```text
worktree_add(repo_path, path, request) -> GitWorktreeSummary
worktree_list(workspace_id, repo_path) -> GitWorktreeListResponse
git worktree list --porcelain -> lines beginning with "worktree <path>"
```

### 3. Contracts

- Worktree path equality is filesystem identity, not raw string equality.
- Path comparison must try canonical filesystem paths when both paths exist.
- Fallback comparison may normalize `.` / `..` and separators, but must not
  discard leading `..` from unresolved relative paths.
- This matters on platforms where temp or system paths have aliases, such as
  macOS `/var` and `/private/var`.

### 4. Validation & Error Matrix

- `git worktree add` succeeds but created path is not found in the list ->
  return `Process/worktree_create_missing_after_add` with the requested path in
  redacted diagnostics.
- `git worktree list --porcelain` returns a path alias for the created worktree
  -> match via canonical path and continue successfully.

### 5. Good / Base / Bad Cases

- Good: `/var/.../worktree` and `/private/var/.../worktree` match after
  canonicalization.
- Base: identical absolute paths match without filesystem calls.
- Bad: raw `Path::new(left) == Path::new(right)` is the only comparison.

### 6. Tests Required

- Unit test the create/list/remove flow against a temporary repository.
- Regression test path aliases such as `root/child/..` matching `root`.

### 7. Wrong vs Correct

#### Wrong

```rust
Path::new(left) == Path::new(right)
```

#### Correct

```rust
left_path == right_path || canonical_or_normalized_path_match(left_path, right_path)
```

## Scenario: Git Selected Commit, Push, And Filtered History Contracts

### 1. Scope / Trigger

- Trigger: Desktop or remote clients commit selected Git paths, request
  commit-and-push, push without an explicit target, or filter history by ref and
  author.
- This is a cross-layer contract: `crates/core` owns DTOs, `crates/git` owns Git
  command semantics, `GitBackend` and remote handlers only wire requests, and
  clients consume typed `crates/core` protocol DTOs.

### 2. Signatures

```text
GitCommitRequest {
  workspaceId,
  message,
  paths: string[],
  amend: boolean,
  pushAfter: boolean
}
GitCommitResult {
  workspaceId,
  shortCommit,
  summary,
  committedAtMs,
  pushResult: GitRemoteActionResult | null
}
GitRemoteActionKind = fetch | push
GitHistoryRequest {
  workspaceId,
  limit,
  beforeCommit,
  refName: string | null,
  author: string | null
}
GitHistoryResponse {
  workspaceId,
  commits,
  hasMore,
  authors: GitHistoryAuthor[]
}
GitHistoryAuthor { name, email }
```

### 3. Contracts

- `paths=[]` keeps staged-only commit behavior. `paths!=[]` commits only those
  selected paths with `git commit --only -- <paths>`.
- Selected untracked paths must be `git add`ed before `git commit --only`.
- Unchecked staged paths must remain staged and must not be included in a
  selected-path commit.
- `amend=true` passes `--amend` through the selected-path commit path.
- `pushAfter=true` runs the same typed push behavior after a successful commit
  and returns the push result.
- Push with explicit `remote` and `branch` runs `git push -u <remote> <branch>`.
- Push without explicit target runs `git push` when an upstream exists; otherwise
  it uses `git push -u origin <current-branch>` when the checkout is not
  detached and `origin` exists.
- History `refName` is a concrete local or remote ref; clients that show a branch
  selector must not send an implicit "all branches" sentinel.
- History `author` filters commits, while `authors` is computed for the selected
  ref independently from the current author filter.

### 4. Validation & Error Matrix

- Empty commit message -> `Validation/empty_commit_message`.
- Empty path list for path-required mutations -> `Validation/git_paths_empty`.
- Absolute or escaping Git path -> `Validation/git_absolute_path_rejected` or
  `Validation/git_path_traversal_rejected`.
- Invalid ref/remote/branch syntax -> `Validation/git_ref_invalid`.
- Missing history ref -> `Validation/git_ref_not_found`.
- Commit with no staged changes and no selected paths -> `Conflict/no_staged_changes`.
- Push target only supplies remote or branch -> `Validation/git_push_target_incomplete`.
- Push without upstream while detached -> `Conflict/git_push_detached_head`.
- Push without upstream and without `origin` -> `Conflict/git_push_no_origin`.
- Push rejected because remote contains newer commits (`fetch first` / `non-fast-forward`) -> `Conflict/git_push_rejected_non_fast_forward` with branch/upstream/stderr diagnostics.
- Push rejected because the configured upstream branch name differs from the current branch under `push.default=simple` -> `Conflict/git_push_upstream_mismatch` with branch/remote/upstream/upstream_branch/stderr diagnostics.
- Git command failure after validation -> `Process/git_command_failed` with
  bounded redacted stderr diagnostics.

### 5. Good / Base / Bad Cases

- Good: selected `a.txt` commits with `git commit --only -- a.txt`; unrelated
  staged `b.txt` remains staged after the commit.
- Good: selected untracked `new.txt` is added first, then committed with
  `--only`.
- Good: no-upstream branch with `origin` automatically establishes upstream via
  `git push -u origin <current-branch>`.
- Base: `paths=[]` still commits currently staged changes for legacy callers.
- Bad: UI or client layers shell out to Git or construct command strings instead
  of calling typed Git mutations.
- Bad: UI sends `All branches` or an empty sentinel as a history ref; use a real
  current/local/remote branch ref instead.

### 6. Tests Required

- Unit test selected-file commit leaves unrelated staged files staged.
- Unit test selected untracked files are added before commit.
- Unit test amend with selected paths.
- Unit test push with existing upstream and no-upstream `origin` fallback.
- Unit test detached/no-origin push failures assert exact error codes.
- Unit test history ref filtering, author filtering, and `authors` independence
  from the author filter.

### 7. Wrong vs Correct

#### Wrong

```rust
run_git(root, &["commit", "-m", message])?;
run_git(root, &["push", "origin", branch_from_ui])?;
```

#### Correct

```rust
run_git_paths(root, &["add"], &selected_untracked_paths)?;
let mut args = vec!["commit".to_string(), "--only".to_string(), "-m".to_string(), message];
args.push("--".to_string());
args.extend(paths);
run_git_owned(root, &args)?;
remote_action(workspace_id, root, &GitRemoteActionRequest {
    kind: GitRemoteActionKind::Push,
    remote: None,
    branch: None,
    workspace_id,
})?;
```

## Scenario: Local Service Path Safety, Bounded Git Inspection, And Raw PTY Observation

### 1. Scope / Trigger

- Trigger: modifying workspace file services (`crates/fs`), Git inspection and
  managed-worktree guards (`crates/git`), or terminal raw observation buffers
  (`crates/terminal`).
- For managed worktree coordinator sagas, startup reconciliation, and remote
  worktree lifecycle operations, see [Worktree Coordinator](./worktree-coordinator.md).

### 2. Signatures

```text
WorkspaceFileService::new(&workspace_root, workspace_id)
  list_tree / read_file / write_file / create_file / copy_file / delete_file / rename_file / search

vibex_git:
  status / diff / stage / unstage / revert / commit /
  history / commit_detail / blame / branch_list / branch_create / branch_checkout /
  remote_action / worktree_list / worktree_add / worktree_remove

TerminalManager::with_raw_observation_capacity(chunk_count, byte_capacity)
TerminalManager::write_bytes(TerminalId, &[u8]) -> ()
TerminalManager::raw_snapshot(TerminalId) -> TerminalRawSnapshot
```

### 3. Contracts

- `crates/core` owns every serializable workspace, file, Git, and terminal DTO;
  Rust consumers import those types directly through the established service and
  `vibex-backend` boundaries.
- `crates/fs` owns workspace root containment. Every relative path must resolve
  under the active workspace root after normalization, regardless of prior UI
  validation or confirmation.
- `crates/git` is the only layer that shells out to `git`. It maps command
  failures into structured `VibexError` categories with redacted stderr
  diagnostics rather than forwarding raw stderr to UI layers.
- Git history and blame are bounded: history limits clamp to the service
  maximum, blame defaults to a bounded line range, commit patches reuse diff
  truncation, and history on an unborn repository returns an empty
  `GitHistoryResponse` instead of a process error.
- Managed worktrees live under `~/.vibex/worktrees/<project-id>/...`, never
  under the active repository or `target/`. Before destructive merge/discard
  commands run, the runtime/DB boundary must reject unmanaged paths not present
  in `git_managed_worktrees` (`validation/worktree_not_managed`); full lifecycle
  coordination rules are defined in [Worktree Coordinator](./worktree-coordinator.md).
- `crates/terminal` persists session metadata in SQLite (`terminal_sessions`)
  but keeps high-volume output in bounded in-memory buffers exposed through
  snapshots and incremental subscriptions; never write terminal output streams to
  SQLite.
- Raw PTY observation is opt-in feasibility/debug evidence only. It preserves
  raw bytes without UTF-8 conversion, evicts complete oldest chunks, and never
  retains a single chunk larger than its byte capacity. Oversized chunks
  increment `dropped_chunks` and are not stored; callers must fail any lossless
  evidence run when `dropped_chunks` is non-zero.
- Desktop and remote service adapters remain thin: resolve workspace metadata
  from SQLite, delegate to `crates/{fs,git,terminal}`, persist metadata or
  snapshots, and return `crates/core` DTOs or `VibexError`.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Workspace id missing from SQLite | `validation/workspace_not_found` |
| File path escapes the workspace root | `validation/path_traversal_rejected` |
| File read exceeds requested or service limit | Typed validation error or truncated preview metadata |
| Git path is not a repository | Typed validation Git error |
| Commit/ref/branch argument empty, whitespace-containing, or option-like | `validation/git_ref_invalid` |
| Git history on an unborn repository | Empty `GitHistoryResponse`, not a thrown process error |
| Blame path is absolute or traverses upward | `validation/git_path_*` |
| Fetch/remote/native Git failure | Structured `VibexError` with bounded redacted stderr diagnostic |
| Merge target dirty | `conflict/worktree_merge_dirty_target` |
| Merge/discard path not present in `git_managed_worktrees` | `validation/worktree_not_managed` |
| SQLite operation insert/update failure | `storage/worktree_operation_*` or `storage/*` |
| Terminal id missing or closed | Typed validation/process terminal error |
| Raw snapshot requested without opt-in | `capability/terminal_raw_observation_disabled` |
| Raw PTY read chunk exceeds observation byte capacity | Drop complete chunk, increment `dropped_chunks`, keep `retained_bytes <= capacity_bytes` |

### 5. Good / Base / Bad Cases

- Good: `WorkspaceFileService` rejects traversal attempts before touching disk,
  `vibex_git` validates refs and managed worktree membership before invoking
  `git`, and `TerminalManager` bounds raw ring memory without UTF-8 loss.
- Base: local bare repository tests exercise `git fetch` without external
  network or credentials.
- Bad: writing UI-supplied paths directly with `std::fs::write`, storing
  terminal output in SQLite, or running `git worktree remove` on an arbitrary
  path without checking `git_managed_worktrees`.

### 6. Tests Required

- File service tests for traversal rejection, read/write, language detection,
  destructive operation errors, and bounded search.
- Git temp-repo tests for status, diff, stage, unstage, revert, commit,
  history/detail/blame, branch create/checkout, local bare remote fetch, and
  worktree add/list/remove.
- Terminal manager tests for create/write/resize/snapshot/kill and bounded
  output behavior, including non-UTF-8 preservation, whole-chunk eviction, and
  an oversized chunk that never breaches the byte bound.
- `pnpm check:rust`, `pnpm smoke:db`, `pnpm smoke:git`, `pnpm smoke:pty`, and
  `pnpm smoke:files`.

### 7. Wrong vs Correct

#### Wrong

```rust
// Trusts a caller-supplied path directly.
std::fs::write(request.path, request.content)?;

// Discards any path supplied by a caller.
vibex_git::worktree_remove(&repo_root, &request)?;
```

#### Correct

```rust
// Service resolves under the workspace root before any file side effect.
WorkspaceFileService::new(&workspace_root, workspace_id)?.write_file(&request)?;

// Reject unmanaged paths before the destructive Git command.
let managed = ManagedWorktreeRepository::get_by_path(&conn, &request.worktree_path)?
    .ok_or_else(|| VibexError::validation("worktree_not_managed", "worktree is not managed by Vibex"))?;
vibex_git::worktree_remove(&managed.repo_root, &request)?;
```

## Scenario: Terminal Stress And Resource Budgets

### 1. Scope / Trigger

- Trigger: the product Terminal PTY/parser/surface, its memory or repaint
  budgets, or the `vibex-terminal-stress` harness changes.
- Ownership boundary: `TerminalManager` owns PTYs and raw snapshots,
  `TerminalSurfaceBackend` owns VT state, `TerminalFrameCache` owns damaged
  cells.

### 2. Signatures

```text
vibex-terminal-stress --soak-seconds <seconds> --output <report.json>

terminal-stress-linux-run.v1 -> {
  throughput, burst { renderUpdates, fullRepaints, partialRepaints,
                      changedRows, maxParseFrameMs, boundedRepaint },
  scrollback, lifecycle, resize, sequenceRebuild,
  soak { requestedSeconds, observedSeconds, activityTicks, sequenceGaps,
         rawDroppedChunks, renderUpdates, fullRepaints, partialRepaints },
  resources { rssGrowthBytes, fdLeakObserved, childLeakObserved },
  privacy
}
```

### 3. Contracts

- A quick run may exercise code locally; the full soak runs at least 300
  observed seconds with recurring PTY writes, raw snapshots, parser sync, frame
  generation, and frame-cache application. It permits no sequence gap or dropped
  raw chunk.
- The 10 MiB fixture disables PTY output post-processing before hashing;
  otherwise `ONLCR` can turn LF into CRLF and create a false data-loss result.
- Product polling calls `TerminalManager::raw_snapshot_from(terminalId, nextSequence)`.
  It clones only unconsumed chunks; if `nextSequence` was evicted or belongs to
  an older restored runtime, it returns the retained ring so the backend
  rebuilds. Do not clone the full 16 MiB ring every 16 ms after the parser has
  caught up.
- A 120 FPS source burst must retain all 120 markers while the 16 ms surface
  frame path coalesces work. Counting raw PTY bytes alone is not bounded-repaint
  verification.
- Scrollback retains at most 10,000 history lines and the terminal model remains
  within 128 MiB. Repeated create/kill/restore must leave no live sessions.
- The bounded-repaint load writes a unique counter to a stable viewport row with
  explicit erase/home control sequences; newline-driven scrolling legitimately
  marks the whole viewport damaged and must not be paired with a
  `fullRepaints <= 2` assertion.
- Each soak activity tick waits for its incremental raw snapshot to reach the
  parser. Empty polls are allowed, so `snapshots >= activityTicks`; every
  completed tick must produce exactly one frame-cache update, at most two total
  full repaints, and at least one partial repaint for a non-zero run.
- `/proc` samples bind parent RSS growth to 64 MiB and require final FD and
  direct-child counts to return to baseline (FD tolerance: two observation
  descriptors).
- Reports retain hashes, counts, timings, booleans, and bounded resource values
  only. Raw terminal output, markers, environment, and home paths are forbidden.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| 10 MiB observed hash differs or raw chunks drop | Stress run fails. |
| Source burst loses a marker or frame-cache work is unbounded | Fail the burst assertion. |
| History exceeds 10,000 or model exceeds 128 MiB | Fail the scrollback assertion. |
| Injected sequence gap does not rebuild retained state | Fail the sequence-rebuild assertion. |
| Caught-up incremental snapshot retains bytes, or new snapshot equals the full ring | Fail the incremental raw-copy assertion. |
| Soak activity has no matching parser/frame update, or stable-row output repeatedly causes full repaint | Fail the soak assertion. |
| Final FD/direct-child count grows or RSS grows over 64 MiB | Stress run fails. |

### 5. Good / Base / Bad Cases

- Good: 10 MiB hashes match, 120 source frames coalesce into fewer damage-scoped
  frame updates, 10,000 history lines stay under budget, 16 restore cycles close,
  and the soak returns RSS/FD/child counts within budget.
- Bad: drive the bounded-repaint soak with scrolling newlines, clone the entire
  raw ring on every poll, or report fabricated durations.

### 6. Tests Required

- Run `cargo test -p vibex-content -p vibex-terminal --locked` and the quick
  stress binary while developing; run the full soak on real hardware before a
  release claim.

### 7. Wrong vs Correct

```text
Wrong: soak tick -> print newline -> scroll viewport -> require fullRepaints <= 2
Correct: erase/home stable row + unique counter -> wait for incremental parser/frame update
```
