# Database Guidelines

Vibex stores local state in SQLite plus structured files under `~/.vibex/` and,
optionally, project-level `.vibex/` metadata. The database is the durable source
of truth for projects, sessions, timelines, Provider profiles, routes, devices,
and audit logs.

Schema ownership lives in `crates/db/src/lib.rs` (`CURRENT_SCHEMA_VERSION = 100`).
Scheduled task and automation graph storage contracts live in
[Automation And History](./automation-and-history.md).

## Storage Layout

Target local paths:

```text
~/.vibex/config.json      Small bootstrap config
~/.vibex/vibex.db         Main SQLite database
~/.vibex/logs/            Diagnostic logs and provider raw logs
~/.vibex/relay/           Device keys and pairing state
~/.vibex/worktrees/       Vibex-managed worktrees
<project>/.vibex/         Optional project metadata and exported indexes
```

Do not store API keys, auth tokens, or private keys in plaintext tables or logs.
Use OS keychain support or encrypted secret storage when available.

## Domain Table Index

The migrated database contains **128 active tables** (`schema_migrations` plus
127 domain tables). Four legacy tables have been permanently dropped by
migrations: `browser_domain_grants` (replaced by `browser_origin_grants`),
`model_gateway_agents`, `provider_bindings` (replaced by
`agent_model_provider_bindings_v2`), and `session_provider_bindings` (replaced
by `session_runtime_bindings`).

| Domain | Count | Active Tables |
| --- | --- | --- |
| Schema & Runtime Identity | 3 | `schema_migrations`, `foundation_smoke`, `runtime_identity` |
| Projects, Workspaces & Workbench | 4 | `projects`, `workspaces`, `workbench_recent_files`, `right_rail_plugins` |
| Agent Sessions, Timeline, Submissions & Delegation | 12 | `agent_sessions`, `agent_timeline_items`, `agent_message_submissions`, `agent_message_submission_payloads`, `permission_requests`, `elicitation_requests`, `agent_delegations`, `session_ownership_edges`, `cloned_session_runtime_hints`, `session_terminals`, `local_history_imports`, `adapter_diagnostics` |
| Runtime Bindings, Switching & Context Bridges | 5 | `session_runtime_bindings`, `runtime_switches`, `runtime_switch_operations`, `runtime_switch_events`, `runtime_context_bridges` |
| Agent Config, Discovery, Auth & Managed Installations | 10 | `agent_configs`, `custom_agent_definitions`, `agent_discovery_records`, `agent_managed_installations`, `agent_runtime_profiles`, `agent_runtime_option_snapshots`, `agent_auth_contexts`, `agent_authentication_operations`, `agent_auth_catalog_snapshots`, `agent_auth_model_catalog_snapshots` |
| Model Providers, Projections, Routes & Gateway | 28 | `provider_profiles`, `provider_default_profiles`, `provider_secret_references`, `provider_capability_probe_records`, `provider_health_probe_records`, `provider_injection_previews`, `provider_native_export_records`, `provider_native_export_file_operations`, `provider_usage_records`, `provider_runtime_option_snapshots` (migration-compatible legacy), `provider_model_runtime_option_snapshots`, `model_provider_profiles`, `agent_model_provider_bindings_v2`, `agent_configured_model_bindings`, `agent_default_model_provider_profiles`, `agent_model_provider_display_order`, `agent_model_provider_failover`, `agent_runtime_provider_probes`, `agent_model_source_defaults`, `model_routes`, `model_route_members`, `agent_model_route_bindings`, `model_gateway_settings`, `model_provider_account_state`, `model_provider_token_window`, `model_gateway_conversation_pin`, `model_gateway_request_log`, `model_gateway_endpoint_protocol` |
| Agent Usage Statistics | 2 | `agent_usage_checkpoints`, `agent_turn_usage_facts` |
| MCP, Skills, Hooks & Prompts | 11 | `mcp_servers`, `mcp_server_agent_matrix`, `mcp_server_provider_matrix`, `mcp_server_secret_references`, `skills`, `skill_agent_matrix`, `skill_provider_matrix`, `hooks`, `hook_install_previews`, `prompts`, `prompt_usage` |
| Git, Worktrees & Terminals | 5 | `git_snapshots`, `git_managed_worktrees`, `git_worktree_operations`, `git_worktree_readiness`, `terminal_sessions` |
| Scheduled Tasks & Automation Graphs | 7 | `scheduled_tasks`, `scheduled_task_runs`, `automation_graphs`, `automation_graph_nodes`, `automation_graph_edges`, `automation_graph_runs`, `automation_graph_run_steps` (see [Automation And History](./automation-and-history.md)) |
| Remote Access & Operator Control | 9 | `remote_devices`, `remote_pairing_codes`, `remote_audit_logs`, `operator_config`, `operator_principals`, `operator_tokens`, `operator_events`, `operator_audit_logs`, `operator_idempotency` |
| Browser, Computer & Vibex-Use Execution Control | 14 | `browser_origin_grants`, `browser_audit_records`, `computer_app_grants`, `computer_audit_records`, `vibex_use_policies`, `vibex_use_task_limits`, `vibex_use_cancellation_executions`, `vibex_use_executions`, `vibex_use_operations`, `vibex_use_session_controllers`, `vibex_use_session_grants`, `vibex_use_task_events`, `vibex_use_event_deliveries`, `vibex_use_group_presentations` |
| IM Channels, Bots & Generative UI Surfaces | 18 | `im_channels`, `im_channel_secrets`, `im_bindings`, `im_principals`, `im_pairing_codes`, `im_messages`, `im_actions`, `im_approval_cards`, `im_audit_logs`, `bots`, `bot_sessions`, `bot_items`, `bot_waits`, `bot_inbox_marks`, `bot_rooms`, `bot_room_messages`, `ui_surfaces`, `ui_surface_revisions` |

Keep provider-native ids in binding tables or adapter-specific metadata columns,
not as primary Vibex ids.

## Remote Device Tables

Remote trust records are local-first state owned by SQLite:

```text
remote_devices(device_id, display_name, public_key, auth_secret_hash,
  permission_level, status, paired_at_ms, last_seen_at_ms, revoked_at_ms,
  created_at_ms, updated_at_ms)
remote_pairing_codes(pairing_id, code_hash, permission_level, expires_at_ms,
  claimed_device_id, created_at_ms, claimed_at_ms)
remote_audit_logs(audit_id, device_id, action, target_kind, target_id, outcome,
  redacted_summary, request_id, correlation_id, created_at_ms,
  event_count DEFAULT 1)
```

Rules:

- Store hashes for pairing codes and auth tokens, not plaintext values.
- Device permission/status fields use canonical `crates/core` enums.
- Pairing codes expire and can be claimed once.
- Audit rows store redacted summaries only; never store secrets, terminal input,
  file contents, prompt bodies, provider tokens, or raw pairing/auth material.
- An audit row is one event unless it is an aggregated read row, which counts
  one device's reads in one action class during one minute in `event_count`
  (v100). Aggregated rows are upserted by a deterministic `audit_id`, so
  repeated flushes for the same minute add to one row; see
  [Remote Protocol](remote-protocol.md#audit-logs).

## Timeline Persistence

Agent timeline items are append-only by default. Each item needs:

- Vibex session id.
- Monotonic sequence.
- Event kind.
- Author/source.
- Timestamp.
- Provider-native correlation id where applicable.
- JSON payload for event-specific data.

Compaction can add boundary events or summarized records, but must not destroy
the ability to reconstruct user-visible history needed by remote clients.

Replacing the latest user turn is the only interactive truncation exception.
The expected timeline end check, latest-user validation, tail deletion, and
durable edited-message enqueue must share one immediate transaction. The new
submission preserves the logical session id and records a fresh-runtime policy;
never commit a truncated timeline without its recoverable submission row.

## Migrations

- Store migrations in `crates/db`.
- Migrations must be deterministic and safe to run once.
- New tables should include created/updated timestamps when records are mutable.
- Destructive migrations need backup/rollback notes because Vibex is local-first
  and user data may not exist anywhere else.

Key durable migration contracts:

- `agent_model_provider_display_order` (migration 43) stores Agent-scoped Config
  Center presentation order independently from failover storage; replacement of
  one Agent's complete profile-id list runs in a transaction and profile
  deletion removes its display-order rows.
- `runtime_switches.activation_completed_at_ms` (migration 44) stays empty on
  newly committed switches until the target attachment activates; startup
  recovery scans only current committed rows with an empty marker. Older
  committed rows were backfilled so upgrades do not eagerly restore historical
  Agent sessions.
- `agent_message_submissions.required_runtime_policy` (migration 49) defaults
  to `automatic`; edited-message submissions store `force_fresh_session` so
  restart recovery cannot resume stale provider context.
- `drop_local_default_placeholders` (migration 74) removes the legacy per-kind
  `provider_local_default_*` placeholder rows and their projections; a missing
  Provider is now reported as missing rather than replaced by an empty
  placeholder row.
- `binding_provider_optional` (migration 75) rebuilds
  `agent_model_provider_bindings_v2` with nullable `model_provider_profile_id`.
- `runtime_auth_source_route_shape` (migration 76) rebuilds
  `session_runtime_bindings`, `runtime_switches`, `agent_usage_checkpoints`, and
  `agent_turn_usage_facts` so `auth_source_kind = 'model_route'` is persisted
  with `provider_profile_id IS NULL`.
- `runtime_option_snapshot_adapter_identity` (migration 97) adds `adapter_id`
  and `adapter_version` columns to `provider_model_runtime_option_snapshots`
  and `agent_runtime_option_snapshots` so cached option probes track adapter
  identity.

## Transactions

Use transactions for multi-record state transitions:

- Creating a session and native provider binding.
- Appending permission request plus session state change.
- Resolving permission plus timeline event.
- Provider export backup plus native config write record.
- Worktree create/remove records plus project state updates.

If a native side effect cannot be rolled back transactionally, record enough
state before the side effect to support recovery on restart.

### A write transaction that can run in a burst must be `Immediate`

`conn.transaction()` is `DEFERRED`: it takes the write lock only when the first
write statement runs. A transaction that reads first and writes later therefore
holds a read lock through its reads and then tries to upgrade it. Two such
transactions running concurrently — which is exactly what a client-side "delete
all" produces — deadlock on that upgrade, and SQLite resolves it by failing all
but one with `database is locked` inside the `busy_timeout` window. The client
sees a batch where every request but one failed.

Open the transaction with `transaction_with_behavior(TransactionBehavior::Immediate)`
whenever more than one caller can issue the same write at once, or when the
transaction reads before it writes. The write lock is then taken up front and the
burst queues behind `busy_timeout` instead of fighting over the upgrade.

A batch is also one request, not N. `AgentManager::delete_session` is immediate so
overlapping deletions each commit; the desktop still sends "delete all" as one
batch through `delete_sessions`, so the page has one pending set and one
reconciliation rather than one racing request per row.

## Naming

- Table names should be plural snake_case.
- Columns should be snake_case.
- Foreign keys should include the referenced domain name, such as `session_id`,
  `project_id`, or `provider_profile_id`.
- JSON columns must have documented payload versions.

Runtime-option, auth-catalog, and managed-installation tables:

- `agent_runtime_option_snapshots` is the active Runtime Option Catalog
  fallback (one row per `agent_id` with nullable `session_config_json`,
  `last_success_at_ms`, `last_attempt_at_ms`, `last_error_code`, and
  `adapter_id`/`adapter_version` from migration 97). Successful probes persist
  only modes, reasoning controls, and generic session options with an empty
  `models` array; Agent-account model evidence belongs only in
  `agent_auth_model_catalog_snapshots`. Removing an Agent deletes the row;
  ordinary reads never retry a failed attempt, while desktop startup bootstrap
  may retry enabled, installed Agents without a successful row.
- `provider_model_runtime_option_snapshots` stores product-safe ACP session
  configuration per `(provider_profile_id, model_id)` pair (with `adapter_id`
  and `adapter_version` added in migration 97). Successful rows are reused while
  the model id remains configured; failures preserve a previous success. Empty
  modes, reasoning efforts, or generic options in a successful payload are
  meaningful negative capability evidence and must not be replaced by Agent
  fallback values. Removing a model or deleting its Profile deletes its rows.
- `provider_runtime_option_snapshots` is retained only as a migration-compatible
  legacy table. Current catalog code must not read, write, invalidate, or key
  new records by `provider_profile_id`.
- `agent_auth_catalog_snapshots` stores the product-safe ACP authentication
  catalog per `(agent_id, provider_profile_id)` scope. Ordinary Management
  Center reads reuse the persisted snapshot without launching an ACP process;
  only explicit refresh or auth/logout actions re-probe, and failures never
  overwrite a prior success.
- `agent_managed_installations` stores managed ACP Registry install state,
  exact launch command/arguments, published install root, and update timestamp.
  Config Center remains the enablement authority (`agent_configs.added/enabled`);
  the installation service owns file/command lifecycle, verifies executables on
  startup for pending rows, and never stores credentials or native Agent config.

Runtime-option payload schema v1 stores the camelCase JSON form of
`AgentSessionConfigProbe` with an empty `models` array. Additive fields require
serde defaults for old rows; incompatible payload changes require a new
migration and an explicit payload-version discriminator before writing the new
shape.

## Anti-Patterns

- Do not use provider-native ids as primary keys for user-facing records.
- Do not write secrets into `provider_injection_previews` or audit logs.
- Do not let UI caches become the only copy of timeline or permission state.
- Do not assume Relay storage can recover local session history.

## Scenario: Backup Restore And Migration Safety

### 1. Scope / Trigger

- Trigger: release-readiness backup/restore for the local-first SQLite database
  (including pre-nightly and operator backups).
- The backup layer (`crates/backup`) owns manifest validation, migration
  compatibility reporting, and restore safety checks. `crates/db` continues to
  own schema migrations and repository behavior.

### 2. Signatures

Backup service crate:

```text
create_backup(BackupCreateRequest { source_db_path, backup_dir }) -> BackupCreateResult
inspect_backup(backup_dir) -> BackupInspection
restore_backup(BackupRestoreRequest { backup_dir, target_db_path }) -> BackupRestoreResult
classify_migration_compatibility(source_schema_version) -> MigrationCompatibility
```

Deterministic smoke:

```text
pnpm smoke:backup
```

### 3. Contracts

- The backup format is a directory with `manifest.json` and `data/vibex.db`.
- Backup creation must use a consistent SQLite copy operation, not ad hoc
  copying of only the main database file while WAL may be active.
- The manifest must record source schema version, expected current schema
  version, artifact size/checksum, migration compatibility, and excluded
  sensitive-content categories.
- Manifest artifact paths must be relative normalized paths. Restore rejects
  absolute paths, `..`, duplicate paths, and unexpected artifact names.
- Restore must inspect and classify the backup before mutating a target.
- Restore must reject newer-than-current schema backups before creating the
  target database.
- The restore path writes only to an explicit nonexistent/disposable target
  path. It must not silently overwrite the default `~/.vibex/vibex.db`.
- Smoke output is bounded JSON and must not include prompt text, Agent message
  bodies, terminal output, file contents, secrets, env values, raw provider
  payloads, raw Git diffs, raw logs, or plaintext device key/auth material.

### 4. Validation & Error Matrix

- Missing source DB -> `validation/backup_source_database_missing`.
- Existing backup artifact target -> `conflict/backup_target_exists`.
- Unsupported manifest version -> `validation/backup_manifest_version_unsupported`.
- Unsafe artifact path -> `validation/backup_artifact_path_unsafe`.
- Manifest database artifact missing -> `validation/backup_database_artifact_missing`.
- Manifest checksum/size/schema mismatch -> `validation/backup_database_*_mismatch`.
- Newer schema backup -> `validation/backup_restore_newer_schema_unsupported`.
- Existing restore target or sidecar -> `conflict/backup_restore_target_exists`.

### 5. Good/Base/Bad Cases

- Good: a disposable DB smoke creates a source DB, backs it up, inspects the
  manifest, restores to a separate target DB, verifies schema version, and
  checks a sentinel row round-tripped.
- Base: a backup with source schema equal to `CURRENT_SCHEMA_VERSION` reports
  `ready`.
- Base: a backup with older positive source schema reports
  `migration_required` and may run migrations after copying to the explicit
  target.
- Bad: restore overwrites the user's default database without a separate
  deliberate user action.
- Bad: manifest or smoke evidence includes raw prompts, terminal output,
  provider-native payloads, auth tokens, private keys, or raw logs.

### 6. Tests Required

- Unit tests for manifest shape and required sensitive-content exclusions.
- Unit tests for migration compatibility classification.
- Unit tests for unsafe artifact path rejection.
- Unit tests for manifest/database schema mismatch.
- Unit tests for newer schema rejection without target mutation.
- Unit tests for existing target rejection.
- Deterministic backup/restore round-trip smoke using only disposable
  `target/stage0` paths.

## Scenario: Provider Projection Compatibility Initialization

### 1. Scope / Trigger

- Trigger: opening or migrating a database that contains legacy
  `provider_profiles`, or syncing compatibility records after legacy profile
  mutations.
- The projection backfill opens its own transaction, so its initialization
  boundary must remain outside repository reads and caller-owned transactions.

### 2. Signatures

```rust
model_provider_profiles
agent_runtime_profiles
agent_model_provider_bindings_v2        // model_provider_profile_id nullable (migration 75)
agent_configured_model_bindings

apply_migrations(&mut Connection) -> VibexResult<Vec<String>>
provider_projection::ensure_provider_metadata_column(&Connection) -> VibexResult<()>
ProviderProjectionCompatibilityRepository::backfill_legacy_profiles(&Connection)
    -> VibexResult<usize>
ProviderProjectionCompatibilityRepository::sync_legacy_profile(
    &Connection,
    &ProviderProfile,
) -> VibexResult<LegacyProviderProjectionRecords>
model_route::backfill_direct_routes(&Connection) -> VibexResult<usize>
```

### 3. Contracts

- Provider projection tables preserve legacy Profile ids in nullable unique
  `legacy_provider_profile_id` columns and never rewrite session/default/
  failover identities or touch an Agent process/home.
- Migration 74 (`apply_drop_local_default_placeholders`) permanently removed
  local default placeholder rows (`provider_local_default_*`) and their
  projected bindings. `apply_migrations` no longer seeds local default
  placeholders: a missing Provider is reported as missing instead of creating a
  fake row with no address and no Key.
- Migration 75 (`binding_provider_optional`) rebuilt
  `agent_model_provider_bindings_v2` so `model_provider_profile_id` is nullable,
  allowing Agent runtime bindings that do not reference a separate Model
  Provider row.
- `apply_migrations` completes all schema transactions first, then in autocommit
  mode runs `ensure_provider_metadata_column`, `backfill_legacy_profiles`,
  `backfill_direct_routes`, `apply_agent_model_source_defaults`, and
  `migrate_provider_metadata`.
- `backfill_legacy_profiles` is deterministic and idempotent. Each Profile sync
  upserts provider, runtime, binding, and configured-model rows in one
  transaction; a repeated migration returns no newly created binding.
- Legacy facade mutations explicitly call compatibility sync after a successful
  old-record write. Soft deletion marks the compatibility records deleted
  without deleting historical selection ids.
- Backfill stores Secret references and revision/status metadata only. It never
  resolves keychain/environment values or materializes overlay files.
- Repository reads must never start projection backfill because callers are
  allowed to invoke repository reads inside an existing SQLite transaction.

### 4. Validation & Error Matrix

- Cannot begin/commit compatibility transaction ->
  `provider_projection_backfill_transaction_failed` /
  `provider_projection_backfill_commit_failed`.
- Legacy row or JSON cannot decode ->
  `provider_projection_legacy_decode_failed`; do not publish partial records.
- Missing legacy identity on a compatibility record ->
  `provider_projection_legacy_identity_missing`.
- Entity revision is non-positive or stale -> matching
  `*_revision_invalid` / `*_revision_conflict`.
- `ProviderProfileRepository::get` inside an existing transaction -> succeeds
  without attempting a nested compatibility transaction.

### 5. Good/Base/Bad Cases

- Good: an older database with configured Profiles migrates once; a second
  `apply_migrations` preserves exactly one provider/runtime/binding set per
  legacy id, and any pre-existing `provider_local_default_*` placeholders are
  cleaned up by migration 74.
- Good: a fresh database initializes cleanly with no fabricated placeholder
  Provider rows.
- Base: a catalog snapshot CAS transaction reads a legacy Profile and performs
  only its own snapshot writes.
- Bad: call `backfill_legacy_profiles` inside a repository read or caller
  transaction; SQLite fails with "cannot start a transaction within a
  transaction".
- Bad: reintroduce local default placeholder seeding in `apply_migrations`.

### 6. Tests Required

- Backfill idempotency tests assert configured legacy Profiles project cleanly,
  preserve Secret references, and produce zero new rows on repeated backfill.
- Migration 74 tests assert `provider_local_default_*` rows and their
  projected bindings are deleted and fresh databases do not re-seed them.
- Migration 75 tests assert `agent_model_provider_bindings_v2` accepts nullable
  `model_provider_profile_id` while preserving existing rows and foreign keys.
- `legacy_repository_reads_are_safe_inside_a_transaction` opens a transaction,
  calls the legacy repository, and commits successfully.
- Desktop Runtime catalog tests assert success/failure snapshot CAS paths do not
  attempt a nested projection transaction.
- Run the full `vibex-db` and `vibex-desktop-runtime` library suites after any
  initialization-order change.

### 7. Wrong vs Correct

#### Wrong

```rust
fn get_profile(conn: &Connection, id: &ProviderProfileId) -> VibexResult<Option<ProviderProfile>> {
    ProviderProjectionCompatibilityRepository::backfill_legacy_profiles(conn)?;
    query_profile(conn, id)
}
```

#### Correct

```rust
fn apply_migrations(conn: &mut Connection) -> VibexResult<Vec<String>> {
    let applied = apply_schema_transactions(conn)?;
    provider_projection::ensure_provider_metadata_column(conn)?;
    ProviderProjectionCompatibilityRepository::backfill_legacy_profiles(conn)?;
    model_route::backfill_direct_routes(conn)?;
    Ok(applied)
}
```

The compatibility transaction begins only after migration transactions finish
and before a caller starts its own application transaction.

## Scenario: Agent Authentication Context And Runtime Source Persistence

### 1. Scope / Trigger

- Trigger: code creates or changes an Agent default account context, persists
  its model catalog, binds a runtime to `ProviderProfile`, `AgentAccount`, or
  `ModelRoute`, records a switch or usage fact for that source, updates runtime
  option snapshots, or upgrades an older database.
- Migrations 45/46/47 introduced tagged auth sources and nullable legacy Profile
  and Agent-default model columns; migration 76
  (`runtime_auth_source_route_shape`) extended the CHECK constraints on
  `session_runtime_bindings`, `runtime_switches`, `agent_usage_checkpoints`, and
  `agent_turn_usage_facts` to support `auth_source_kind = 'model_route'`;
  migration 97 (`runtime_option_snapshot_adapter_identity`) added `adapter_id`
  and `adapter_version` to runtime option snapshot tables.

### 2. Signatures

```text
agent_auth_contexts(
  auth_context_id PRIMARY KEY,
  agent_id UNIQUE NOT NULL,
  status, account_hint_redacted?, authenticated_via_method?,
  revision CHECK(revision > 0), last_verified_at_ms?,
  created_at_ms, updated_at_ms
)

agent_authentication_operations(
  operation_id PRIMARY KEY,
  auth_context_id REFERENCES agent_auth_contexts ON DELETE CASCADE,
  expected_context_revision CHECK(expected_context_revision > 0),
  method_id, state, error_code?, created_at_ms, updated_at_ms
)

agent_auth_model_catalog_snapshots(
  auth_context_id REFERENCES agent_auth_contexts ON DELETE CASCADE,
  auth_context_revision CHECK(auth_context_revision > 0),
  runtime_fingerprint, discovery_source, status, catalog_json,
  last_success_at_ms?, last_attempt_at_ms, last_error_code?,
  PRIMARY KEY(auth_context_id, auth_context_revision, runtime_fingerprint)
)

session_runtime_bindings(
  ..., provider_profile_id?, profile_revision?,
  auth_source_kind, auth_source_id, auth_source_revision, ...
  -- auth_source_kind IN ('provider_profile', 'agent_account', 'model_route')
)

runtime_switches(
  ..., target_profile_id?, target_auth_source_kind,
  target_auth_source_id, target_auth_source_revision, ...
)

provider_model_runtime_option_snapshots(
  ..., adapter_id?, adapter_version?   -- migration 97
)
agent_runtime_option_snapshots(
  ..., adapter_id?, adapter_version?   -- migration 97
)

AgentAuthContextRepository::{ensure_default, compare_and_set,
  referencing_session_ids}
AgentAuthenticationOperationRepository::{insert, update_state,
  cancel_incomplete_on_startup}
AgentAuthModelCatalogRepository::{upsert, get, list_current, delete_context}
```

### 3. Contracts

- `UNIQUE(agent_id)` is the durable one-account rule. `ensure_default` uses
  insert-on-conflict plus a read, so concurrent callers converge on one stable
  context id instead of creating account slots.
- Context updates are CAS-fenced by a positive revision. Credential identity
  changes increment revision and delete every snapshot for the context in the
  same repository operation; a status-only verification completion may retain
  the just-written current-revision snapshot.
- The partial unique index on active operation states permits at most one
  queued/discovering/authenticating/awaiting/verifying/cancelling operation per
  context. Startup marks every incomplete operation `cancelled` with the safe
  `application_restarted` code; it never resumes an external login call.
- Model snapshot JSON contains typed model descriptors only. Its primary key
  includes context revision and runtime fingerprint, so account and Agent
  runtime changes cannot reuse stale entitlement evidence.
- Cross-field CHECK constraints enforce exact auth-source invariants across
  `session_runtime_bindings`, `runtime_switches`, `agent_usage_checkpoints`, and
  `agent_turn_usage_facts`:
  - `provider_profile`: legacy `provider_profile_id` / `target_profile_id`
    matches `auth_source_id` (and revision matches where stored); usage facts
    require a non-null `model_id`.
  - `agent_account`: legacy Profile columns must be `NULL`; usage facts allow
    `model_id IS NULL` for semantic `AgentDefault`.
  - `model_route` (migration 76): legacy Profile columns must be `NULL`; usage
    facts require a non-null `model_id`
    (`CHECK(model_id IS NOT NULL OR auth_source_kind = 'agent_account')`).
- Table rebuilds disable foreign keys only outside the transaction, copy all
  rows, recreate tables/indexes, run `PRAGMA foreign_key_check`, commit,
  re-enable foreign keys, and record the migration. Failure at any stage must
  not publish a partially rebuilt schema.
- Runtime repositories decode new kind/id/revision first and cross-check legacy
  Profile columns when present. A mismatch is corruption, not a fallback hint.
  JSON selection compatibility maps old `providerProfileId/modelId` to tagged
  Provider/Explicit variants; `AgentAccount` and `ModelRoute` have no lossy
  legacy encoding.
- Runtime option snapshots (`provider_model_runtime_option_snapshots` and
  `agent_runtime_option_snapshots`) carry `adapter_id` and `adapter_version`
  (migration 97) so option caches are attributable to the adapter that produced
  them.
- Account hints are already redacted/bounded before persistence. No token,
  cookie, raw environment value, OAuth state, native state-home path, or raw
  ACP payload belongs in these tables.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Two context rows target one Agent | SQLite uniqueness conflict; keep the existing context. |
| Expected context revision is stale | `agent_auth_context_revision_conflict`; no status/snapshot mutation. |
| A second active operation is inserted | `agent_authentication_operation_in_progress`; no second row/process ownership. |
| Operation state CAS loses | `agent_authentication_operation_state_conflict`; preserve the winner. |
| Snapshot context/revision/fingerprint cannot decode | stable `agent_auth_model_catalog_*` storage/decode error; never substitute another snapshot. |
| Provider source disagrees with legacy Profile id/revision | runtime/usage auth-source legacy mismatch error; fail the read. |
| `AgentAccount` or `ModelRoute` row has a non-null legacy Profile column | CHECK/migration failure; do not coerce it into Provider source. |
| `ProviderProfile` or `ModelRoute` usage row has null model | CHECK failure; only `AgentAccount` may use unknown model. |
| Row count, foreign key, or index recreation check fails | roll back the rebuild and leave the prior schema authoritative. |
| Rebuild migration is already recorded | skip idempotently; do not rebuild again. |

### 5. Good / Base / Bad Cases

- Good: two concurrent `ensure_default(codex)` calls return the same context;
  a direct second insert is rejected by `UNIQUE(agent_id)`.
- Good: an `AgentAccount` binding persists null legacy Profile fields, positive
  source revision, and an `AgentDefault` usage fact with null model id.
- Good: a `ModelRoute` binding persists `auth_source_kind = 'model_route'`,
  null legacy Profile fields, and a concrete `model_id` in usage facts.
- Base: a relogin increments revision and old snapshot rows are deleted; the
  same context id remains referenced by historical bindings and sessions.
- Bad: write an empty/synthetic Profile id to satisfy old NOT NULL columns,
  store `agent_default` as a model, or ignore mismatched dual-read fields.
- Bad: turn foreign keys off inside the rebuild transaction, forget to recreate
  partial indexes, or record the migration before validation/commit.

### 6. Tests Required

- Migration tests apply schema upgrades from fresh and legacy databases, assert
  ordered migration records, stable row counts, all indexes, CHECK constraints
  (including migration 76 `model_route` and migration 97 `adapter_id`/
  `adapter_version`), and `PRAGMA foreign_key_check` success.
- Repository tests assert idempotent `ensure_default`, direct second-row
  rejection, context CAS success/conflict, snapshot invalidation, and startup
  cancellation of incomplete operations.
- Runtime repository tests round-trip all three `RuntimeAuthSource` variants
  (`ProviderProfile`, `AgentAccount`, `ModelRoute`), reject legacy/new
  mismatches, and persist null legacy Profile fields only for `AgentAccount`
  and `ModelRoute`.
- Usage migration/repository tests convert the old `agent_default` sentinel to
  null, accept null model only for `AgentAccount`, and reject it for
  `ProviderProfile` and `ModelRoute`.
- Backup/restore and smoke tests assert `CURRENT_SCHEMA_VERSION` and preserve
  account, route, source, switch, timeline attribution, and usage rows without
  secret material.
- Run the full `vibex-db`, `vibex-agent`, `vibex-agent-acp`, and
  `vibex-desktop-runtime` suites after changing this chain.

### 7. Wrong vs Correct

#### Wrong

```sql
INSERT INTO provider_profiles(provider_profile_id, display_name)
VALUES ('agent_default', 'Codex subscription');

UPDATE session_runtime_bindings
SET provider_profile_id = 'agent_default';
```

#### Correct

```text
persist tagged auth_source_kind ('provider_profile' | 'agent_account' | 'model_route')
  -> enforce cross-field CHECKs (Profile columns NULL for agent_account and model_route)
  -> store unknown Agent-default model as NULL only for agent_account
  -> record adapter_id and adapter_version on runtime option snapshots
  -> decode tagged source first and cross-check every legacy alias
```
