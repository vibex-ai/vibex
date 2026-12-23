# Workspace Snapshot, Ephemeral Compute Worker, and Project Port

> Design for vibex-ai/vibex#45 (ephemeral compute worker) and #46 (port a
> complete project between machines), indexed under "Remote, Relay & SSH
> Runtime" in `docs/specs/README.md`. Status: **#45 Phases 1–2 & #46 Phases 1–2
> implemented, #46 Move mode implemented** (worker role/pairing/`device.exec.status`, see §B.8; ephemeral
> job engine, wipe receipts and the `vibex_remote_*` tools, see §B.9; local →
> local snapshot + multi-root path rewriting, see §10; chunked remote transfer
> and the desktop import dialog, see §11; Move mode, see §12); everything else is still a proposal.

Related references: [Remote Protocol v2](./remote-protocol.md), [Remote Domain APIs](./remote-domain-apis.md),
[Remote Relay](./remote-relay.md), [Vibex Use](./vibex-use.md), [Worktree Coordinator](./worktree-coordinator.md),
[ACP Auth & Terminal](./acp-auth-and-terminal.md).

**Evidence legend.** **[V]** = verified in the current source (path/symbol cited).
**[I]** = inference or new design proposed by this document. Line numbers are as of
the commit this draft was written against and drift; symbols are the stable anchor.

---

## 0. Goals, Non-Goals, Terminology

### Goals

1. One shared, versioned **Workspace Snapshot** format and one chunked transfer
   contract used by both features, so packaging, hashing, limits, resumption,
   and secret scanning are written and tested once.
2. **#45** — any number of paired runtimes can send heavy commands to a paired
   **compute worker** (Linux/macOS/WSL2 first). The worker runs each job in a
   private temp directory, streams output, returns exit status and artifacts,
   and wipes the source. Only opt-in caches persist. Agents use it through the
   existing `vibex-use` MCP server.
3. **#46** — copy or move a complete project (working tree incl. chosen
   untracked/ignored files, all refs, stashes, worktrees, index state) plus its
   agent sessions (extending Session Clone), with deep path rewriting for every
   workspace root, between any two of N paired runtimes. Transfers over 1 GB
   show progress and resume.
4. Work unchanged over Direct LAN, Tailnet, and self-hosted Relay.

### Non-goals (v1)

- Native Windows worker (issue scopes it out); distributed builds or remote-cache
  protocols (sccache/Bazel RE); live bidirectional sync. Snapshots are point-in-time.
- Porting terminal-transport sessions (refused today with
  `session_clone_terminal_transport_unsupported` in `export_bundle_blocking` **[V]**).
- Deleting source data (move mode archives, never deletes), or making a worker an
  authority for sessions, Provider credentials, or files beyond its current job.

### Terminology

| Term | Meaning |
| --- | --- |
| Authority / runtime | `DesktopRuntime` or headless `vibex-server` that owns sessions and files (unchanged). |
| Compute worker | A machine running `vibex-server worker` **[I]** that is paired *as a device* to one or more runtimes and advertises `compute_exec.v1`. |
| Client runtime | A runtime that submits jobs to a worker (one worker connection per client runtime). |
| Job | One command execution on a worker: snapshot in → output stream + exit status + artifacts out → wipe. |
| Lease | Optional short-lived warm workspace on the worker so consecutive jobs ship only deltas; wiped at lease end. |
| Workspace Snapshot | Manifest + parts (git bundle, blob packs) describing one or more workspace roots at a point in time. |
| Part / chunk | A part is one immutable byte stream (a bundle or a blob pack); it travels as fixed-size chunks. |
| Root map | Ordered `source_root → target_root` pairs (primary checkout, each worktree, optional home). |
| Port | #46 operation: snapshot + session clone + restore + rewrite, in copy or move mode. |

---

## 1. Current State (what we build on)

| Area | Fact | Evidence |
| --- | --- | --- |
| Reverse device RPC | `RemoteGateway::call_device_rpc(device_id, RemoteDeviceRpcRequestV2)` routes to a connected paired device over Direct or Relay, tracks `pending_device_rpcs`, fails with `remote_device_rpc_timeout/_aborted/_offline`. | `crates/remote/src/gateway.rs:2512`, registry impl ~`:3330-3450` **[V]** |
| RPC timeout | Per-call timeout clamped to **1–120 s** (default 15 s). A long job therefore cannot be one RPC. | `gateway.rs:3384`, `crates/core/src/remote_v2.rs` `default_device_rpc_timeout_ms` **[V]** |
| Capability advertisement | `RemoteHello.capabilities: Vec<String>` is stored per connection; `connected_device_capabilities()` exposes them; constants like `android_vscreen.v1`. | `remote_v2.rs:256`, `:656-669`; `gateway.rs:1748`, `:2489` **[V]** |
| Connection choice | Device connection ranking is hard-coded to prefer connections advertising `android_vscreen.v1`. | `gateway.rs` ~`:3330-3340` **[V]** — must generalise to "has the capability the method namespace needs" **[I]** |
| Device RPC → tool precedent | `PhoneDriver` trait, `RemotePhoneDriver::rpc` → `call_device_rpc`; `PhoneRuntime` keeps a per-device allowlist; `PhoneMcpHost::request_permission` returns `ApproveOnce / AllowForSession / Deny`. | `crates/phone/src/driver.rs`, `crates/desktop-runtime/src/phone.rs:70-110, :703-710`, `crates/phone/src/mcp.rs:58-90` **[V]** |
| Phone tools live in a separate MCP server (`vibex-phone`); delegation tools live in `vibex-use`. | | `crates/phone/src/mcp.rs` (`PHONE_MCP_SERVER_ID`), `docs/specs/runtime/vibex-use.md` §MCP transport **[V]** |
| Delegation tool catalogue | `VibexUseTool` (39 tools at the time of writing, 45 after #45 Phase 2; `ALL`), names, `tool_description`, `tool_input_schema`, capability filter in `vibex_use_tool_definitions(&VibexUseCapabilitySnapshot)`. | `crates/core/src/vibex_use.rs:909, :952, :1151, :1400, :813` **[V]** |
| MCP limits | MCP frame 256 KiB, broker 512 KiB, call timeout 30 s; `vibex_wait` `timeoutMs` 0–25,000. | `vibex-use.md` §MCP transport / Event delivery **[V]** |
| Permission levels | `RemoteDevicePermissionLevel = ReadOnly / ApproveOnly / FullControl` (plain serde enum, **not** unknown-safe). `remote_permissions_for_level` always grants `ReadProject, ReadAgentSession, ReadProviderSettings`. | `crates/core/src/remote.rs:228`, `remote_v2.rs:2167` **[V]** |
| Clone RPCs | `Export/ImportSessionCloneBundle`, `Upload/DownloadSessionCloneArtifactChunk`. Authz: export & download = `ReadAgentSession`; import & upload = `MutateAgentSession` (import audited). | `remote.rs:611-614, :1603-1650`; `crates/remote/src/lib.rs:5823-5885` **[V]** |
| Clone limits | 32 sessions/bundle, 5,000 timeline items/session, 16 MiB native artifact, 768 KiB inline, 512 KiB chunks, max 64 chunks (32 MiB) per staged artifact. | `crates/core/src/session_clone.rs:28-53` **[V]** |
| Clone staging | `<home>/session-clone-staging`, 15 min TTL swept **by mtime**; downloads don't touch mtime, so an export expires 15 min after staging regardless of progress. Chunks have no per-chunk hash; transfer ids are not bound to the requesting device. | `crates/agent/src/session_clone.rs:75-77, :2601-2850` **[V]** |
| Clone client | `vibex-remote-client` downloads/uploads chunks sequentially; detects "server lacks chunk upload" by **matching an error message substring**. | `crates/vibex-remote-client/src/backend.rs:1696-1900` (`:1871`) **[V]** |
| Clone orchestration | Desktop dialog connects source and target backends (local, remote, or ephemeral SSH tunnel) and relays bundles through itself; remote exports are batched 3 sessions at a time; import batches ≤1 MiB of inline artifacts. | `apps/desktop/src/session_clone.rs:1390, :1578-1616, :1618` **[V]** |
| Import side effect | Import only `create_dir_all`s the target dir and registers it via `WorkspaceRepository::ensure`; no files or Git. | `crates/agent/src/session_clone.rs:311-345` **[V]** |
| Single root | `SessionCloneBundle` carries one `source_workspace_root` (taken from the first session); all sessions import into one target workspace with one `workspace_mode`. Worktree sessions (different `workspace_root`) are remapped against the wrong root. | `core/session_clone.rs:353`, `agent/session_clone.rs:213-216, :335` **[V]** |
| Path rewrite | `remap_workspace_path_string` is a whole-string prefix swap. Claude import rewrites only `sessionId`/`cwd`; Codex only `session_meta.id/cwd` and `payload.cwd`. Vibex timeline (`normalize_exported_timeline`) is not rewritten at all. OpenCode/Antigravity have their own targeted rewriters. | `agent/session_clone.rs:1423, :1534-1595, :1621-1660, :709, :1978, :2351` **[V]** |
| Git plumbing | `crates/git` shells out to the `git` CLI; has `worktree_list`, `stash`, `stash_list_entries`, untracked listing via `ls-files --others --exclude-standard`, `repository_identity`. No bundle support. | `crates/git/src/lib.rs:35, :466, :1706, :1800, :1966`; worktree spec **[V]** |
| Managed worktrees | `<runtime home>/worktrees/<project_id>/<slug>-<short>`, tracked in `git_managed_worktrees`; `WorkspaceMode = CurrentCheckout / VibexWorktree`. | `crates/desktop-runtime/src/worktree.rs:3376-3402`, `crates/db/src/lib.rs:295`, `crates/core/src/workspace.rs:7` **[V]** |
| Terminal host | `AcpTerminalHost { create, kill, release, output, wait_for_exit }`; desktop impl uses `TerminalManager::create_command`, and `kill_retaining` escalates SIGTERM→SIGKILL on the process group. | `crates/agent-acp/src/runtime.rs:3433, :3500`; `crates/desktop-runtime/src/acp_terminal.rs:83-120` **[V]** |
| Archive with CAS | `AgentManager::archive_session_if_timeline_unchanged(session_id, expected_end_sequence)`. | `crates/agent/src/manager.rs:6826` **[V]** |
| Secret patterns | Regex set (PEM, provider tokens, bearer, key=value) in `redact_secrets`; filename heuristic `looks_like_secret_name`. | `crates/bot/src/redaction.rs:17-44`, `crates/config-switch/src/lib.rs:4663` **[V]** |
| Relay limits (defaults) | body 1 MiB, WS frame **2 MiB**, queue 4 MiB/connection, bandwidth 16 MiB per 1 s window per room, 120 requests/window/room, 8 devices/room. | `apps/relay-server/src/lib.rs:636-660` **[V]** |
| Binary frames | `RemoteBinaryFrameKind` (unknown-safe) with header `offset/total_size/checksum_sha256/end_of_stream`; payload ≤16 MiB. | `remote_v2.rs:70, :838-880` **[V]** |
| Pairing codes | `DesktopRuntime` can mint headless pairing codes. | `crates/desktop-runtime/src/management.rs:1402` **[V]** |

---

## Scenario A: Workspace Snapshot (shared)

### 1. Scope / Trigger

- Trigger: changing snapshot manifest/part formats, the packer/unpacker, the
  chunk transfer RPCs, limits, or secret scanning.
- New crate `crates/workspace-snapshot` **[I]** (depends on `vibex-core`,
  `vibex-git`; no runtime/UI deps). DTOs live in `crates/core/src/workspace_snapshot.rs` **[I]**
  so remote, backend, worker, and desktop share one decoder (README checklist #6).

### 2. Signatures [I]

```text
WorkspaceSnapshotManifest {
  schema: "vibex-workspace-snapshot.v1", snapshotId (UUIDv4), createdAtMs,
  source: { runtimeIdentityKey, projectId, roots: [SnapshotRoot] },
  git: Option<SnapshotGit>, files: [SnapshotRootFiles], parts: [SnapshotPartRef],
  exclusions: SnapshotExclusionSummary, secretFindings: [SecretFinding], limits: SnapshotLimits }
SnapshotRoot { rootId, kind: primary | managed_worktree | external_worktree,
  path, branch?, head?, managedWorktreeName? }
SnapshotGit { mode: none | head | all, objectFormat: sha1 | sha256, bundlePart?: partId, refs: [{name, oid}],
  prerequisites: [oid], stashes: [{index, oid, message}],
  indexTrees: [{rootId, treeOid}], worktrees: [{rootId, path, branch?, head, detached, locked}] }
SnapshotRootFiles { rootId, entries: [FileEntry], deletions: [relPath] }
FileEntry { relPath ('/'-normalised, NFC), kind: file | exec | symlink, size, sha256,
  origin: tracked_clean | tracked_modified | untracked | ignored_selected }
SnapshotPartRef { partId, kind: git_bundle | blob_pack, sha256, size, chunkBytes, chunkCount,
  blobIndex?: [{sha256, offset, len}] }       // blob_pack only; zstd frames per blob
SecretFinding { rootId, relPath, ruleId, line? }          // never the value
SnapshotSelection { includeUntracked, ignoredGlobs[], excludeGlobs[], gitMode,
  includeRoots[], maxFileBytes?, maxTotalBytes? }

SnapshotChunkUpload   { transferId, partId, chunkIndex, chunkCount, sha256, dataBase64 }
SnapshotChunkDownload { transferId, partId, chunkIndex } -> { …, sha256, dataBase64 }
SnapshotHaveQuery     { snapshotId, blobHashes[] (≤ 4096/page), gitOids[] } -> { missing[], presentPartChunks }
```

### 3. Contracts

**Packing (source side)** [I]

1. Enumerate roots: the project's primary checkout plus every worktree from
   `git worktree list --porcelain` (`vibex_git::worktree_list` **[V]**), tagging
   managed ones by joining `git_managed_worktrees` **[V]**.
2. Git section by mode:
   - `none` — no `.git`; worker default for build/test jobs.
   - `head` — `git bundle create <f> HEAD` (plus `--not <prerequisites>` when the
     receiver already has commits). Worker opt-in for jobs that need `git describe`.
   - `all` — #46 default. The source repository's `refs/` are **never mutated**.
     The packer creates a private staging repository
     `<runtime tmp>/vibex-snapshot-<snapshotId>.git` whose `objects/info/alternates`
     points at the source object store, copies the source refs into it
     (`for-each-ref` → `update-ref`), and adds the extra refs only there:
     `refs/vibex-port/<snapshotId>/stash/<n>` for each `stash@{n}` and
     `refs/vibex-port/<snapshotId>/index/<rootId>` for each root's index (a commit
     wrapping `git write-tree`). `git bundle create <f> --all` runs against the
     staging repository, which is then deleted. A crash leaves only that staging
     directory, which the runtime sweeps by prefix on start; nothing stale can be
     pushed by a later `git push --all`. The only side effect on the source is
     unreferenced loose objects from `write-tree`, which normal `git gc` removes.
     Stash *messages* go in the manifest (bundles keep no reflog).
3. Files per root: `tracked_modified` and `untracked` (non-ignored) by default;
   `ignored_selected` only when matched by explicit `ignoredGlobs`; deletions of
   tracked files listed in `deletions`. Worker jobs with `gitMode: none` include
   `tracked_clean` too (the worker has no history to check out from).
4. Hash every file with SHA-256 while reading; blobs are deduplicated by hash and
   packed into `blob_pack` parts of ≤ 64 MiB, each blob a separate zstd frame
   (zstd is already a dependency via `compress_zstd_long` **[V]**).
5. Read files without following symlinks out of the root; symlinks are recorded
   as `symlink` entries with their target string and never dereferenced.
6. Run the **secret scan hook** over selected `untracked`/`ignored_selected`
   files ≤ 1 MiB and over all file *names*. Rules: the shared regex set extracted
   from `crates/bot/src/redaction.rs` into `vibex-core` + filename rules
   (`.env*`, `*.pem`, `id_*`, `*.p12`, `credentials*.json`) reusing
   `looks_like_secret_name`. Findings carry rule id + path + line, never values.
   The UI (port) or tool result (worker) shows them; the user can exclude per file.
   Worker jobs refuse `ignored_selected` files with findings unless the call sets
   `allowSecretFiles: true` *and* the human approved it (see Scenario B §3).

**Incremental transfer** [I]

- Before sending blob packs, the sender calls `SnapshotHaveQuery`; the receiver
  answers with the hashes it lacks. Only missing blobs are packed. Receiver-side
  stores: the worker's *lease* workspace (Scenario B) or the port target's staging
  CAS (Scenario C). There is no long-lived source CAS on a worker by default.
- Git increments use bundle prerequisites: the receiver reports which tip oids it
  has (e.g. a previous port of the same repository identity) and the sender emits
  `--all --not <oids>`.
- Resumption: the receiver persists received chunk indices per `(transferId, partId)`;
  `SnapshotHaveQuery.presentPartChunks` returns them so a reconnecting sender
  skips them. Chunks are verified by SHA-256 on arrival, parts by SHA-256 on
  completion; a failed part hash discards only that part.

**Transport** [I]

- Same JSON shape as the clone chunk RPCs, but with per-chunk SHA-256, a
  `partId`, and a device/connection binding: a `transferId` is valid only for the
  `(device_id, grant_revision)` (remote) or `(runtime identity)` (worker) that
  created it — fixes the unbound clone transfer id noted in §1.
- Chunk size stays **512 KiB raw**: base64 → ~683 KiB, plus envelope and the
  Relay E2EE base64 layer (~33%) ≈ 0.95 MiB, under the 2 MiB default Relay frame
  and 4 MiB queue (`apps/relay-server/src/lib.rs:646-654` **[V]**). At the default
  16 MiB/s room bandwidth window, 1 GiB needs ≥ 64 s plus RTT; the sender keeps
  **≤ 4 chunks in flight** per transfer (bounded by the per-connection RPC semaphore).
- Direct/Tailnet MAY use binary frames instead: new `RemoteBinaryFrameKind`
  `snapshot_chunk` with `offset/total_size/checksum_sha256` (header fields exist
  **[V]**), up to 4 MiB per frame. Negotiated by capability `workspace_snapshot.binary.v1`;
  JSON chunks are the always-available fallback. Capability presence is decided
  from advertised strings, never from error-message matching.
- Staging TTL is **activity-based**: every chunk read or write refreshes the
  transfer's lease (default idle TTL 15 min, absolute cap 24 h). Staging lives in
  `<home>/snapshot-staging/<transferId>/` with private permissions
  (`ensure_private_dir` / `write_private_file_atomic` pattern **[V]**).

**Limits (defaults, configurable)** [I]

| Limit | Default | Notes |
| --- | --- | --- |
| Chunk | 512 KiB JSON / 4 MiB binary | see above |
| Blob pack part | 64 MiB | 128 JSON chunks |
| Single file | 256 MiB | larger → excluded with reason `too_large` |
| Overlay total (files) | 2 GiB port / 1 GiB worker | preview shows estimate before transfer |
| Git bundle | 8 GiB | |
| File count | 200,000 | |
| Manifest JSON | 16 MiB, sent as its own part | so a large manifest never exceeds a frame |
| Free disk precheck | receiver needs ≥ 2× declared size | fail before first chunk |

**Cross-platform rules** [I] — Windows desktops are first-class sources, targets and
clients from day one (only native Windows *workers* wait for Phase 4):

- **Byte-for-byte content.** Overlay blobs are read, hashed, packed and restored as raw
  bytes with no `core.autocrlf`/`eol`/filter conversion: the packer reads working-tree
  bytes directly (never through `git show`/smudge), and the restorer writes them directly
  and runs `git checkout` / `git read-tree` with `-c core.autocrlf=false -c core.eol=lf`
  overrides plus `GIT_ATTR_NOSYSTEM=1`, so post-verify SHA-256 checks match and no
  phantom dirty files appear across Windows ↔ POSIX ports. The source's own
  `.gitattributes` is carried as an ordinary file; the target's normal git config applies
  only after restore completes.
- **Executable bits.** Mode is taken from the git index (`100755`) for tracked files and
  from the filesystem only where it is meaningful (POSIX); a Windows source therefore
  preserves `+x` for `./gradlew` and hooks. Untracked files from a Windows source default
  to `100644` unless the manifest marks them executable.
- **Filenames.** The manifest stores NFC-normalised, `/`-separated relative paths. Before
  restoring onto a target platform the validator rejects (with the offending path) case
  collisions on case-insensitive targets, NFC/NFD collisions on APFS, and on Windows:
  `< > : " | ? *`, control characters, trailing dots/spaces, reserved device names
  (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, with or without an extension),
  and paths longer than 260 characters unless restore uses `\\?\` long paths (Windows
  restore always does). Error: `snapshot_path_unrepresentable { path, target_os, reason }`.
- **Symlinks.** Packed as link targets, never followed. On a Windows target without
  `SeCreateSymbolicLinkPrivilege` / Developer Mode, restore fails with an actionable
  `snapshot_symlink_unsupported` listing the links, unless the user chose
  `symlinks: skip` (recorded in the manifest and in the post-restore report); links are
  never silently downgraded to copies.
- **Absolute paths in metadata** (worktree roots, path rewrite maps) carry their source
  OS so the rewrite can convert drive-letter ↔ POSIX forms (§C.3).

### 4. Validation & Error Matrix [I]

| Condition | Result |
| --- | --- |
| Unknown `schema` major | `snapshot_schema_unsupported`; nothing staged |
| Path with `..`, absolute, NUL, or escaping root after normalisation | `snapshot_path_invalid`; reject the whole manifest |
| Duplicate `relPath` after case-folding on a case-insensitive target | `snapshot_path_case_collision` with both paths; port asks the user, worker job fails |
| Chunk hash mismatch / part hash mismatch | `snapshot_chunk_corrupt` (retryable, resend chunk) / `snapshot_part_corrupt` (resend part) |
| Transfer id from another device/grant | `snapshot_transfer_scope_denied` |
| Staging expired | `snapshot_transfer_expired`; sender restarts from `HaveQuery` |
| Limit exceeded | `snapshot_limit_exceeded` with `limit` diagnostic; never truncate silently |
| Insufficient disk | `snapshot_disk_insufficient` (retryable later) |
| Git bundle prerequisites missing on receiver | `snapshot_git_prerequisite_missing`; sender retries without `--not` |

### 5. Good / Base / Bad Cases

Good: a second job on the same lease ships a 3 KiB pack. Base: a Relay-only 1.2 GiB
port resumes from the chunk bitmap after a disconnect. Bad: following a symlink to
`~/.ssh`; secret values in `secretFindings`; inferring capability from an error string.

### 6. Tests Required

- `workspace-snapshot`: round-trip of a repo with 3 branches, a tag, 2 stashes,
  staged+unstaged changes, an untracked file, an ignored `.env`, a symlink, a
  deleted tracked file, and a managed + external worktree; restored tree hashes
  and `git stash list`/index equal the source.
- Path-safety fuzz (zip-slip, case collisions, NFC/NFD).
- Chunk resume: kill mid-part, resume, assert no duplicate writes and part hash.
- Relay sizing: largest JSON chunk envelope < 2 MiB after E2EE encoding.
- Secret scan: fixtures for each rule; finding never contains the value (Debug + JSON).

---

## Scenario B: Ephemeral Compute Worker (#45)

### 1. Scope / Trigger

- Trigger: worker pairing/role, `device.exec.*` RPCs, the worker job engine,
  caches, queueing, `ComputeRuntime` on client runtimes, or `vibex_remote_exec*` tools.

### 2. Topology decision [I]

The worker **pairs as a device of each client runtime**, like a phone: one outbound
authenticated v2 connection per paired runtime (Direct, Tailnet, or that runtime's
Relay room), serving reverse `device.exec.*` RPCs. This reuses `call_device_rpc` and its
abort semantics **[V]**, dials out only (NAT-friendly), makes multi-client natural
(N connections → one queue), and gives the worker no runtime authority. Rejected
alternative: worker as a runtime with desktops as clients — a desktop drives one active
runtime at a time (`apps/desktop/src/remote_client.rs`, per the issue) and the worker
would become a stateful authority.

Process: a `vibex-server worker` subcommand in `apps/server` (reuses Linux/macOS
packaging) on the `vibex-remote-client` transport **[I]**. `worker pair <code>` claims a
code minted by the client runtime (`create_pairing_code` **[V]**) and pins its identity key.

### 3. Signatures [I]

```text
REMOTE_CAPABILITY_COMPUTE_EXEC_V1          = "compute_exec.v1"
REMOTE_CAPABILITY_COMPUTE_EXEC_CONTAINER_V1 = "compute_exec.container.v1"
REMOTE_CAPABILITY_WORKSPACE_SNAPSHOT_BINARY_V1 = "workspace_snapshot.binary.v1"
RemoteDeviceRole = client | compute_worker          // new column remote_devices.role, default client

device.exec.status       {} -> WorkerStatus { os, arch, cpus, memBytes, freeDiskBytes,
                              toolchains[], isolationModes[], queue: {running, queued, mine},
                              caches[] , limits }
device.exec.lease_open   { idempotencyKey, projectKey, idleTtlMs? } -> { leaseId, expiresAtMs }
device.exec.have         SnapshotHaveQuery + leaseId?
device.exec.upload_chunk SnapshotChunkUpload
device.exec.submit       { idempotencyKey, leaseId?, manifestPart, job: JobSpec }
                              -> { jobId, state, queuePosition }
device.exec.read         { jobId, afterOffset, maxBytes ≤ 256 KiB } -> { data[stream-tagged], nextOffset, state, truncatedBefore? }
device.exec.cancel       { jobId, reason } -> { state }
device.exec.collect      { jobId } -> JobResult
device.exec.download_chunk { jobId, artifactId, chunkIndex } -> SnapshotChunkDownload-shaped
device.exec.release      { jobId? | leaseId? | cachePartition? } -> WipeReceipt
device.exec.list_jobs    { includeFinished? } -> [JobSummary]     // caller's own jobs only
device_event kinds: exec.job_state, exec.job_output (hint only), exec.worker_status

JobSpec { argv[] | shell: {command, shell: sh|bash|zsh}, cwd (relative to primary root),
  env: {k: v} (≤ 64 keys), timeoutMs (≤ 4 h), artifacts: [glob] (≤ 32),
  cache: { profiles: [cargo|npm|pnpm|yarn|gradle|pip|go], buildCache: bool },
  isolation: tempdir | container, network: allow | deny }
JobResult { exitCode?, signal?, state: succeeded|failed|cancelled|timed_out|lost,
  durations, output: {bytes, truncated}, artifacts: [{artifactId, relPath, size, sha256, chunkCount}],
  wipe: WipeReceipt }
WipeReceipt { jobId|leaseId, removedBytes, verifiedAbsent: bool, completedAtMs }
```

### 4. Contracts

**Role and permissions (client-runtime side)** [I]

- A `role = compute_worker` device gets an **empty** action-class set: every business
  RPC from it fails `remote_permission_denied` regardless of `permission_level`, because
  even `read_only` grants `ReadProject`/`ReadAgentSession` (`remote_permissions_for_level`
  **[V]**). Role is a separate field, not a new `RemoteDevicePermissionLevel` variant,
  because that enum is not unknown-safe (`crates/core/src/remote.rs:228` **[V]**) and older
  clients listing devices would fail to decode it.
- `compute_exec.v1` is honoured only from a `compute_worker` device; the role is fixed
  when the pairing code/offer is minted.
- **Minting is separate from client pairing.** A worker code is created only by a
  dedicated action ("Add compute worker" in Remote access, or
  `vibex-server worker pair --runtime <url>` on the worker printing a code the desktop
  confirms). The role is stored server-side on the pairing record (a `device_role`
  column next to the code/offer hash), never read from the claim body, and never
  appears in offers rendered for phones or desktops.
- **Binding is enforced both ways at claim time.** A worker claim presents
  `client_type = compute_worker` in its hello; a regular code claimed by a worker, or a
  worker code claimed by a phone/desktop/TUI client, fails with
  `remote_pairing_role_mismatch` and consumes nothing (the code stays claimable by the
  intended kind until it expires).
- `ComputeRuntime` **[I]** (`crates/desktop-runtime/src/compute.rs`, mirroring
  `PhoneRuntime`) keeps a per-worker enable flag (like `set_device_allowed` **[V]**)
  and a `RemoteComputeDriver` that wraps `call_device_rpc`. Generalise the gateway
  connection ranking to prefer connections carrying the capability required by
  the method prefix (`device.phone.*` → `android_vscreen.v1`, `device.exec.*` →
  `compute_exec.v1`).

**Worker-side trust (exec-only)** [I]

- The worker accepts only `device.exec.*` from runtimes it paired with and
  pinned; it exposes no files, terminals, or sessions of its own. Its identity for
  partitioning is the client runtime's pinned identity key.
- Worker config `<worker home>/compute-worker.json` (camelCase, ≤ 16 KiB, unknown
  fields rejected — same rules as `vibex-use.json` **[V]**): `maxConcurrentJobs`,
  `perClientRunning`, `perClientQueued`, `maxQueue`, `allowNetwork`,
  `isolation`, `envAllowlist`, `cache.{enabled, buildCacheEnabled, maxBytes, shareAcrossClients}`,
  per-client overrides (allow/deny, quotas).
- Jobs run as the worker's OS user; recommended install creates a dedicated
  unprivileged `vibex-worker` user **[I]**. No `sudo`, no access to the user's home.

**Job lifecycle** [I]

```text
submit ─► queued ─► preparing (receive/verify snapshot, materialise) ─► running
   └──────────────► rejected                  ├─► succeeded | failed | timed_out
                                              └─► cancelled
any state ─► wiping ─► (terminal state + WipeReceipt)      worker restart ─► lost
```

1. `submit` is idempotent by `(client identity, idempotencyKey)`; same key with a
   different `JobSpec` fingerprint → `idempotency_payload_conflict` (vibex-use rule **[V]**).
2. Snapshot parts must be complete and hash-verified before `preparing` ends.
3. Materialise into `<worker home>/jobs/<jobId>/ws/` (0700), never a shared `/tmp`.
   Lease jobs materialise into `<worker home>/leases/<leaseId>/ws/` and apply
   deltas (changed blobs + deletions) per job.
4. Spawn in its own process group with piped stdout/stderr **[I]** (the terminal
   crate's `TerminalManager::create_command` is PTY-backed **[V]**; a pipe spawn keeps
   streams separable). On Linux also use a cgroup v2 scope when available so orphaned
   grandchildren die **[I]**. Output goes stream-tagged into a ring-buffered spill file
   (last 64 MiB); `exec.job_output` events (≤ 64 KiB, coalesced per 100 ms) are hints
   only — `device.exec.read` by offset is authoritative (Remote Protocol "Reconnect
   Semantics" **[V]**).
5. Artifacts: globs resolved inside the job workspace only (no symlink escape),
   ≤ 1 GiB total / 256 MiB per file, hashed, staged for `download_chunk`.
6. **Wipe** on `release`, collect + 10 min grace, lease idle TTL, timeout + grace,
   client unpaired/revoked, and worker startup (crash sweep of `jobs/*`, `leases/*`).
   Wipe = kill process group (TERM → KILL after 5 s, like `kill_retaining` **[V]**) →
   recursive delete without following symlinks → verify absence → `WipeReceipt` in the
   worker ledger. Staged artifacts live in the job dir and go with it.
7. Cancel from the desktop kills the whole process tree and returns once the
   kill is observed; a cancel during `preparing` aborts materialisation.

**Caches** [I]

- Off by default, two classes. *Dependency caches* (third-party: cargo registry/git,
  npm/pnpm/yarn, gradle `modules-2`, pip, Go modules) via env (`CARGO_HOME`,
  `npm_config_cache`, `GRADLE_USER_HOME`, `PIP_CACHE_DIR`, `GOMODCACHE`). *Build caches*
  (`target/`, gradle build cache) are a separate opt-in (`buildCacheEnabled`) because
  they can embed generated source and weaken "no source persists"; the UI says so.
- Key `<worker home>/caches/<partition>/<profile>/<sha256(lockfile + toolchain id)>`;
  partition = `(client runtime identity, project key)` (project key = root-commit oid
  hash, else root path hash). `shareAcrossClients` applies to dependency caches only.
- One writer per key (file lock); LRU to `maxBytes` (20 GiB); listed in
  `device.exec.status`; cleared via `device.exec.release { cachePartition }`.

**Queue and fairness** [I]

- One queue per worker: `maxConcurrentJobs` `max(1, cpus / 8)`, `perClientRunning` 1,
  `perClientQueued` 4, `maxQueue` 32; round-robin across clients, FIFO within one;
  admission atomic in the worker's SQLite ledger (README checklist #2).
- `compute_queue_full` / `compute_client_quota_exceeded` are retryable (`retryAfterMs`).
  After a worker restart, running jobs become `lost` (never re-run); queued jobs survive
  only if their snapshots are intact.

**Agent tools (via `vibex-use`)** [I]

New `VibexUseTool` variants, gated by a new capability snapshot field
`remote_exec_available` (true when ≥ 1 enabled worker is connected), filtered in
`vibex_use_tool_definitions` like `RenderHtml` **[V]**. `vibex_discover` gains a
`workers` section (id, label, os/arch, queue depth, isolation modes).

```json
{ "name": "vibex_remote_exec",
  "inputSchema": { "type": "object", "required": ["idempotencyKey", "command"],
    "properties": {
      "idempotencyKey": { "type": "string", "maxLength": 128 },
      "command":   { "type": "string", "description": "Shell command run with sh -c in cwd." },
      "argv":      { "type": "array", "items": { "type": "string" }, "description": "Alternative to command; no shell." },
      "workerRef": { "type": "string", "description": "vibex://worker/<id>; default = least-loaded enabled worker." },
      "cwd":       { "type": "string", "description": "Relative to the session workspace root." },
      "env":       { "type": "object", "additionalProperties": { "type": "string" }, "maxProperties": 64 },
      "artifacts": { "type": "array", "items": { "type": "string" }, "maxItems": 32 },
      "timeoutMs": { "type": "integer", "minimum": 1000, "maximum": 14400000 },
      "cache":     { "type": "array", "items": { "enum": ["cargo","npm","pnpm","yarn","gradle","pip","go"] } },
      "git":       { "enum": ["none", "head"], "default": "none" },
      "includeIgnored": { "type": "array", "items": { "type": "string" } },
      "keepWarm":  { "type": "boolean", "description": "Reuse/open a lease so the next call ships only changes." },
      "waitMs":    { "type": "integer", "minimum": 0, "maximum": 25000 } } } }
```

- Returns within the 30 s MCP call budget **[V]**: `{ jobRef, state, queuePosition,
  output (tail ≤ 16,000 chars), nextOffset, exitCode? }`. If the job finishes
  inside `waitMs` the result is complete.
- `vibex_remote_job` `{ jobRef, afterOffset?, maxChars ≤ 64,000, waitMs ≤ 25,000 }` →
  output page + state + `JobResult` once terminal. Same read caps as `vibex_read_session` **[V]**.
- `vibex_remote_job_cancel` `{ jobRef }` → state after kill observed.
- Job ↔ session mapping: the caller's `VibexUseActor.session_id` **[V]** resolves the
  session `workspace_root`; the snapshot is taken from that root (and only that
  root — a worktree session ships its worktree). `cwd` must stay inside it.
  Artifacts land in `<runtime home>/compute-jobs/<jobId>/artifacts/` and the result
  lists absolute local paths; copying into the workspace is a normal agent edit
  that goes through the agent's own permission mode.
- Each job is recorded in a client-side ledger `compute_jobs` **[I]** (job id, worker,
  session, task ref, idempotency key, spec fingerprint, state, exit, artifact paths)
  and appears in the timeline as a `Command` item (`CommandPayload { command, cwd,
  status, exit_code, output_summary }` **[V]**) with a `raw_extension` carrying `jobRef`.
- Approval: the first `vibex_remote_exec` per (session, worker) raises a permission
  request modelled on `PhoneApprovalRequest` with `ApproveOnce / AllowForSession /
  Deny` **[V]**, showing worker name, command, env keys, ignored files, and secret
  findings. Sessions in a "bypass permissions" safety mode still need the per-worker
  enable flag set by a human.
- Phase 3 (optional) **[I]**: a `RemoteAcpTerminalHost` implementing
  `AcpTerminalHost` **[V]** that transparently routes matching ACP `terminal/create`
  commands (user-configured patterns such as `cargo test*`) to the worker.

**OS-neutral worker abstractions** [I]. Process-tree teardown, private directory
creation and shell execution sit behind one `WorkerPlatform` trait in the worker crate:
`spawn(job) -> ProcessTree` (Unix process groups, cgroup v2 when available; Windows Job
Objects later), `private_dir(path)` (`0700` on POSIX; owner-only ACL on Windows),
`shell(command)` (POSIX `sh -c`; `pwsh -NoProfile -Command` / `cmd /C` on Windows) and
`wipe(path)` (no symlink following on any OS). The protocol and manifest name no OS
primitives, so a native Windows worker in Phase 4 needs a new trait implementation, not
a protocol or manifest change. `device.exec.status` reports `os`, `arch` and the shells
the worker offers so clients can pick `argv` vs `command` forms.

### 5. Validation & Error Matrix [I]

| Condition | Result |
| --- | --- |
| No enabled worker connected | Tool hidden; direct call → `capability_unavailable` |
| Worker device lacks `compute_worker` role | `remote_permission_denied` for its business RPCs; exec routing refused |
| Worker drops last socket mid-job | Pending RPCs `remote_device_rpc_aborted` **[V]**; job keeps running on worker; client marks `disconnected` and reconciles via `list_jobs` on reconnect |
| Reconnect after worker restart | Running jobs reported `lost` with `WipeReceipt` |
| `cwd` / artifact glob escapes workspace | `compute_path_invalid` before submit |
| `env` key not on worker allowlist | `compute_env_denied` listing keys (values never echoed) |
| Ignored file with secret finding, not approved | `compute_secret_file_blocked` |
| Queue / client quota | `compute_queue_full` / `compute_client_quota_exceeded`, retryable |
| Timeout | state `timed_out`, process tree killed, partial output retained until wipe |
| Wipe could not verify absence | state keeps `wipe_failed`; worker stops accepting jobs (`compute_worker_unhealthy`) until an operator clears it |

### 6. Good / Base / Bad Cases

Good: desktops A and B run `cargo test` concurrently, admission alternates, both see
live output and exit codes, and afterwards only `caches/` (if enabled) remains. Base: a
`keepWarm` series ships the tree once, then deltas; the lease is wiped 10 min after the
last job. Bad: forwarding the desktop's environment; predictable `/tmp` dirs; auto-rerunning
a `lost` job; treating `exec.job_output` events as complete output.

### 7. Tests Required

- Core serde golden tests for every `device.exec.*` DTO; unknown-capability safety.
- Gateway: capability-aware connection selection; `compute_worker` role denied every
  `RemoteActionClass`; reverse RPC abort on disconnect.
- Worker engine: process-tree kill (grandchild sleeping), wipe verification,
  crash-sweep on startup, cache key stability, round-robin fairness with 2 clients ×
  5 jobs, idempotent submit/conflict.
- vibex-use: tool hidden without capability, 30 s budget respected with `waitMs`,
  approval gating, timeline `Command` projection.
- Acceptance (from #45): worker paired to two desktops; `cargo test` live output +
  exit code; no source after job; desktop cancel kills the process tree.

### 8. Phase 1 Implementation Notes (#45)

What shipped in the first #45 PR, and where it refines the sections above. No job
runs yet.

**Wire.** `RemoteClientType::ComputeWorker` (`compute_worker`) joins the unknown-safe
client types, and `RemoteDeviceRole { Client (default), ComputeWorker, Unknown }` is
a new unknown-safe enum in `crates/core/src/remote_v2.rs`. An unknown role grants
nothing. The constants are `REMOTE_CAPABILITY_COMPUTE_EXEC_V1`, the
`compute_exec.` prefix, `REMOTE_DEVICE_RPC_EXEC_STATUS` and
`REMOTE_COMPUTE_WORKER_PAIRING_CLAIM_PATH`. `ComputeExecStatusRequest`/`Response`
(`crates/core/src/compute_exec.rs`) carry `workerVersion`, `protocol`, `os`,
`arch`, `shells`, `capacity { cpus?, maxConcurrentJobs, acceptingJobs }` and
`queue { running, queued, mine }`. Toolchains, memory, disk, isolation modes,
caches and limits from §B.3 come with the job engine; every DTO tolerates
unknown fields, so adding them later is not a breaking change.
`RemoteAuthContext.deviceRole` is additive and is omitted for clients.
`RemoteDeviceDetail` and the pairing offer DTOs are unchanged, so the role
appears in no offer or device list in this phase.

**Storage.** Migration 99 `remote_device_roles` adds
`device_role TEXT NOT NULL DEFAULT 'client'` to `remote_devices` and to
`remote_pairing_codes`, which holds both codes and offers. The field lives on the
DB records (`RemoteDeviceRecord`, `RemotePairingCodeRecord`,
`RemotePairingOfferRecord`), not on a wire DTO.

**Minting and claiming.** Two entry points mint a worker code:
`RemoteTrustService::create_compute_worker_pairing_code`, which the CLI exposes as
`vibex-server pairing-code --compute-worker` and `RemoteHandle` as
`create_compute_worker_pairing_code` for a later desktop "Add compute worker"
action. Offers are always `client` in this phase. The claimant's kind comes from
the **entry point** it posts to, not from a field in the claim body: workers post to
`POST /api/v2/pairing/worker/claim` and clients keep `/api/v2/pairing/code/claim`.
So existing claim bodies are unchanged. A code minted for the other kind fails
`remote_pairing_role_mismatch` (HTTP 403) before anything is written, and the
refusal is audited as `PairingCodeRejected`. The device row takes its role from
the pairing record. This replaces the "worker claim presents `client_type` in its
hello" wording in §B.4. The hello is still checked on every connection (next
paragraph).

**Enforcement.**

- `remote_permissions_for_device(level, role)` returns no action classes for any
  role but `client`. `ServerInfo.devicePermissions` uses it, and
  `RemoteTrustService::authorize_action` denies all action classes for those roles.
- The gateway also refuses every v2 RPC from such a device before dispatch, with
  `remote_permission_denied`. It accepts no subscription topic from it.
- At connect, `verify_hello_device_identity` requires the hello's `clientType` to
  match the stored role in both directions (`remote_device_role_mismatch`). On
  Direct the socket closes with `PolicyViolation` and retry `Never`, which the
  client surfaces as `remote_handshake_refused`. On Relay the error evicts the
  session, as does a hello whose identity proof fails, and a Relay hello changes
  the connection's capabilities only after both checks pass.
- The two roles advertise disjoint capability sets, on both Direct and Relay:
  `compute_exec.*` is dropped from any hello that is not a worker's, and a
  worker keeps nothing else (no `android_vscreen.*` or `phone_frame_ack.v1`).
- A worker's `DeviceEvent` frames and `PhoneScreenFrame` binaries are refused
  (`remote_device_role_frame_forbidden` on Relay, a `PolicyViolation` close for
  a Direct device event), so it cannot mark itself phone-ready or feed the phone
  tooling. The phone device list shows client devices only.
- A worker connection starts no agent event pumps.
- A role never changes once a device row exists. A claim whose identity key
  already belongs to a device of the other role fails
  `remote_pairing_role_mismatch` without writing anything, and
  `RemoteDeviceRepository::upsert` never rewrites `device_role` on conflict.
- `POST /api/v2/pairing/worker/claim` shares the per-peer unauthenticated
  request budget with the other claim endpoints.

**Connection selection.** `remote_device_rpc_target_role(method)` names the one
role a device RPC may reach: `device.exec.*` goes to compute workers only, and every
other namespace, `device.phone.*` included, to clients only.
`remote_device_rpc_capability_requirement(method)` maps
`device.exec.*` to `compute_exec.v1`, which is *required*: with no capable connection
the call fails at once with `remote_device_capability_unavailable`, and with no
connection at all with `remote_device_offline`. A device that is connected but has
the wrong role fails the same way. `device.phone.*` maps to
`android_vscreen.v1`, which is only *preferred*, as before. The capable connection
ranks first, then Direct before Relay, then the most recent activity.

**Worker skeleton.** The worker lives in `apps/server/src/worker/` (the
`vibex-server worker` subcommands `pair`, `run`, `status` and `runtimes`), not in its
own crate yet. It can move into a crate when the job engine needs one. `worker pair`
takes the `--link` printed by `pairing-code --compute-worker`, which carries the
pinned certificate, or `--runtime URL --code CODE`. It stores each runtime's grant
and identity key in `<worker home>/runtimes.json`: mode `0600` in a `0700` home on
Unix, keyed by `serverId`. The worker home is `--home`, else `VIBEX_WORKER_HOME`,
else `<VIBEX_HOME>/compute-worker`.

`worker run` holds one Direct connection per runtime and reconnects with capped
backoff. It stops for a runtime that revoked, deleted, superseded or refused its
grant, and exits with `worker_runtimes_stopped` once no runtime is left. `worker
pair` presents the identity key already stored for a runtime at the same URL, so
re-pairing replaces the grant on the existing device row instead of orphaning it. It connects with
`clientType = compute_worker` and a per-connection `compute_exec.v1` capability,
through the new `RemoteClientConfig.extra_capabilities` field, so the
process-wide capability list is untouched. It answers only `device.exec.status`.
Other `device.exec.*` methods get `compute_exec_method_unsupported`, and anything
else gets `remote_device_rpc_method_unsupported`. `WorkerPlatform` has only `os`,
`arch`, `shells` and `cpus` for now; `spawn`, `private_dir` and `wipe` join it in
Phase 2. Shells are probed on `PATH`: `sh` is always listed, then `bash` and
`zsh` on POSIX; on Windows `pwsh` and `powershell` come first and `cmd` is always
listed.

**Deferred from the first PR row.** Worker pairing and connection over Relay
(the gateway side already enforces role and capability there), desktop UI for
"Add compute worker" and a role badge in device lists, a `ComputeRuntime` and
per-worker enable flag on the client runtime, and `compute-worker.json`.

### 9. Phase 2 Implementation Notes (#45)

What the second #45 PR ships (the ephemeral job engine, the requester runtime,
the agent tools and the desktop status view), and where implementation forced
a change to §B.3–§B.5.

**Capability and routing.** A worker that runs jobs advertises a second
capability, `compute_exec.jobs.v1`, next to `compute_exec.v1`. The gateway's
`remote_device_rpc_capability_requirement` now requires it for every job
method, so a Phase 1 worker (status only) and a native Windows worker are
never sent one: the call fails `remote_device_capability_unavailable` on the
runtime before reaching the device. Status, and any `device.exec.*` method a
newer runtime adds, still need only `compute_exec.v1`. Like every compute
capability it is stripped from a client's hello. `ComputeExecMethod`
(`crates/core/src/compute_exec.rs`) classifies the methods exhaustively:
`status`/`read`/`list_jobs` are read-only; `submit`/`upload_chunk`/`cancel`/
`release` change state; `submit` and `cancel` get per-call audit rows on the
runtime (uploads are covered by the submit row, which states the bytes shipped).
Old peers see nothing new: no client-facing DTO, offer, device list or audit
vocabulary changed (see Audit).

**Methods (refines §B.3).** `submit` declares the job and its parts up front and
creates the job directory; the parts are then uploaded *into that job* with
`upload_chunk`, and the job queues itself once every part has arrived and its
whole-part SHA-256 matches. This replaces the separate `have`/`upload_chunk`
transfer and the `manifestPart` argument: binding the upload to the job keeps
everything the job shipped under one directory, one quota and one wipe, and
leaves no transfer staging behind. `collect` is folded into `read` (a settled
job's view carries its exit status and receipt). `lease_open`, `have` and
`download_chunk` wait for Phase 3 (leases, incremental transfer, artifacts).

```text
device.exec.submit       { idempotencyKey, job: ComputeJobSpec, parts: [ComputeSnapshotPart] }
                           -> ComputeJobView (state receiving)       parts[0] is the manifest
device.exec.upload_chunk { jobId, partId, chunkIndex, sha256, dataBase64 } -> ComputeJobView
device.exec.read         { jobId, afterOffset, maxBytes ≤ 256 KiB }
                           -> { job, output: [{stream, offset, len, text}], nextOffset, truncatedBefore }
device.exec.cancel       { jobId, reason? } -> ComputeJobView (settled, with receipt)
device.exec.list_jobs    {} -> { jobs: [ComputeJobView] }           the caller's own jobs only
device.exec.release      { jobId } -> ComputeJobView                 drops retained output
ComputeJobSpec { command | argv, shell?, cwd, env, timeoutMs, maxOutputBytes, maxDiskBytes }
ComputeWipeReceipt { jobId, reason, removedFiles, removedDirs, removedSymlinks, removedBytes,
                     manifestSha256?, receivedBytes, verifiedAbsent, wipedAtMs, errorCode? }
```

Job states are `receiving → queued → preparing → running → wiping →
succeeded | failed | cancelled | timed_out | lost`; wipe reasons are
`completed | cancelled | timed_out | limit_exceeded | disconnected | revoked |
shutdown | crash_recovery`. Both enums decode an unknown value as `unknown`.
The receipt's `manifestSha256` ties it to exactly what was shipped. Phase 2
accepts only single-root, `gitMode: none` snapshots, packed with the new
`PackOptions::single_root` (a worktree session ships its worktree alone, as the
primary root); `git: head` and `includeIgnored` wait for Phase 3, so a job never
receives history or ignored files.

**Worker engine** (`apps/server/src/worker/engine.rs`, Linux/macOS). Every job
lives under `<worker home>/jobs/<jobId>/` (`0700`): `snapshot/` (received
parts, deleted after materialising), `ws/` (the workspace), and private
`home/` and `tmp/`. The job's metadata (owner, manifest hash, process group)
is kept outside it, in `<worker home>/jobs-meta/<jobId>.json`, so the job
cannot rewrite what the crash sweep later trusts. The
process runs in its own process group with a cleared environment: `PATH` from
the worker, `HOME`/`TMPDIR` inside the job directory, `LANG`, and only the
`env` names on the worker's allowlist (`compute-worker.json`, defaults to
build-tuning names such as `RUST_LOG`, `CI`, `NODE_ENV`). Loader, path, shell
startup and interpreter preload variables can never be set, whatever the
allowlist says: `LD_*`, `DYLD_*`, `PATH`, `HOME`, `TMPDIR`, `BASH_ENV`, `ENV`,
`ZDOTDIR`, `BASH_FUNC_*`, `NODE_OPTIONS`, `PYTHONSTARTUP`/`PYTHONPATH`,
`PERL5OPT`, `RUBYOPT`, `JAVA_TOOL_OPTIONS`, `GIT_SSH_COMMAND`, `VIBEX_*` and
similar (`compute_env_name_is_reserved`). `cwd` must resolve, after links, inside `ws/`. Limits:
`timeoutMs` (kill → `timed_out`), `maxOutputBytes` (the newest bytes are kept,
`truncatedBefore` says what was dropped), `maxDiskBytes` (declared file sizes
are checked before materialising; the job directory is measured every 2 s and
a directory the walk cannot read counts as over quota → `failed` with
`compute_disk_quota_exceeded`), plus the worker ceilings in
`ComputeWorkerLimits`, the per-runtime waiting quota and the queue size.
Scheduling is round-robin across runtimes and FIFO within one.

*Teardown* is always kill → wipe → receipt. Kill signals the process group
(`SIGTERM`, `SIGKILL` after 5 s, and `SIGKILL` again once the leader is gone so
background children die too). The wipe walks top-down through directory
descriptors: each entry is checked with `fstatat(AT_SYMLINK_NOFOLLOW)`, a
directory is given `u+rwx` with `fchmodat` through its *parent's* descriptor
(so a `chmod 000` directory never has to be readable to be unlocked — this
works for an unprivileged worker user), then opened with `O_NOFOLLOW` and its
device/inode compared with what `fstatat` saw before it is descended. Links
are never followed. It then deletes with `remove_dir_all` and verifies
absence. A wipe that cannot verify absence marks the worker
`compute_worker_unhealthy`: it refuses new jobs until an operator restarts it
(the start-up sweep retries the wipe). Receipts are appended to
`<worker home>/receipts.jsonl` (`0600`, newest 500 kept; appends and rotation
are serialised by one lock, and rotation writes a synced temporary file and
renames it over the ledger) and reloaded on start,
so a runtime that asks after a restart still gets them.

*Cancellation paths*: `cancel` from the runtime; the runtime's connection
staying away past `disconnectGraceMs` (default 2 min — a short drop costs
nothing); the runtime revoking or deleting the worker (immediately); a stalled
upload (no chunk for 5 min); worker shutdown (Ctrl-C cancels and wipes every
open job before exiting); and worker start (every directory found under
`jobs/` is wiped and reported `lost` with a `crash_recovery` receipt; on Linux a
surviving process group is killed first, but only if its leader's working
directory is inside that job). A `lost` job is never re-run. Output stays in
memory for 30 min after a job settles (or until `release`); summaries and
receipts are listed for 24 h.

**Native Windows.** `WorkerPlatform::jobs_unsupported_reason` is
`compute_platform_unsupported` on non-Unix hosts. Such a worker starts no engine,
does not advertise `compute_exec.jobs.v1`, reports `acceptingJobs: false` with
`jobsUnavailableReason`, and answers any job method with
`compute_platform_unsupported` ("run the worker under WSL2, Linux or macOS").
Phase 4 adds a `WorkerPlatform` implementation; the protocol does not change.

**Runtime side** (`crates/desktop-runtime/src/compute.rs`, all OSes).
`ComputeRuntime` keeps the per-worker *enable for agents* flag
(`<runtime home>/compute-workers.json`, off for every new pairing — pairing a
worker never lets an Agent use it on its own), the `compute_jobs` ledger
(migration 105: job, session, worker, idempotency key, request fingerprint,
redacted command summary, state, exit, receipt; never env values or output),
and a driver task per job:

1. pack the session's checkout with `single_root` + `gitMode: none` + worker
   limits into `<runtime home>/compute-jobs/<jobId>/` (deleted after upload,
   and at every start);
2. raise a `PermissionRequest` (risk `command`) through the existing approval
   flow — worker name, platform and device id, the redacted command, directory,
   env *names*, file count/size/root with the first paths, secret findings,
   limits, and what happens afterwards. `Always allow for this session` covers
   later runs of that session on that worker (in memory only) — but not a run
   whose snapshot has secret findings (that always asks), and not after the
   worker is disabled (disabling revokes the session grants). After the card
   is answered the worker must still be enabled, or the job ends `denied`
   (`compute_worker_disabled`) without being submitted. A job cancelled while
   its card is open, or a card that times out, withdraws the card (row
   `expired` plus a timeline resolution, so no client keeps a stale card).
   When the session works in a subdirectory, the card names the checkout
   actually packed. There is no
   bypass: a session in a bypass permission mode still gets the card, and a
   read-only Look Around Bot run is not offered the tool at all. Remote
   devices resolve the card with their usual permission level (a `read_only`
   device cannot approve it);
3. `submit`, then upload 512 KiB chunks (each carries its SHA-256; a corrupt
   or timed-out chunk is resent up to three times);
4. poll `read` every 500 ms, mirroring up to 4 MiB of output by offset, until
   the worker settles the job; then `release` it. A worker that is unreachable
   is waited for up to 15 min (it cancels and wipes on its own after its grace
   period); one that forgot the job is asked `list_jobs`, else the job is
   `lost`. A runtime restart settles its unfinished rows as `lost`
   (`compute_runtime_restarted`) — the worker wipes them after its grace period
   and keeps the receipts.

**Agent tools.** `vibex_remote_exec`, `vibex_remote_job` and
`vibex_remote_job_cancel` are `VibexUseTool` variants in the shared catalogue. `exec` is
offered only when `remoteExecAvailable` (a human-enabled worker is connected
and advertises jobs); `job`/`cancel` also while `remoteJobsAvailable` (the
session has jobs), so an Agent can still read and cancel while its worker is
away. Changes from §B.4: there is no `artifacts`, `cache`, `git`,
`includeIgnored` or `keepWarm` yet (Phase 3); `maxOutputBytes` and `shell` are
added. `vibex_remote_job` is read-only (the ACP layer auto-approves it like
`vibex_wait`); `exec` and `cancel` are not, so the agent CLI applies its own
permission mode on top of the Vibex card. Idempotency is per session and key,
recorded in the compute ledger rather than the Vibex-use operation ledger
(whose start-up replay must never re-run a job); the fingerprint is the
request minus `waitMs`. `waitMs` ≤ 25 s, and the broker allows the call
`waitMs + 15 s`. Jobs are visible to the session that started them only. The
`Command` timeline projection of §B.4 is deferred; the tool call itself is in
the timeline.

**Audit.** Per-call `remote_audit_logs` rows against the worker device, with a
`compute_job:<id>` (or `compute_worker`) target: worker enabled/disabled, job
submitted (command SHA-256 and a redacted 200-character prefix, cwd, env names,
files and bytes shipped), job not approved (`mutation_denied`), cancel
requested, and job settled with its full receipt (`mutation_denied`/`failed`
when the wipe was not verified or no receipt came back). They reuse the
existing `mutation_allowed`/`mutation_denied` actions and the `device` target
kind because `RemoteAuditAction`/`RemoteAuditTargetKind` are not unknown-safe
and phones decode audit lists.

**Known limits (flagged for review).** A job runs as the worker's OS user, as
§B.4 and §9 decision 1 accept: it can read whatever that user can, including
`<worker home>/runtimes.json` (the grants of every runtime the worker is paired
with). Run the worker as a dedicated user, and as separate users for mutually
untrusted runtimes, until Phase 3 container/Landlock isolation. A process that
leaves the process group (`setsid`) escapes the kill; if it then defeats the
wipe, the worker turns unhealthy rather than accepting more jobs. Network
access is not restricted (`network: deny` is a Phase 3 isolation mode).
Non-git workspaces cannot be shipped yet (`snapshot_not_a_git_repository`).

**Desktop status view.** Settings → Tools & Control → *Compute workers*
(`crates/vibex-settings-ui/src/sections_compute.rs`, host
`apps/desktop/src/app_compute_workers.rs`), for the local runtime only (a
desktop attached to a remote runtime shows the page as unavailable). It lists
paired workers with health (ready, not taking jobs and why, update needed,
offline, revoked), platform, version and queue, the *Allow agents to run jobs*
switch, and — wherever a worker is enabled — the caveat that jobs run as the
worker's OS user, with the dedicated-user advice. *Add compute worker* mints a
compute-worker code (the Phase 1 action) and shows the
`vibex-server worker pair --link …` command when the runtime is reachable over
Tailscale or Direct, or the `--runtime URL --code` form otherwise. Jobs show
state, duration, exit code, output size, a Cancel button while open, and the
receipt (counts, bytes, verified or not, manifest hash) once wiped; the page
refreshes every 2 s while a job is open and re-reads the job list whenever the
runtime announces a job change (so jobs an agent starts appear on their own);
each action (toggle, cancel, pairing) has its own task, so one never drops
another, and a pairing code disappears once its 10-minute lifetime ends. Every string has rows for all ten
shipped languages.

**Deferred.** Phase 3: leases, `have`/incremental
transfer, dependency/build caches, artifacts, container isolation and
`network: deny`, `git: head`, ignored files, fairness tuning, the timeline
projection. Phase 4: native Windows worker. Worker pairing and connection over
Relay remain deferred from Phase 1.

---

## Scenario C: Project Port (#46)

### 1. Scope / Trigger

- Trigger: Session Clone workspace payload, restore of refs/stashes/worktrees,
  root-map path rewriting, move mode, or target-path conflict handling.

### 2. Signatures [I]

```text
// New backend + remote operations (WorkspaceBackend / RemoteWorkbench family)
ExportWorkspaceSnapshot   { projectId, selection: SnapshotSelection } -> { manifest, transferId }
PreviewWorkspaceSnapshot  { projectId, selection } -> { sizes, fileCounts, exclusions, secretFindings }
DownloadWorkspaceSnapshotChunk  SnapshotChunkDownload
PrepareWorkspaceImport    { manifest, targetRootPlan: RootPlan } -> { importId, conflicts[], have: SnapshotHaveResult }
UploadWorkspaceSnapshotChunk    SnapshotChunkUpload (+ importId)
CommitWorkspaceImport     { importId, idempotencyKey } -> { roots: [{rootId, targetPath, workspaceId}], verified: bool }
AbortWorkspaceImport      { importId }

RootPlan { primaryTarget, worktrees: [{rootId, targetPath? (default per §3)}], onExisting: refuse | adopt_same_repo }
PathRewriteMap { pairs: [{source, target}] /* longest-first */, sourceHome?, targetHome?,
                 sourceStyle: posix|windows, targetStyle }
SessionCloneImportRequest += { rootMap?: PathRewriteMap, workspaceBySourceRoot?: {sourceRoot: workspaceId},
                               rewriteProse: bool (default false) }
SessionCloneExportRequest += { includeAllProjectRoots: bool }   // per-session source root kept
ExportedCloneSession      += { sourceWorkspaceRoot, sourceWorkspaceMode, timelineEndSequence }
PortMode = copy | move
```

Permissions **[I]**: **no new `RemoteActionClass` in v1.** `RemoteActionClass`
(`crates/core/src/remote.rs:440` **[V]**) is a plain `snake_case` enum without an
unknown fallback, and `remote_permissions_for_level` serializes it into
`RemoteHelloAckV2.device_permissions` and `RemotePairingOfferSummary.granted_permissions`
**[V]**; a new variant would make existing mobile/desktop/TUI clients fail to decode the
handshake or a pairing offer. Instead, export/preview/download are gated server-side on
`permission_level == FullControl` **and** the existing `MutateFile` + `MutateGit`
classes; `PrepareWorkspaceImport`/`Upload`/`Commit` require `MutateFile` + `MutateGit`.
Today clone export needs only `ReadAgentSession` **[V]**, which is acceptable for
transcripts but too weak for a whole tree including ignored `.env` files. A
finer-grained class can come later, only after `RemoteActionClass` gains an unknown-safe
fallback and that has shipped for a release cycle.

### 3. Contracts

**Orchestration** [I] — extends the existing dialog flow in
`apps/desktop/src/session_clone.rs` (phases `LoadingSource → ConnectingTarget →
Ready → Cloning → Completed` **[V]**) with a *Workspace* step:

1. Preview: sizes, roots, branches/stashes/worktrees, exclusions, secret findings,
   per-file toggles for untracked/ignored.
2. Source `ExportWorkspaceSnapshot` → target `PrepareWorkspaceImport` (conflicts +
   have-set) → stream chunks source→desktop→target, ≤ 4 in flight, never buffering a
   whole part (today `vibex-remote-client` reassembles artifacts in memory **[V]**).
3. `CommitWorkspaceImport` → target roots + workspace ids.
4. Session clone with `rootMap` + `workspaceBySourceRoot` (each session lands in its
   own root's workspace), then move-mode finalisation (below).
A persisted desktop journal (`port_jobs` **[I]**) lets the dialog resume after restart.

**Restore on target** [I] (inside `CommitWorkspaceImport`, all in a staging dir
`<target parent>/.vibex-port-<importId>/` then renamed into place on the same
filesystem; any failure removes staging and leaves the target untouched):

1. `git init` → `git fetch <bundle> 'refs/*:refs/*'` with
   `refs/vibex-port/<snapshotId>/*` fetched into the staging directory's own
   namespace only → set `HEAD` to the source branch (or detached oid).
2. Stashes: for `n = max..0`, `git stash store -m <message> <oid>` so
   `git stash list` order matches; then delete `refs/vibex-port/<snapshotId>/*`
   (the staging directory is discarded either way).
3. Primary root: `git checkout` the branch, apply the overlay (write blobs, apply
   deletions, set exec bits, recreate symlinks), then `git read-tree` the
   `indexTrees` entry so staged-vs-unstaged state matches.
4. Worktrees: managed ones are recreated through `WorktreeCoordinator` on the
   target (`<target home>/worktrees/<target projectId>/<slug>-<short>` and a
   `git_managed_worktrees` row **[V]**) — never by raw `git worktree add` — because
   the coordinator is the only Git+SQLite orchestrator (worktree spec **[V]**).
   External worktrees default to `<primaryTarget parent>/<source basename>`; user
   may edit. Each worktree gets its overlay and index tree.
5. Post-verify: recompute manifest hashes on disk; `verified=false` blocks move mode.
6. Register workspaces: primary as `CurrentCheckout`, worktrees as `VibexWorktree`
   (`WorkspaceRepository::ensure` **[V]**).

**Conflict handling when the target path exists** [I]

| Target state | Behaviour |
| --- | --- |
| Missing | Create. |
| Empty directory | Use. |
| Git repo with same `repository_identity` **[V]** and `onExisting: adopt_same_repo` | Fetch into `refs/vibex-port/<importId>/*`; fast-forward local branches that are ancestors; diverged branches become `<branch>-ported-<short>`; stashes appended; overlay applied only if the working tree is clean, else `port_target_dirty`. |
| Non-empty, different repo or not a repo | `port_target_conflict`; dialog offers another path or a subdirectory. Never merge into it. |
| Path is a file / unwritable | `workspace_root_not_directory` (existing code **[V]**) / `port_target_unwritable` |

**Path rewriting** [I] — replaces the single-pair `remap_workspace_path_string` **[V]**
with a shared `PathRewriteMap` (in `crates/agent/src/session_clone/path_rewrite.rs`):

- Pairs: every source root → its target root (primary + each worktree), sorted
  longest-first; optional `sourceHome → targetHome` applied last and only to
  paths not covered by a root (the desktop already derives homes:
  `strip_user_home_relative`, `suggest_target_workspace_root` **[V]**).
- Matching: whole-string prefix (existing behaviour) **and** embedded occurrences
  inside larger strings (`cd /src/app && cargo test`, `*** Update File: /src/app/x.rs`),
  bounded on the left by start/whitespace/quote/`=`/`(`/`file://` and on the right
  by separator/end/quote/whitespace. `file://` URIs are percent-decoded for
  matching and re-encoded. Windows sources match case-insensitively and accept
  both separators; when styles differ, separators inside the matched path token
  are converted (`C:\u\app\src\a.rs` → `/home/u/app/src/a.rs`).
- JSON-in-JSON: string values that parse as JSON objects/arrays (Codex
  `function_call.arguments`) are rewritten recursively and re-serialised.
- Where applied:
  - Vibex timeline (on import, in `import_bundle_blocking`): `Command.command/cwd`,
    `FileOperation.path/patch/old_text?/new_text?` (paths only, not file content),
    `ToolCall.input_summary/output_summary/raw_extension`, permission request
    tool inputs. Prose (`UserMessage`, `AgentMessage`, `Reasoning`) only when
    `rewriteProse` is set.
  - Claude JSONL: all string leaves of `message.content[*]` `tool_use.input` and
    `tool_result.content`, plus `cwd`, `sessionId` (existing), project slug dir (existing).
  - Codex rollout: `session_meta`, `turn_context.cwd`, `function_call.arguments`,
    `function_call_output.output`, `exec_command*` `cwd/command`, `apply_patch` headers.
  - OpenCode / Antigravity: feed their existing rewriters (`rewrite_opencode_json_blob`,
    `rewrite_antigravity_trajectory_metadata_blob` **[V]**) every pair instead of one.
  - Generic `StructuredJson` native artifacts: JSON-leaf rewrite.
- Each cloned session gets a hidden `SystemNotice` stating the root map so the agent
  (and `ContextBridgeService` fallback) knows the project moved.
- Rewriting is applied to the *imported copy*; the export is never mutated, so
  re-porting from the source is always possible.

**Move mode** [I]

1. At export, record each session's `timelineEndSequence` and refuse sessions
   with a running turn (`port_session_busy`).
2. After target `CommitWorkspaceImport.verified = true` *and* a successful session
   import, the desktop calls `archive_session_if_timeline_unchanged(session,
   expected_end_sequence)` **[V]** per source session. A session that changed
   meanwhile stays active and is reported (`port_source_changed`) — the copy on
   the target is kept; nothing is lost.
3. The source project gets a durable "moved to <runtime label> at <time>" marker
   (new column on the project/workspace record **[I]**) that hides it from the
   default sidebar and is reversible. **Source files, Git data, and native
   transcripts are left untouched in v1.** A later, explicit "archive files" action
   may relocate the directory to `<home>/archive/projects/<id>-<ts>/`.
4. Idempotent: rerunning finalisation after a crash re-archives only remaining sessions.

**Session clone limits** — unchanged in phase 1 (32/bundle, 5,000 items, 16 MiB
native, 32 MiB staged **[V]**). Phase 3 moves native artifacts onto snapshot parts,
lifting the 32 MiB staged cap and adding per-chunk hashes.

### 4. Validation & Error Matrix [I]

| Condition | Result |
| --- | --- |
| Device is not `FullControl` or lacks `MutateFile`+`MutateGit` | `remote_permission_denied` before staging |
| Target path conflict | `port_target_conflict` / `port_target_dirty` with path diagnostic |
| Bundle fetch / stash store / worktree create fails | `port_git_restore_failed` with step; staging removed; no sessions imported |
| Post-verify hash mismatch | `port_verify_failed`; move mode blocked; copy kept for inspection only if the user chooses |
| Source session changed before archive | `port_source_changed` (warning); source stays active |
| Busy source session in move mode | `port_session_busy` before export |
| Older target without snapshot capability | Dialog offers sessions-only clone (today's behaviour), decided by advertised capability `workspace_snapshot.v1` |

### 5. Good / Base / Bad Cases

Good: 3 branches, a stash, a managed worktree, and untracked files arrive intact; Claude
and Codex sessions resume with `Read`/`Edit` paths under the new root (#46 acceptance).
Base: a Windows → Linux port turns `C:\Users\me\app\...` into `/home/me/app/...`. Bad: raw
`git worktree add` bypassing the coordinator; rewriting file contents; deleting the source
in move mode; importing sessions before files commit.

### 6. Tests Required

- Restore round-trip (Scenario A fixture) across local→local and local→remote
  backends; `git for-each-ref`, `git stash list`, `git worktree list`, index
  (`git diff --cached`) equal.
- Conflict matrix rows above; same-repo adopt with diverged branch.
- Path rewrite unit table: prefix, embedded, quoted, `file://`, JSON-in-JSON,
  Windows↔POSIX, case-insensitive Windows, longest-first overlap (`/a/app` vs `/a/app-2`),
  non-path lookalikes untouched; extends the existing
  `workspace_path_remapping_rewrites_matching_prefixes_safely` test **[V]**.
- Move mode: archive CAS race (append a timeline item between export and archive).
- 1.2 GiB synthetic repo over a throttled Relay test harness: progress monotonic,
  resume after forced disconnect, staging TTL refreshed by activity.

---

## 7. Security Considerations

- **Least privilege per role.** Workers get zero `RemoteActionClass` on client runtimes;
  client runtimes get only `device.exec.*` on workers; port export needs a `FullControl`
  device holding `MutateFile` + `MutateGit` (no new action class, see §C.2).
- **Data at rest.** Worker source exists only under `jobs/`/`leases/` and is wiped with a
  verified receipt; build caches are labelled source-derived; port staging is 0700 and
  TTL-swept. Redacted audit rows (remote audit rules **[V]**) for worker pairing/role, job
  submit/cancel (command hash + 200-char prefix, env keys only), snapshot export/import.
- **Secrets.** Scan before send; findings carry no values; ignored secret-bearing files
  need human approval for workers; `Debug` redacts `dataBase64`, env values, and commands
  (as `SessionCloneUploadArtifactChunkRequest` does **[V]**).
- **Path safety.** Reject absolute/`..`/NUL paths, any `.git` segment (case-insensitive,
  including NTFS/HFS+ aliases such as `.git.`, `GIT~1`, `.git::$DATA`) and case
  collisions; never follow symlinks when packing, materialising, collecting artifacts,
  or wiping. Restore bounds every manifest-declared size by the hard limits.
- **Relay.** All payloads stay inside the existing E2EE envelope; chunk sizing
  respects the 2 MiB frame and 16 MiB/s room bandwidth defaults **[V]**; the Relay
  sees only ciphertext sizes (a size side channel — documented, not mitigated in v1).
- **Malicious client vs worker.** A job can run arbitrary code as the worker user:
  that is the feature. Mitigations: dedicated OS user, per-client quotas, optional
  container isolation and `network: deny`, partitioned caches (no shared build
  caches), cross-client job visibility denied (`list_jobs` returns own jobs only).
- **Malicious worker vs client.** A worker can return bogus output/artifacts; it
  cannot read anything not shipped to it. Artifacts land in a runtime-owned
  directory, never written into the workspace automatically.
- **Revocation.** Revoking either side's device row aborts in-flight RPCs
  **[V]**; the worker then cancels and wipes that client's jobs and leases.

---

## 8. Phased Milestones

| Phase | #46 Project Port | #45 Compute Worker |
| --- | --- | --- |
| 0 | This spec merged; `docs/specs/README.md` index row | same |
| 1 | **First PR:** `crates/workspace-snapshot` packer/unpacker (git `all` mode with stash + index refs, overlay of untracked/selected ignored, manifest, hashes, path safety, secret hook) + `PathRewriteMap` replacing `remap_workspace_path_string` for every root incl. worktrees, applied to Vibex timeline + Claude + Codex importers; per-session `sourceWorkspaceRoot` in the bundle. Local→local only (no remote RPCs), fixture tests from §A.6/§C.6. | **First PR:** core DTOs + `compute_exec.v1` constant, `RemoteDeviceRole` column/migration with the empty action-class mapping, capability-aware connection selection in the gateway, and `device.exec.status` end-to-end (worker subcommand skeleton that pairs and answers status). No exec yet. |
| 2 | Remote snapshot RPCs (`FullControl` + `MutateFile`/`MutateGit` gate, chunk RPCs with per-chunk hash + device binding + activity TTL), dialog Workspace step with preview, conflict matrix, resume journal. | Job engine (tempdir isolation, submit/read/cancel/collect/release, wipe receipts, crash sweep), `ComputeRuntime` + ledger, `vibex_remote_exec` / `vibex_remote_job` / `vibex_remote_job_cancel`, approvals, desktop status view. |
| 3 | Move mode (done, §12), same-repo adopt, OpenCode/Antigravity/generic rewrite with all roots, native artifacts on snapshot parts, binary-frame fast path. | Leases + incremental `have`, dependency caches, fairness tuning, container isolation, artifacts download, optional `RemoteAcpTerminalHost`. |
| 4 | Direct runtime-to-runtime transfer, rsync-over-SSH fast path for SSH targets. | Native Windows worker; multi-worker selection policies. |

---

## 9. Resolved Decisions (from review on #50)

1. **Isolation.** Private temp dir + dedicated unprivileged worker user by default
   (works on macOS too); containers are opt-in via `compute_exec.container.v1`.
2. **Caches.** Partition by `(client runtime, project)`. Build caches (`target/`, …) are
   off by default and never shared across clients; third-party dependency caches are
   opt-in per worker config.
3. **Worker process form.** `vibex-server worker` subcommand, reusing packaging and
   `vibex-remote-client`'s existing `DeviceRpcHandler`.
4. **#46 transfer path.** Stream chunks through the desktop in v1 with bounded in-flight
   data (never buffering whole parts in memory); direct runtime-to-runtime and
   rsync-over-SSH stay in Phase 4.
5. **Prose rewriting.** Default `false`; inject a hidden `SystemNotice` carrying the root
   map instead.
6. **Transcript secrets.** Warn and let the user exclude; never mutate native transcripts
   in place (keeps prompt-cache prefixes and resume fidelity).
7. **Move-mode source files.** Left untouched on disk in v1; sessions are archived via
   CAS and the project is marked as moved.
8. **`command` vs `argv`.** Keep both. Safety comes from human approval, worker
   isolation and `envAllowlist`, not from forbidding compound shell commands.
9. **Worker-side approval.** Intentional pairing on the worker CLI plus
   `compute-worker.json` allow/deny lists and per-client quotas; no extra interactive
   prompt.
10. **Permissions.** No new `RemoteActionClass` in v1 (§C.2); export is gated on
    `FullControl` + `MutateFile` + `MutateGit`.
11. **Temporary git refs.** Created only in a private alternates-backed staging repo,
    namespaced by `snapshotId` (§A.3); the source repository's refs are never written.

---

## 10. Phase 1 Implementation Notes (#46)

What shipped, and where it deliberately differs from the sections above.

**Crate and DTOs.** `crates/workspace-snapshot` (`pack_workspace_snapshot`,
`restore_workspace_snapshot`, `read_manifest`, `validate_manifest_paths`,
`sweep_stale_staging_repos`) with the manifest DTOs in
`crates/core/src/workspace_snapshot.rs`. A local snapshot is a directory:
`manifest.json` plus `parts/git-bundle` and `parts/blob-pack-NNNN`. The crate
depends on `vibex-core` and `vibex-bot`; it carries its own minimal git runner
instead of `vibex-git` because it needs raw stdout bytes, stdin, per-call
environment, and `-c` overrides that `vibex-git` keeps private.

**Git `all` mode.** As in §A.3, with these refinements:

- Index trees are written with a *copy* of the root's index (`GIT_INDEX_FILE`)
  and `GIT_OBJECT_DIRECTORY` pointing at the staging repository, so the source
  repository gains no objects either. If the copy cannot be used (for example a
  split index), the packer falls back to the source index, whose only side effect
  is the unreferenced tree objects §A.3 already allows. Unmerged indexes fail
  with `snapshot_index_unmerged`.
- Each root's `HEAD` also gets a `refs/vibex-port/<snapshotId>/head/<rootId>`
  ref in staging, so detached worktree commits that no branch references still
  travel in the bundle.
- `refs/stash` is not copied; stashes travel only as the `stash/<n>` refs and
  are rebuilt with `git stash store` (oldest first).
- `head` mode packs the primary root only, because its bundle carries no other
  branch.

**Overlay detection.** Tracked files are compared by their *raw* git blob id
(computed in process, SHA-1 or SHA-256 to match the repository) against `HEAD`,
not by `git diff`. A file that git treats as clean but whose working-tree bytes
differ from the blob because of `autocrlf`/`eol`/filters is therefore shipped in
the overlay, which is what makes the restore byte-for-byte. Restore makes
checkout raw by writing `* -text -eol -filter -ident -working-tree-encoding` to
`$GIT_DIR/info/attributes` (highest precedence) for the duration of the restore,
together with the `-c core.autocrlf=false -c core.eol=lf -c core.longpaths=true`
overrides and `GIT_ATTR_NOSYSTEM=1`; the index is refreshed before that file is
removed so the target's own config does not see phantom changes. On Windows,
tracked symlinks stored as plain files (`core.symlinks=false`) are packed as
`symlink` entries.

**Not yet covered.** Non-git workspaces (`snapshot_not_a_git_repository`) and
submodules (excluded with reason `submodule`). Blob compression is zstd level 3
per blob; unchanged tracked files are still read once to hash them.

**Restore.** Staging directory `<target parent>/.vibex-port-<importId>/`,
renamed into place; any failure removes everything restore created. Worktrees
are recreated after the rename with `git worktree add --no-checkout` at the
caller's path or `<primary parent>/<source basename>`. Registering a managed
worktree through `WorktreeCoordinator` (and its `git_managed_worktrees` row) is
left to the runtime wiring in Phase 2. The restore report lists each root's
kind and target path, and `RestoreReport::path_rewrite_map()` builds the root
map for session import. `symlinks: skip` skips only the links that fail to
create and lists them as `skipped_symlinks`. Post-verify failures set
`verified = false` but keep the restored copy.

**Secret scan.** The content rules stay in `crates/bot/src/redaction.rs`; a new
value-free `find_secret_matches` returns rule id + line. They are not moved into
`vibex-core`, which would then need `regex` and also builds for wasm. Filename
rules (`filename.dotenv`, `.pem`, `.p12`/`.pfx`, `id_*` without an extension,
`credentials*.json`) live in the snapshot crate. Findings live only in the
manifest; nothing in Phase 1 blocks on them.

**Path rewriting.** `PathRewriteMap` and its matcher live in
`crates/core/src/path_rewrite.rs`, because `SessionCloneImportRequest` carries the
map. They are applied by `crates/agent/src/session_clone/path_rewrite.rs`.
Additive serde fields: `ExportedCloneSession.sourceWorkspaceRoot`, plus
`SessionCloneImportRequest.rootMap` and `.rewriteProse`. Bundles and requests
written before these fields existed still decode. Each session is rewritten
against the request's root map plus its *own* source root, so worktree sessions
no longer map against the bundle's primary root. `remap_workspace_path_string`
is now a single-pair wrapper over the map, used by the OpenCode, Antigravity,
and extended importers (multi-root for those stays in Phase 3). For Codex,
every string leaf of non-prose payloads is rewritten (`session_meta`,
`turn_context`, tool calls/outputs, `exec_command_*`, `patch_apply_*` keys)
rather than an enumerated field list. For Claude, `toolUseResult` is rewritten
too. Deferred: `workspaceBySourceRoot` (sessions still land in the single
target workspace and their native transcript is placed under it), and the
hidden root-map `SystemNotice`, which needs a hidden notice variant first.

---

## 11. Phase 2 Implementation Notes (#46)

What shipped, and where it deliberately differs from §A.3 and §C. Phase 2 pulls
a project from a paired runtime into the desktop's own runtime ("Import Project
from Another Machine"); the receiving side is always the machine in front of
the user.

**Capability and RPCs.** The gateway advertises `project_port.v1`
(`REMOTE_CAPABILITY_PROJECT_PORT_V1`, replacing the `workspace_snapshot.v1`
name of §C.4: the capability covers the port RPC family, not the snapshot
format). Four `RemoteWorkbenchRequest` variants, DTOs in
`crates/core/src/project_port.rs`:

| RPC | Classification | Authorization | Audit |
| --- | --- | --- | --- |
| `project_port_export_start { projectId, selection }` → transfer status | mutation (not cancellable), idempotency key required | `MutateFile` + `FullControl` | per-call permission row + `mutation_allowed/denied` ("Project export: <name>") |
| `project_port_export_status { transferId }` → `{ state: packing\|ready\|failed, snapshotId?, manifestPart?, error?, expiresAtMs }` | read-only, cancellable | `ReadProject` + `FullControl` + transfer binding | aggregated read |
| `project_port_download_chunk { transferId, partId, chunkIndex }` → `{ chunkCount, sha256, dataBase64 }` | read-only, cancellable | as status | aggregated read |
| `project_port_release { transferId }` → `{ released }` | mutation, idempotency key required | `MutateFile` + `FullControl` + binding | per-call rows |

`FullControl` is the only level holding `MutateFile` + `MutateGit`, so the §C.2
gate is "authorize the class, then require `FullControl`"; reads use
`ReadProject` so a 2 GiB download is not 4,000 per-call audit rows, while the
transfer they read was created by an audited, `FullControl` export. A transfer
is bound to `(device_id, grant_revision)`: another device, or the same device
after a re-pairing, gets `snapshot_transfer_scope_denied`. Temporary-session
and Bot home projects are refused (`project_port_project_unsupported`).

**Export is asynchronous.** `ExportWorkspaceSnapshot` of §C.2 became start +
status: packing a large repository can outlast the 120 s RPC ceiling, so the
start RPC returns at once and the client polls. `PreviewWorkspaceSnapshot` is
not an RPC: the receiver downloads the manifest (pseudo part `manifest`, the
§A limit of 16 MiB) and computes the preview from the *validated* manifest, so
nothing the dialog shows comes from an unchecked source summary.

**Source staging** (`SnapshotExports`, `crates/workspace-snapshot/src/export.rs`):
`<home>/snapshot-staging/exports/<transferId>/snapshot/` (manifest + parts),
git staging repos in `<home>/snapshot-staging/git/`. A ready transfer writes
`transfer.json` (owner, timestamps, manifest geometry), so a restarted source
serves it again. The lease is activity-based as in §A.3: every status or chunk
read refreshes it (written to disk at most every 30 s), idle TTL 15 min,
absolute cap 24 h; expired transfers and orphaned directories are swept on
every export start. The sweep decides about each directory under the lock an
export start holds while it creates and registers its directory, so it never
deletes a concurrent start's transfer, and it adopts an unexpired
`transfer.json` it does not know yet. At most 2 open exports per device and 4
per runtime (`project_port_export_busy`), counting the transfers a restarted
source finds on disk.

**Chunks.** 512 KiB raw (§A.3), each with its own SHA-256; a chunk response is
~0.7 MiB of base64 + envelope, under 1 MiB. The receiver keeps at most **3**
chunks in flight (not 4): three E2EE-encoded responses stay under the Relay's
4 MiB per-connection queue with room for ordinary traffic.

**Receiver: hostile manifest.** `validate_incoming_manifest` runs before any part
is requested and again (with the restore checks) before restore: schema major,
ids, exactly one primary root, at most 256 roots and 1,024 stashes, every
overlay/deletion path for the target OS (traversal, absolute, `.git` and its
NTFS/HFS+ aliases, reserved names, case and NFC collisions, a file that would
also be a directory, i.e. writes through a symlink), the capped limits
including deduplicated write amplification (`check_manifest_limits`, the
manifest-only pass `PartStore::open` now shares), and the download geometry:
chunk size at most 512 KiB, chunk counts consistent with sizes, no part named
`manifest`, the only bundle is the one the git section names, every blob in a
pack is unique and used by a file entry, and a pack carries no bytes beyond its
frames. The download is therefore bounded by what restore may write.

**Receiver: resume.** `ImportStaging` (`<home>/snapshot-staging/imports/<importId>/`)
appends verified chunks to `parts/<id>.partial`; progress is the partial file
itself (trimmed to whole chunks on reopen), which replaces the chunk bitmap of
§A.3 because chunks are written in order. A chunk is checked for position,
length and hash before it is written (`snapshot_chunk_out_of_order`,
`snapshot_chunk_corrupt`, refetched up to 3 times); a part becomes
`parts/<id>` only after its manifest SHA-256 matches, and a mismatch drops only
that part (`snapshot_part_corrupt`, refetched once). There is no
`SnapshotHaveQuery`: the receiver drives the pull and asks only for what it
lacks. When the source's transfer expired, the receiver starts a new export,
and parts already verified survive when the new manifest names identical
bytes (same id, SHA-256, size and chunk size). The free-space precheck
(`snapshot_disk_insufficient`) needs 2× what is left to download plus what
restore writes, per volume, before the first part chunk.

**Desktop journal and dialog** (`apps/desktop/src/project_port/`). The engine
records every step in `job.json` next to the staging (`port_jobs` of §C.3):
`preparing` (export + manifest, stops at the preview) → `downloading` →
`restoring` (`restore_workspace_snapshot`, then the primary root is registered
as a `CurrentCheckout` workspace) → `sessions` → `completed`, after which the
source transfer is released and local staging deleted. A restore cannot be
cancelled, so it runs on a blocking thread that records the restored layout in
`job.json` itself and holds a process-wide claim on the import until then:
closing the dialog mid-restore lets it finish, and resume or discard are refused
(`project_port_import_busy`) while it runs. Discarding releases the transfer
`job.json` names, which a resumed run may have renewed. The dialog: pick a paired
machine (or open it from a remote project's context menu) → pick a project
(hidden with an explanation when the machine lacks `project_port.v1`) → preview
(files and bytes, download size, branches, stashes, worktrees, sessions,
exclusions, possible secrets by path, conflicts with the target folder per the
§C.3 matrix, including each worktree's default `<target parent>/<basename>`)
→ target folder → progress with pause/cancel → summary (restored roots, sessions
imported/failed, unverified files, skipped symlinks). Closing the dialog pauses
the import; unfinished imports are listed for resume or discard the next time
it opens, also after a restart.

**Sessions.** After the files are restored, the project's root sessions
(terminal sessions excluded) are exported with the existing
`ExportSessionCloneBundle` (`ReadAgentSession`; native artifacts over its
chunked download) three at a time and imported into the restored workspace
with `rootMap` = `RestoreReport::path_rewrite_map()`, so every source root,
worktrees included, maps onto its restored root. Root paths in the manifest are
the ones git reports, which resolve symlinks and Windows 8.3 short names, while
sessions name their root by the path the source runtime registered (macOS
`/var/...` vs `/private/var/...`, `C:\Users\RUNNER~1\...`). The source passes
its registered workspace paths to the packer (`PackOptions::root_aliases`); each
one that resolves to a root on the source and is spelled differently is recorded
as `SnapshotRoot.aliases` (additive, at most 8 per root, absolute for the
source's path style, no control characters, never used for a filesystem
operation), and the rewrite map maps every alias onto its root's target too.
Targets are the paths the user chose, which is also how the receiver registers
the workspace, so both sides of each pair use the spelling its sessions use. They import without a mapped
runtime selection (the user picks one on first send); Provider/Model
synchronisation stays in the Session Clone dialog. A session that fails is
counted and reported, never failing the port. Imported ids are journaled per
batch; a crash between an import and its journal write can import that batch
twice.

**Not in Phase 2.** Pushing to a remote target (§C.2
`PrepareWorkspaceImport`/`Upload`/`Commit`); registering managed worktrees
through `WorktreeCoordinator` (worktrees are restored as git worktrees next to
the primary and only the primary is registered); per-file untracked/ignored
toggles and secret exclusion in the preview (findings are shown, the default
selection applies); editing worktree targets; `workspaceBySourceRoot`; same-repo
adopt; Move mode (§C.3, kept for Phase 3: it needs a remote CAS archive RPC and
a "moved" project marker migration); binary-frame chunks; Phase 4 transports.
A crash after restore renamed the project into place but before the journal
recorded it resumes into `port_target_conflict`; the restored copy is intact.

---

## 12. Phase 3 Implementation Notes (#46): Move mode

What shipped of §C.3 "Move mode", and where it differs. Move mode finishes a
Phase 2 pull: the source is a paired runtime, the receiver is the desktop's own
runtime, and the desktop drives every step.

**Capability.** The gateway advertises `project_port.move.v1`
(`REMOTE_CAPABILITY_PROJECT_PORT_MOVE_V1`) beside `project_port.v1`. The dialog
offers *Move* only when the source advertises it, and the client refuses to
send either new RPC to a runtime that does not, so an older source is never
asked to archive through the unconditional `ArchiveSession`.

| RPC | Classification | Authorization | Audit |
| --- | --- | --- | --- |
| agent `archive_session_if_unchanged { sessionId, expectedEndSequence }` → `{ outcome }` | mutation (not cancellable); idempotent by its outcome, so no key is required, the client sends one | `MutateAgentSession` (as `ArchiveSession`) | per-call row "Agent session archive (project moved)" |
| workbench `project_port_set_moved { projectId, movedTo? }` → `{ project }` | mutation, idempotency key required | `MutateFile` (as `RenameProject`) | per-call row "Project moved to <label>" / "Project move marker cleared" |

The archive is an agent RPC because it is an agent-session mutation and goes
through `AgentManager` (provider release, root session update); the marker is
a workbench RPC next to the other project mutations, and records a
`Workspaces` catalog change so every client relists projects. Neither needs
`FullControl`: archiving and hiding are reversible and hand nothing over.

**1. Busy check and end sequences.** `ExportedCloneSession` gained
`timelineEndSequence` (additive): the clone exporter reads
`TimelineRepository::timeline_end_sequence` *before* the items, so an item
appended while they are read makes the recorded end older than the copy and
the archive is refused rather than losing that item. Phase 2 exports sessions
after the restore, not at snapshot export, so the end recorded is the end of
the copy the receiver imported, which is what the compare-and-set must
protect. The busy check (`port_session_busy`) runs in `prepare`, before the
journal is created or the source packs anything: any active, non-terminal
session of the project in `running`, `needs_input` or `initializing` refuses
the move, and the error names those sessions. A move always includes
sessions (the checkbox is locked on), so no session is left active behind a
hidden project.

**2. Archive after a verified import.** A new journal phase `finalizing`
follows `sessions` in move mode. Nothing is archived unless
`RestoredLayout.verified` is true (the summary reports `port_verify_failed`).
Each imported session with a recorded end is sent to
`archive_session_if_unchanged` one at a time. The runtime side,
`SessionRepository::archive_for_port`, wraps the existing
`archive_if_timeline_unchanged` compare-and-set and turns every other case into
an outcome instead of an error:

| Outcome | Meaning | Receiver |
| --- | --- | --- |
| `archived` | timeline unchanged, idle or error state: archived now | counted as moved |
| `already_archived` | archived before (a rerun after a crash, or by the user) | counted as moved |
| `source_changed` | the timeline gained items since the export (`port_source_changed`) | stays active; the copy is kept |
| `busy` | timeline unchanged but a turn is running or waiting for input | stays active; reported with the changed ones |
| `not_found` | the session is gone or deleted | ignored |
| `unknown` | outcome from a newer source | not journaled, retried on the next run |

**3. The "moved" marker.** Migration **114** (`project_moved_marker`) adds the
nullable `projects.moved_to_label` and `projects.moved_at_ms`; both are set or
cleared together, and setting the marker again keeps the first move time.
`ProjectRecord` gained `moved: Option<ProjectMovedMarker { targetLabel,
movedAtMs }>` (additive, omitted when unset, ignored by older clients). The
label is the receiving runtime's display label, trimmed, 1–128 printable
characters. The marker is set only when **everything moved**: every imported
session archived (or gone), no session failed to import, and no active
session of the project exists that the port never copied (one created on the
source after the session step). Otherwise the project stays visible on the
source and the summary says why; the copy on this machine is complete either
way. Temporary and Bot home projects cannot be marked.

The desktop hides moved projects (and any session in them) from the sidebar,
the project pickers and the offline sidebar mirrors, in the same places it
hides Bot homes; the port dialog does not offer a moved project again. A
muted "Moved projects (n)" row under the live runtime's projects opens a list
with where and when each project moved and a *Show again* button, which
clears the marker on the runtime that owns it. Showing a project again does
not unarchive its sessions. Source files, Git data and native transcripts are
never touched; the explicit "archive files" relocation of §C.3 is not built.

**4. Idempotent finalisation.** The journal records each session's outcome as
soon as the source answers (`moveOutcomes`) and whether the marker is set
(`sourceMarkedMoved`); `sessionEndSequences` and `sessionTitles` come from the
exported bundles. A finalisation run again after a crash or a dropped
connection sends only sessions without an outcome; a session the source
archived before the crash answers `already_archived`. Each call carries an
idempotency key derived from the import id and session id
(`project-port-archive:<importId>:<sessionId>`, `project-port-moved:<importId>`).

**Result summary.** The completed view lists how many sessions were archived
on the source, which changed or were busy and stay active there (their copies
here predate the change), which were not moved, and whether the project is
hidden on the source.

**Not in Phase 3 (move).** A local source (the desktop's own runtime as the
source: `NativeBackend` keeps the trait defaults, since Phase 2 only pulls);
pushing to a remote target; mobile and TUI hiding moved projects (they ignore
the marker and still list the project); clearing the marker automatically
when the user opens the folder again on the source; relocating source files.
Cancelling during `finalizing` keeps whatever was archived so far and leaves
the project visible.
