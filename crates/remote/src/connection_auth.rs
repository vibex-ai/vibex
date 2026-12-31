//! Per-connection authentication for Remote v2 connections.
//!
//! A Direct WebSocket proves its device at the ticket and the hello, and a
//! Relay session at its encrypted hello. Before this module every RPC on such a
//! connection authenticated again from scratch: it hashed the token, wrote the
//! device's `last_seen`, and appended a `DeviceAuthenticated` and a
//! `PermissionAllowed` audit row — three SQLite writes for every read.
//!
//! A [`ConnectionAuth`] is established once per connection from the store and
//! then answers for it:
//!
//! - **Every request is checked against the store, without writing.** Each
//!   check reads the device row (a primary-key lookup on a connection the
//!   handler already opened) and compares it with the grant the connection was
//!   established against: status, credential hash, grant revision, permission
//!   level, role, and identity key. Any difference rejects the request before it
//!   runs and latches the context closed, so a connection never resumes on a
//!   grant it did not authenticate with. Because the check reads the store, a
//!   change made by another process sharing the database (`vibex-server revoke`
//!   while a runtime serves the same file, a restored backup) is seen by the
//!   next request too.
//! - **In-process changes are pushed.** Every trust-store change that alters
//!   what a device may do bumps that device's in-memory epoch after it commits
//!   (see [`invalidate_device`]). Open Direct sockets watch the epoch,
//!   re-validate at once, and close when their grant no longer holds — an idle
//!   socket does not wait for its next request to find out it was revoked.
//!   Idle sockets also re-read their grant at the keepalive cadence, which is
//!   how a change from another process closes them; a Relay session already
//!   re-reads its grant every 500 ms in its outbound loop.
//! - **`last_seen` is throttled** to one write per
//!   [`LAST_SEEN_WRITE_INTERVAL_MS`] per connection, and the latest activity is
//!   written when the connection closes.
//! - **Read audits are aggregated.** An allowed request that the gateway
//!   classified as read-only (`rpc_is_cancellable`, the exhaustive
//!   `is_read_only` match) and that asks for a read action class is counted in
//!   memory instead of written. Counts are written as one row per (device,
//!   action class, minute) when the minute ends, when the connection closes,
//!   and when the context is dropped. Every other decision — mutations,
//!   permission denials, authentication failures — is still written per call.
//!
//! The context reaches the dispatcher through a task-local scope that the
//! gateway sets around one RPC ([`run_scoped`]). The dispatcher only uses it for
//! a proof that carries this connection's own device and credential; anything
//! else, and any code path that leaves the task (a `spawn_blocking`), falls
//! back to full per-request authentication.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::sync::watch;
use vibex_core::{
    DeviceId, ErrorCategory, RemoteActionClass, RemoteAuditAction, RemoteAuditOutcome,
    RemoteAuditRecord, RemoteAuthContext, RemoteAuthProof, RemoteCloseCode, RemoteCloseReason,
    RemoteDevicePermissionLevel, RemoteDeviceRole, RemoteDeviceStatus, RemoteRetryClass, RequestId,
    VibexError, VibexResult, unix_timestamp_ms,
};
use vibex_db::{
    DbConnection, DbConnectionPool, RemoteAuditRepository, RemoteDeviceRecord,
    RemoteDeviceRepository,
};

#[cfg(test)]
use super::open_migrated_database;
use super::{RemoteTrustService, audit_target_for_action, hash_secret, remote_error};

/// How often a connection may write its device's `last_seen`.
pub(crate) const LAST_SEEN_WRITE_INTERVAL_MS: i64 = 30_000;
/// The window one aggregated read audit row covers.
pub(crate) const READ_AUDIT_WINDOW_MS: i64 = 60_000;
/// How long after a window closes its counts are written, so requests that
/// were admitted at the boundary are still in it.
const READ_AUDIT_FLUSH_DELAY_MS: i64 = 1_000;

/// Number of entries in `device_epochs` at which inserting a new device
/// opportunistically prunes any zero-receiver senders left behind by detached
/// external `watch::Receiver` clones.
const DEVICE_EPOCHS_PRUNE_THRESHOLD: usize = 64;

type EpochSender = Arc<watch::Sender<u64>>;

fn device_epochs() -> &'static Mutex<std::collections::HashMap<DeviceId, EpochSender>> {
    static EPOCHS: OnceLock<Mutex<std::collections::HashMap<DeviceId, EpochSender>>> =
        OnceLock::new();
    EPOCHS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn subscribe_device_epoch(device_id: &DeviceId) -> watch::Receiver<u64> {
    let mut map = device_epochs()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !map.contains_key(device_id) && map.len() >= DEVICE_EPOCHS_PRUNE_THRESHOLD {
        map.retain(|_, sender| sender.receiver_count() > 0 || Arc::strong_count(sender) > 1);
    }
    map.entry(device_id.clone())
        .or_insert_with(|| Arc::new(watch::channel(0).0))
        .subscribe()
}

fn prune_unused_device_epoch(device_id: &DeviceId) {
    let mut map = device_epochs()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(sender) = map.get(device_id)
        && sender.receiver_count() == 0
        && Arc::strong_count(sender) == 1
    {
        map.remove(device_id);
    }
}

/// Drops a pre-establishment `watch::Receiver` and reclaims its map entry if
/// `ConnectionAuth::establish` exits before constructing `Inner`.
struct EpochSubscriptionGuard<'a> {
    device_id: &'a DeviceId,
    receiver: Option<watch::Receiver<u64>>,
}

impl<'a> EpochSubscriptionGuard<'a> {
    fn subscribe(device_id: &'a DeviceId) -> Self {
        Self {
            device_id,
            receiver: Some(subscribe_device_epoch(device_id)),
        }
    }

    fn into_receiver(mut self) -> watch::Receiver<u64> {
        self.receiver.take().expect("epoch receiver not yet taken")
    }
}

impl Drop for EpochSubscriptionGuard<'_> {
    fn drop(&mut self) {
        if let Some(receiver) = self.receiver.take() {
            drop(receiver);
            prune_unused_device_epoch(self.device_id);
        }
    }
}

/// Marks every connection context of `device_id` in this process stale.
///
/// Called by each trust-store change that alters what a device may do —
/// revoke, delete, restore, rename, and a pairing claim that replaces a grant —
/// after the change has committed. The order matters: a context subscribes to
/// the epoch before it first reads the store, so a change either committed
/// before that read (and the read saw it) or is followed by a bump the context
/// is notified of, and its re-validation reads the committed row.
pub(crate) fn invalidate_device(device_id: &DeviceId) {
    let mut map = device_epochs()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let remove = match map.get(device_id) {
        Some(sender) => {
            sender.send_modify(|epoch| *epoch = epoch.wrapping_add(1));
            sender.receiver_count() == 0 && Arc::strong_count(sender) == 1
        }
        None => false,
    };
    if remove {
        map.remove(device_id);
    }
}

/// What a connection was authenticated against. Any change to it means the
/// connection no longer speaks for the grant the device holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Grant {
    status: RemoteDeviceStatus,
    auth_secret_hash: String,
    grant_revision: u64,
    permission_level: RemoteDevicePermissionLevel,
    device_role: RemoteDeviceRole,
    public_key: Option<String>,
}

impl Grant {
    fn of(record: &RemoteDeviceRecord) -> Self {
        Self {
            status: record.detail.status,
            auth_secret_hash: record.auth_secret_hash.clone(),
            grant_revision: record.detail.grant_revision,
            permission_level: record.detail.permission_level,
            device_role: record.device_role,
            public_key: record.detail.public_key.clone(),
        }
    }
}

/// Why a connection's grant no longer holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rejection {
    /// The device row is gone.
    Unknown,
    /// The device was revoked.
    Revoked,
    /// The device's credential is not the one this connection presented — a
    /// re-pairing replaced it.
    Credential,
    /// Same credential, different grant: permission level, revision, role,
    /// identity key, or status changed.
    GrantChanged,
}

impl Rejection {
    fn check(record: Option<&RemoteDeviceRecord>, token_hash: &str) -> Result<(), Self> {
        let Some(record) = record else {
            return Err(Self::Unknown);
        };
        if record.detail.status == RemoteDeviceStatus::Revoked {
            return Err(Self::Revoked);
        }
        if record.auth_secret_hash != token_hash {
            return Err(Self::Credential);
        }
        Ok(())
    }

    fn error(self) -> VibexError {
        match self {
            Self::Unknown => remote_error("remote_device_unknown", "remote device is unknown"),
            Self::Revoked => remote_error("remote_device_revoked", "remote device is revoked"),
            Self::Credential => remote_error("remote_auth_invalid", "remote authentication failed"),
            Self::GrantChanged => VibexError::new(
                ErrorCategory::Permission,
                "remote_permission_context_changed",
                "remote device permissions changed; establish a new connection",
            ),
        }
    }

    fn audit_reason(self) -> &'static str {
        match self {
            Self::Unknown => "device record removed",
            Self::Revoked => "revoked",
            Self::Credential => "invalid token",
            Self::GrantChanged => "device grant changed during the connection",
        }
    }

    fn close_reason(self) -> RemoteCloseReason {
        match self {
            Self::Unknown | Self::Revoked => RemoteCloseReason {
                code: RemoteCloseCode::DeviceRevoked,
                message: "remote device access was revoked".to_string(),
                retry: RemoteRetryClass::Never,
            },
            Self::Credential | Self::GrantChanged => RemoteCloseReason {
                code: RemoteCloseCode::AuthenticationRequired,
                message: "remote device grant changed; authenticate again".to_string(),
                retry: RemoteRetryClass::RefreshAuthentication,
            },
        }
    }
}

/// Reads counted in one window for one action class.
#[derive(Debug, Clone)]
struct ReadTally {
    window_start_ms: i64,
    action: RemoteActionClass,
    count: u32,
    last_at_ms: i64,
    display_name: String,
}

struct State {
    grant: Grant,
    auth: RemoteAuthContext,
    validated_at_ms: i64,
    rejection: Option<Rejection>,
    last_seen_written_ms: i64,
    last_activity_ms: i64,
    reads: Vec<ReadTally>,
    flush_scheduled: bool,
}

struct Inner {
    db_path: PathBuf,
    db_pool: DbConnectionPool,
    device_id: DeviceId,
    token_hash: String,
    /// Subscribed before the store was read at establishment, so every bump
    /// after that read shows as a change on clones of it. Always `Some` until
    /// `Drop::drop` releases it prior to pruning `device_epochs()`.
    epoch_seen: Option<watch::Receiver<u64>>,
    rejected: watch::Sender<Option<RemoteCloseReason>>,
    state: Mutex<State>,
}

/// The authenticated state of one Remote v2 connection. Cheap to clone; all
/// clones share one context.
#[derive(Clone)]
pub(crate) struct ConnectionAuth {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for ConnectionAuth {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ConnectionAuth")
            .field("device_id", &self.inner.device_id)
            .finish_non_exhaustive()
    }
}

impl ConnectionAuth {
    /// Establishes the context for a connection whose hello or ticket already
    /// authenticated `proof`. Reads the store once and writes nothing on
    /// success: the authentication that admitted the connection is what wrote
    /// its `DeviceAuthenticated` row and `last_seen`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn establish(
        conn: &DbConnection,
        db_path: &Path,
        proof: &RemoteAuthProof,
    ) -> VibexResult<Self> {
        Self::establish_with_pool(conn, DbConnectionPool::new(db_path), proof)
    }

    pub(crate) fn establish_with_pool(
        conn: &DbConnection,
        db_pool: DbConnectionPool,
        proof: &RemoteAuthProof,
    ) -> VibexResult<Self> {
        let epoch_guard = EpochSubscriptionGuard::subscribe(&proof.device_id);
        let record = RemoteDeviceRepository::get(conn, &proof.device_id)?;
        let token_hash = hash_secret(&proof.auth_token);
        if let Err(rejection) = Rejection::check(record.as_ref(), &token_hash) {
            audit_rejection(conn, &proof.device_id, rejection)?;
            return Err(rejection.error());
        }
        let Some(record) = record else {
            return Err(Rejection::Unknown.error());
        };
        let now = unix_timestamp_ms();
        // Activity starts at what the store already holds, so a connection
        // that closes without a request writes nothing.
        let last_seen = record.detail.last_seen_at_ms.unwrap_or(i64::MIN);
        let (rejected, _) = watch::channel(None);
        let epoch_seen = epoch_guard.into_receiver();
        let db_path = db_pool.db_path().to_path_buf();
        Ok(Self {
            inner: Arc::new(Inner {
                db_path,
                db_pool,
                device_id: proof.device_id.clone(),
                token_hash,
                epoch_seen: Some(epoch_seen),
                rejected,
                state: Mutex::new(State {
                    grant: Grant::of(&record),
                    auth: RemoteAuthContext {
                        device_id: record.detail.device_id.clone(),
                        display_name: record.detail.display_name.clone(),
                        permission_level: record.detail.permission_level,
                        device_role: record.device_role,
                        authenticated_at_ms: now,
                    },
                    validated_at_ms: now,
                    rejection: None,
                    last_seen_written_ms: last_seen,
                    last_activity_ms: last_seen,
                    reads: Vec::new(),
                    flush_scheduled: false,
                }),
            }),
        })
    }

    /// Whether `proof` is this connection's own credential. Only such a proof
    /// may be answered from the context.
    pub(crate) fn matches(&self, proof: &RemoteAuthProof) -> bool {
        proof.device_id == self.inner.device_id
            && hash_secret(&proof.auth_token) == self.inner.token_hash
    }

    /// Fires whenever a trust-store change in this process touched the device.
    pub(crate) fn epoch_changes(&self) -> watch::Receiver<u64> {
        self.inner
            .epoch_seen
            .as_ref()
            .expect("epoch_seen is present until Inner drops")
            .clone()
    }

    /// Fires once, with the reason to close, when the context is rejected.
    pub(crate) fn rejections(&self) -> watch::Receiver<Option<RemoteCloseReason>> {
        self.inner.rejected.subscribe()
    }

    /// Milliseconds since the grant was last confirmed against the store.
    pub(crate) fn validated_age_ms(&self) -> i64 {
        unix_timestamp_ms().saturating_sub(self.inner.lock().validated_at_ms)
    }

    /// Confirms the connection's grant against the store and returns the
    /// device's current auth context. Writes nothing unless the grant no
    /// longer holds, in which case the failure is audited, the context is
    /// latched closed, and watchers of [`Self::rejections`] are told.
    pub(crate) fn validate(&self, conn: &DbConnection) -> VibexResult<RemoteAuthContext> {
        if let Some(rejection) = self.inner.lock().rejection {
            audit_rejection(conn, &self.inner.device_id, rejection)?;
            return Err(rejection.error());
        }
        // The store is read without holding the lock, so concurrent requests
        // on one connection do not queue on each other.
        let record = RemoteDeviceRepository::get(conn, &self.inner.device_id)?;
        let outcome = Rejection::check(record.as_ref(), &self.inner.token_hash);
        let mut state = self.inner.lock();
        if state.rejection.is_none() {
            let outcome = outcome.and_then(|()| match &record {
                Some(record) if Grant::of(record) == state.grant => Ok(()),
                _ => Err(Rejection::GrantChanged),
            });
            match outcome {
                Ok(()) => {
                    if let Some(record) = record {
                        // A rename is metadata: it keeps the grant and only
                        // refreshes the name audit rows use.
                        state.auth.display_name = record.detail.display_name;
                    }
                    state.validated_at_ms = unix_timestamp_ms();
                    return Ok(state.auth.clone());
                }
                Err(rejection) => state.rejection = Some(rejection),
            }
        }
        let rejection = state.rejection.unwrap_or(Rejection::GrantChanged);
        drop(state);
        // The failure is written before watchers are told: a socket closes as
        // soon as it sees the rejection, and its close frame must not reach
        // the client before the audit row that explains it is committed. The
        // watchers are told even if the write fails, so the connection still
        // closes.
        let audited = audit_rejection(conn, &self.inner.device_id, rejection);
        self.inner.rejected.send_if_modified(|reason| match reason {
            Some(_) => false,
            None => {
                *reason = Some(rejection.close_reason());
                true
            }
        });
        audited?;
        Err(rejection.error())
    }

    /// [`Self::validate`] for a request that is not an authorization decision
    /// (a live frame, an idempotency replay), counting it as activity.
    pub(crate) fn authenticate(&self, conn: &DbConnection) -> VibexResult<RemoteAuthContext> {
        let auth = self.validate(conn)?;
        self.record_activity(conn, unix_timestamp_ms())?;
        Ok(auth)
    }

    /// Authorizes one request on this connection.
    ///
    /// The grant is confirmed against the store first. An allowed read action
    /// on a request the gateway classified as read-only is counted toward the
    /// minute's aggregated audit row; every other decision is audited now, one
    /// row per call, exactly as `RemoteTrustService::authorize_action` does.
    pub(crate) fn authorize(
        &self,
        conn: &DbConnection,
        action: RemoteActionClass,
        read_only: bool,
        request_id: Option<RequestId>,
        correlation_id: Option<vibex_core::CorrelationId>,
    ) -> VibexResult<RemoteAuthContext> {
        self.authorize_at(
            conn,
            action,
            read_only,
            request_id,
            correlation_id,
            unix_timestamp_ms(),
        )
    }

    fn authorize_at(
        &self,
        conn: &DbConnection,
        action: RemoteActionClass,
        read_only: bool,
        request_id: Option<RequestId>,
        correlation_id: Option<vibex_core::CorrelationId>,
        now: i64,
    ) -> VibexResult<RemoteAuthContext> {
        let auth = self.validate(conn)?;
        let allowed = RemoteTrustService::action_allowed(&auth, action);
        if allowed && read_only && is_read_action(action) {
            self.tally_read(&auth, action, now);
        } else {
            RemoteTrustService::audit_authorization(
                conn,
                &auth,
                action,
                allowed,
                request_id,
                correlation_id,
            )?;
        }
        self.record_activity(conn, now)?;
        if allowed {
            Ok(auth)
        } else {
            Err(RemoteTrustService::permission_denied())
        }
    }

    /// Writes every pending read count and the latest activity time. Called
    /// when the connection closes; also run when the last clone is dropped.
    pub(crate) fn flush(&self) -> VibexResult<()> {
        self.inner.flush_all(true)
    }

    fn tally_read(&self, auth: &RemoteAuthContext, action: RemoteActionClass, now: i64) {
        let window_start_ms = now - now.rem_euclid(READ_AUDIT_WINDOW_MS);
        let schedule =
            {
                let mut state = self.inner.lock();
                match state.reads.iter_mut().find(|tally| {
                    tally.window_start_ms == window_start_ms && tally.action == action
                }) {
                    Some(tally) => {
                        tally.count = tally.count.saturating_add(1);
                        tally.last_at_ms = tally.last_at_ms.max(now);
                        tally.display_name.clone_from(&auth.display_name);
                    }
                    None => state.reads.push(ReadTally {
                        window_start_ms,
                        action,
                        count: 1,
                        last_at_ms: now,
                        display_name: auth.display_name.clone(),
                    }),
                }
                !std::mem::replace(&mut state.flush_scheduled, true)
            };
        if schedule {
            self.schedule_flush(now);
        }
    }

    /// Throttled `last_seen`, plus any read counts whose window has ended.
    fn record_activity(&self, conn: &DbConnection, now: i64) -> VibexResult<()> {
        let (write_last_seen, due) = {
            let mut state = self.inner.lock();
            state.last_activity_ms = state.last_activity_ms.max(now);
            let write =
                now.saturating_sub(state.last_seen_written_ms) >= LAST_SEEN_WRITE_INTERVAL_MS;
            if write {
                state.last_seen_written_ms = now;
            }
            (write, take_due_reads(&mut state.reads, now))
        };
        if write_last_seen {
            RemoteDeviceRepository::update_last_seen(conn, &self.inner.device_id, now)?;
        }
        self.inner.write_reads(conn, due)
    }

    /// Writes the current window once it has ended, on a blocking worker, even
    /// if the connection makes no further request. Without a runtime the
    /// counts wait for the next request, the close, or the drop.
    fn schedule_flush(&self, now: i64) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.inner.lock().flush_scheduled = false;
            return;
        };
        let window_end = now - now.rem_euclid(READ_AUDIT_WINDOW_MS) + READ_AUDIT_WINDOW_MS;
        let delay_ms = (window_end + READ_AUDIT_FLUSH_DELAY_MS - now).max(0);
        let inner = Arc::downgrade(&self.inner);
        handle.spawn(async move {
            tokio::time::sleep(Duration::from_millis(u64::try_from(delay_ms).unwrap_or(0))).await;
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(inner) = inner.upgrade() {
                    let auth = ConnectionAuth { inner };
                    auth.flush_elapsed_windows();
                }
            })
            .await;
        });
    }

    fn flush_elapsed_windows(&self) {
        let now = unix_timestamp_ms();
        let (due, reschedule) = {
            let mut state = self.inner.lock();
            let due = take_due_reads(&mut state.reads, now);
            let reschedule = !state.reads.is_empty();
            state.flush_scheduled = reschedule;
            (due, reschedule)
        };
        if !due.is_empty()
            && let Ok(conn) = self.inner.db_pool.open_migrated()
        {
            let _ = self.inner.write_reads(&conn, due);
        }
        if reschedule {
            self.schedule_flush(now);
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes `tallies` as aggregated rows. Whatever could not be written goes
    /// back to the pending list, so a failed write is retried rather than
    /// lost and a written one is never counted twice.
    fn write_reads(&self, conn: &DbConnection, tallies: Vec<ReadTally>) -> VibexResult<()> {
        if tallies.is_empty() {
            return Ok(());
        }
        // A deleted device's history keeps its rows with the device link
        // cleared (the foreign key is `ON DELETE SET NULL`); counts flushed
        // after the deletion are written the same way.
        let device_id = match RemoteDeviceRepository::get(conn, &self.device_id) {
            Ok(record) => record.map(|_| self.device_id.clone()),
            Err(error) => {
                self.requeue(tallies);
                return Err(error);
            }
        };
        let mut remaining = tallies.into_iter();
        while let Some(tally) = remaining.next() {
            let (record, prefix, suffix) =
                aggregated_read_record(&self.device_id, device_id.clone(), &tally);
            if let Err(error) = RemoteAuditRepository::accumulate(conn, &record, &prefix, &suffix) {
                self.requeue(std::iter::once(tally).chain(remaining).collect());
                return Err(error);
            }
        }
        Ok(())
    }

    fn requeue(&self, tallies: Vec<ReadTally>) {
        let mut state = self.lock();
        for tally in tallies {
            match state.reads.iter_mut().find(|pending| {
                pending.window_start_ms == tally.window_start_ms && pending.action == tally.action
            }) {
                Some(pending) => {
                    pending.count = pending.count.saturating_add(tally.count);
                    pending.last_at_ms = pending.last_at_ms.max(tally.last_at_ms);
                }
                None => state.reads.push(tally),
            }
        }
    }

    fn flush_all(&self, create_database: bool) -> VibexResult<()> {
        let (reads, last_activity) = {
            let mut state = self.lock();
            let reads = std::mem::take(&mut state.reads);
            let last_activity = (state.last_activity_ms > state.last_seen_written_ms)
                .then_some(state.last_activity_ms);
            if let Some(last_activity) = last_activity {
                state.last_seen_written_ms = last_activity;
            }
            (reads, last_activity)
        };
        if reads.is_empty() && last_activity.is_none() {
            return Ok(());
        }
        // A context dropped after its database went away (a test's temporary
        // directory) must not create a new one.
        if !create_database && !self.db_path.exists() {
            return Ok(());
        }
        let conn = match self.db_pool.open_migrated() {
            Ok(conn) => conn,
            Err(error) => {
                self.requeue(reads);
                return Err(error);
            }
        };
        let written = self.write_reads(&conn, reads);
        if let Some(last_activity) = last_activity
            && RemoteDeviceRepository::get(&conn, &self.device_id)?.is_some()
        {
            RemoteDeviceRepository::update_last_seen(&conn, &self.device_id, last_activity)?;
        }
        written
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.flush_all(false);
        if let Some(receiver) = self.epoch_seen.take() {
            drop(receiver);
            prune_unused_device_epoch(&self.device_id);
        }
    }
}

/// Splits off the tallies whose window has ended by `now`.
fn take_due_reads(reads: &mut Vec<ReadTally>, now: i64) -> Vec<ReadTally> {
    let current_window = now - now.rem_euclid(READ_AUDIT_WINDOW_MS);
    let (due, pending): (Vec<_>, Vec<_>) = std::mem::take(reads)
        .into_iter()
        .partition(|tally| tally.window_start_ms < current_window);
    *reads = pending;
    due
}

fn is_read_action(action: RemoteActionClass) -> bool {
    match action {
        RemoteActionClass::ReadProject
        | RemoteActionClass::ReadAgentSession
        | RemoteActionClass::ReadProviderSettings
        | RemoteActionClass::ReadDeviceManagement => true,
        RemoteActionClass::ResolvePermission
        | RemoteActionClass::ResolveElicitation
        | RemoteActionClass::MutateAgentSession
        | RemoteActionClass::MutateAgentAuthentication
        | RemoteActionClass::MutateFile
        | RemoteActionClass::MutateGit
        | RemoteActionClass::MutateTerminal
        | RemoteActionClass::MutateProviderSettings
        | RemoteActionClass::MutateDeviceManagement
        | RemoteActionClass::PeerBotCollaborate
        | RemoteActionClass::PeerDelegation => false,
    }
}

/// The audit id of one (device, action class, window) row. Deterministic, so
/// every flush for the window — from any connection of the device — adds to
/// the same row.
fn aggregated_read_audit_id(
    device_id: &DeviceId,
    action: RemoteActionClass,
    window_start_ms: i64,
) -> RequestId {
    let mut digest = Sha256::new();
    digest.update(b"vibex.remote.read-audit.v1\0");
    digest.update(device_id.as_str().as_bytes());
    digest.update(b"\0");
    digest.update(format!("{action:?}").as_bytes());
    digest.update(b"\0");
    digest.update(window_start_ms.to_be_bytes());
    let digest = digest.finalize();
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        hex.push_str(&format!("{byte:02x}"));
    }
    RequestId::parse(format!("{}_{hex}", RequestId::PREFIX)).unwrap_or_default()
}

fn aggregated_read_record(
    owner: &DeviceId,
    device_id: Option<DeviceId>,
    tally: &ReadTally,
) -> (RemoteAuditRecord, String, String) {
    let prefix = format!(
        "Device '{}' requested {:?}: allowed (",
        tally.display_name, tally.action
    );
    let suffix = " reads in this minute, aggregated)".to_string();
    let record = RemoteAuditRecord {
        audit_id: aggregated_read_audit_id(owner, tally.action, tally.window_start_ms),
        device_id,
        action: RemoteAuditAction::PermissionAllowed,
        target_kind: audit_target_for_action(tally.action),
        target_id: Some(format!("{:?}", tally.action)),
        outcome: RemoteAuditOutcome::Allowed,
        redacted_summary: format!("{prefix}{}{suffix}", tally.count),
        request_id: None,
        correlation_id: None,
        created_at_ms: tally.last_at_ms,
        event_count: tally.count,
    };
    (record, prefix, suffix)
}

fn audit_rejection(
    conn: &DbConnection,
    device_id: &DeviceId,
    rejection: Rejection,
) -> VibexResult<()> {
    // An authentication failure is always written per call. A removed device
    // has no row for the audit to reference, so its failure is written
    // without the link, as its history already is.
    let device = (rejection != Rejection::Unknown).then(|| device_id.clone());
    RemoteTrustService::audit_auth_failure(conn, device, rejection.audit_reason())
}

tokio::task_local! {
    static CONNECTION_SCOPE: ConnectionScope;
}

/// The connection one RPC arrived on, and how the gateway classified it.
#[derive(Clone)]
pub(crate) struct ConnectionScope {
    pub(crate) auth: ConnectionAuth,
    /// `rpc_is_cancellable`: the request type's exhaustive `is_read_only`,
    /// and no mutation contract.
    pub(crate) read_only: bool,
}

/// Runs one RPC with its connection context in scope.
pub(crate) async fn run_scoped<F: Future>(
    auth: Option<ConnectionAuth>,
    read_only: bool,
    future: F,
) -> F::Output {
    match auth {
        Some(auth) => {
            CONNECTION_SCOPE
                .scope(ConnectionScope { auth, read_only }, future)
                .await
        }
        None => future.await,
    }
}

/// The current RPC's connection context, if `proof` is that connection's own
/// credential.
pub(crate) fn scope_for(proof: &RemoteAuthProof) -> Option<ConnectionScope> {
    CONNECTION_SCOPE
        .try_with(ConnectionScope::clone)
        .ok()
        .filter(|scope| scope.auth.matches(proof))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        RemoteAuditListRequest, RemoteClaimPairingCodeRequest, RemoteCreatePairingCodeRequest,
        RemoteDeleteDeviceRequest, RemoteRenameDeviceRequest, RemoteRestoreDeviceRequest,
        RemoteRevokeDeviceRequest,
    };

    struct Store {
        _directory: tempfile::TempDir,
        db_path: PathBuf,
        conn: DbConnection,
    }

    fn store() -> Store {
        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("remote.db");
        let conn = open_migrated_database(&db_path).unwrap();
        Store {
            _directory: directory,
            db_path,
            conn,
        }
    }

    fn pair(
        conn: &DbConnection,
        permission_level: RemoteDevicePermissionLevel,
        public_key: &str,
    ) -> RemoteAuthProof {
        let created = RemoteTrustService::create_pairing_code(
            conn,
            RemoteCreatePairingCodeRequest {
                permission_level,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let claimed = RemoteTrustService::claim_pairing_code(
            conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: created.pairing_code,
                display_name: "Pixel".to_string(),
                public_key: Some(public_key.to_string()),
            },
        )
        .unwrap();
        RemoteAuthProof {
            device_id: claimed.device.device_id,
            auth_token: claimed.auth_token,
        }
    }

    fn audits(conn: &DbConnection) -> Vec<RemoteAuditRecord> {
        RemoteAuditRepository::list(
            conn,
            &RemoteAuditListRequest {
                device_id: None,
                limit: Some(500),
            },
        )
        .unwrap()
    }

    fn aggregated_reads(conn: &DbConnection, action: RemoteActionClass) -> Vec<RemoteAuditRecord> {
        audits(conn)
            .into_iter()
            .filter(|record| {
                record.action == RemoteAuditAction::PermissionAllowed
                    && record.request_id.is_none()
                    && record.target_id.as_deref() == Some(format!("{action:?}").as_str())
            })
            .collect()
    }

    /// Rows inserted, updated, or deleted through `conn` so far.
    fn writes(conn: &DbConnection) -> i64 {
        conn.query_row("SELECT total_changes()", [], |row| row.get(0))
            .unwrap()
    }

    fn last_seen(conn: &DbConnection, device_id: &DeviceId) -> Option<i64> {
        RemoteDeviceRepository::get(conn, device_id)
            .unwrap()
            .unwrap()
            .detail
            .last_seen_at_ms
    }

    /// A time one second into the first minute that starts at least a
    /// minute after the device was last seen, so the first request writes
    /// `last_seen` once and the window boundaries are known.
    fn quiet_minute(conn: &DbConnection, device_id: &DeviceId) -> i64 {
        let seen = last_seen(conn, device_id).unwrap();
        let next = seen + READ_AUDIT_WINDOW_MS;
        next - next.rem_euclid(READ_AUDIT_WINDOW_MS) + READ_AUDIT_WINDOW_MS + 1_000
    }

    fn read(
        auth: &ConnectionAuth,
        conn: &DbConnection,
        now: i64,
    ) -> VibexResult<RemoteAuthContext> {
        auth.authorize_at(
            conn,
            RemoteActionClass::ReadAgentSession,
            true,
            Some(RequestId::new()),
            None,
            now,
        )
    }

    #[test]
    fn reads_write_nothing_per_request_and_flush_as_one_row_per_minute() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let t0 = quiet_minute(&store.conn, &proof.device_id);
        let rows_before = audits(&store.conn).len();

        // The first request of the connection writes `last_seen` once.
        read(&auth, &store.conn, t0).unwrap();
        assert_eq!(last_seen(&store.conn, &proof.device_id), Some(t0));
        let steady = writes(&store.conn);
        for offset in 1..50 {
            read(&auth, &store.conn, t0 + offset).unwrap();
        }
        // The steady state: 49 more reads, not one SQLite write.
        assert_eq!(writes(&store.conn), steady);
        assert_eq!(audits(&store.conn).len(), rows_before);

        // The next minute's first request writes the finished minute as one
        // row (and `last_seen`, which is due again).
        read(&auth, &store.conn, t0 + READ_AUDIT_WINDOW_MS).unwrap();
        let rows = aggregated_reads(&store.conn, RemoteActionClass::ReadAgentSession);
        assert_eq!(rows.len(), 1, "{rows:?}");
        let row = &rows[0];
        assert_eq!(row.event_count, 50);
        assert_eq!(row.created_at_ms, t0 + 49);
        assert_eq!(row.device_id.as_ref(), Some(&proof.device_id));
        assert_eq!(row.outcome, RemoteAuditOutcome::Allowed);
        assert_eq!(
            row.redacted_summary,
            "Device 'Pixel' requested ReadAgentSession: allowed (50 reads in this minute, aggregated)"
        );
        assert!(!row.redacted_summary.contains(&proof.auth_token));
        // No per-request permission or authentication rows were written.
        assert!(
            audits(&store.conn)
                .iter()
                .all(|record| record.action != RemoteAuditAction::DeviceAuthenticated)
        );

        // Closing writes the open minute.
        auth.flush().unwrap();
        let rows = aggregated_reads(&store.conn, RemoteActionClass::ReadAgentSession);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows.iter().map(|row| row.event_count).sum::<u32>(),
            51,
            "{rows:?}"
        );
    }

    #[test]
    fn last_seen_is_throttled_and_the_final_activity_is_written_on_close() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let t0 = quiet_minute(&store.conn, &proof.device_id);

        read(&auth, &store.conn, t0).unwrap();
        read(&auth, &store.conn, t0 + LAST_SEEN_WRITE_INTERVAL_MS - 1).unwrap();
        assert_eq!(last_seen(&store.conn, &proof.device_id), Some(t0));
        read(&auth, &store.conn, t0 + LAST_SEEN_WRITE_INTERVAL_MS).unwrap();
        assert_eq!(
            last_seen(&store.conn, &proof.device_id),
            Some(t0 + LAST_SEEN_WRITE_INTERVAL_MS)
        );
        read(&auth, &store.conn, t0 + LAST_SEEN_WRITE_INTERVAL_MS + 5).unwrap();
        auth.flush().unwrap();
        assert_eq!(
            last_seen(&store.conn, &proof.device_id),
            Some(t0 + LAST_SEEN_WRITE_INTERVAL_MS + 5)
        );
        // A second close has nothing left to write.
        let settled = writes(&store.conn);
        auth.flush().unwrap();
        assert_eq!(writes(&store.conn), settled);
    }

    #[test]
    fn mutations_denials_and_unclassified_reads_are_audited_per_call() {
        let store = store();
        let full = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &full).unwrap();
        let now = quiet_minute(&store.conn, &full.device_id);

        let mutations = (0..3).map(|_| RequestId::new()).collect::<Vec<_>>();
        for request_id in &mutations {
            // A mutation is audited per call even when the RPC around it was
            // classified read-only.
            auth.authorize_at(
                &store.conn,
                RemoteActionClass::MutateGit,
                true,
                Some(request_id.clone()),
                None,
                now,
            )
            .unwrap();
        }
        // A read class inside an RPC that is not provably read-only.
        let unclassified = RequestId::new();
        auth.authorize_at(
            &store.conn,
            RemoteActionClass::ReadProject,
            false,
            Some(unclassified.clone()),
            None,
            now,
        )
        .unwrap();
        let rows = audits(&store.conn);
        for request_id in mutations.iter().chain(std::iter::once(&unclassified)) {
            let row = rows
                .iter()
                .find(|row| row.request_id.as_ref() == Some(request_id))
                .expect("a per-call row for the request");
            assert_eq!(row.action, RemoteAuditAction::PermissionAllowed);
            assert_eq!(row.event_count, 1);
        }

        // A denial is written per call, read class or not.
        let read_only = pair(&store.conn, RemoteDevicePermissionLevel::ReadOnly, "key-b");
        let limited = ConnectionAuth::establish(&store.conn, &store.db_path, &read_only).unwrap();
        let denied_request = RequestId::new();
        let error = limited
            .authorize_at(
                &store.conn,
                RemoteActionClass::ReadDeviceManagement,
                true,
                Some(denied_request.clone()),
                None,
                now,
            )
            .unwrap_err();
        assert_eq!(error.code, "remote_permission_denied");
        let denied = audits(&store.conn)
            .into_iter()
            .find(|row| row.request_id.as_ref() == Some(&denied_request))
            .expect("a per-call denial row");
        assert_eq!(denied.action, RemoteAuditAction::PermissionDenied);
        assert_eq!(denied.outcome, RemoteAuditOutcome::Denied);
        assert!(aggregated_reads(&store.conn, RemoteActionClass::ReadDeviceManagement).is_empty());
    }

    #[test]
    fn revocation_rejects_the_next_request_and_signals_the_connection() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let epoch = auth.epoch_changes();
        let rejections = auth.rejections();
        let now = quiet_minute(&store.conn, &proof.device_id);
        read(&auth, &store.conn, now).unwrap();
        assert!(!epoch.has_changed().unwrap());

        RemoteTrustService::revoke_device(
            &store.conn,
            RemoteRevokeDeviceRequest {
                device_id: proof.device_id.clone(),
                reason: None,
            },
        )
        .unwrap();
        // The open connection is told at once, before any request.
        assert!(epoch.has_changed().unwrap());
        let failures_before = audits(&store.conn)
            .iter()
            .filter(|row| row.action == RemoteAuditAction::DeviceAuthFailed)
            .count();
        let error = read(&auth, &store.conn, now + 1).unwrap_err();
        assert_eq!(error.code, "remote_device_revoked");
        let reason = rejections
            .borrow()
            .clone()
            .expect("the connection is told to close");
        assert_eq!(reason.code, RemoteCloseCode::DeviceRevoked);
        assert_eq!(reason.retry, RemoteRetryClass::Never);

        // Restoring the device does not revive a connection that saw its
        // revocation; every rejected request is audited.
        RemoteTrustService::restore_device(
            &store.conn,
            RemoteRestoreDeviceRequest {
                device_id: proof.device_id.clone(),
                reason: None,
            },
        )
        .unwrap();
        assert_eq!(
            read(&auth, &store.conn, now + 2).unwrap_err().code,
            "remote_device_revoked"
        );
        let failures = audits(&store.conn)
            .iter()
            .filter(|row| row.action == RemoteAuditAction::DeviceAuthFailed)
            .count();
        assert_eq!(failures, failures_before + 2);
        // The read made before the revocation is still written.
        auth.flush().unwrap();
        assert_eq!(
            aggregated_reads(&store.conn, RemoteActionClass::ReadAgentSession)[0].event_count,
            1
        );
    }

    #[test]
    fn a_revocation_written_by_another_process_rejects_the_next_request() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let epoch = auth.epoch_changes();
        let now = quiet_minute(&store.conn, &proof.device_id);
        read(&auth, &store.conn, now).unwrap();

        // Another process sharing the database cannot bump this process's
        // epoch; it only changes the row.
        let other = open_migrated_database(&store.db_path).unwrap();
        RemoteDeviceRepository::revoke(&other, &proof.device_id, now).unwrap();
        assert!(!epoch.has_changed().unwrap());

        let error = read(&auth, &store.conn, now + 1).unwrap_err();
        assert_eq!(error.code, "remote_device_revoked");
        assert!(auth.rejections().borrow().is_some());
    }

    #[test]
    fn a_permission_change_takes_effect_on_the_next_request() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let now = quiet_minute(&store.conn, &proof.device_id);
        auth.authorize_at(
            &store.conn,
            RemoteActionClass::MutateGit,
            false,
            None,
            None,
            now,
        )
        .unwrap();

        // A downgrade that keeps the credential (written by another process,
        // or by a future grant editor) is a grant the connection did not
        // authenticate with: the next request is refused before it runs and
        // the connection is asked to authenticate again.
        let other = open_migrated_database(&store.db_path).unwrap();
        other
            .execute(
                "UPDATE remote_devices SET permission_level = 'read_only' WHERE device_id = ?1",
                [proof.device_id.as_str()],
            )
            .unwrap();
        let error = auth
            .authorize_at(
                &store.conn,
                RemoteActionClass::ReadProject,
                true,
                None,
                None,
                now + 1,
            )
            .unwrap_err();
        assert_eq!(error.code, "remote_permission_context_changed");
        let reason = auth.rejections().borrow().clone().unwrap();
        assert_eq!(reason.code, RemoteCloseCode::AuthenticationRequired);
        assert_eq!(reason.retry, RemoteRetryClass::RefreshAuthentication);

        // A new connection is established at the new level.
        let downgraded = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        assert_eq!(
            downgraded
                .authorize_at(
                    &store.conn,
                    RemoteActionClass::MutateGit,
                    false,
                    None,
                    None,
                    now + 2
                )
                .unwrap_err()
                .code,
            "remote_permission_denied"
        );
        downgraded
            .authorize_at(
                &store.conn,
                RemoteActionClass::ReadProject,
                true,
                None,
                None,
                now + 3,
            )
            .unwrap();
    }

    #[test]
    fn a_re_pairing_rejects_connections_on_the_replaced_grant() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let epoch = auth.epoch_changes();
        let now = quiet_minute(&store.conn, &proof.device_id);
        read(&auth, &store.conn, now).unwrap();

        // The same client pairs again, at a lower level: same row, new grant.
        let repaired = pair(&store.conn, RemoteDevicePermissionLevel::ReadOnly, "key-a");
        assert_eq!(repaired.device_id, proof.device_id);
        assert!(epoch.has_changed().unwrap());
        let error = read(&auth, &store.conn, now + 1).unwrap_err();
        assert_eq!(error.code, "remote_auth_invalid");
        assert!(!auth.matches(&repaired));

        // The new grant gets its own connection, at its own level.
        let fresh = ConnectionAuth::establish(&store.conn, &store.db_path, &repaired).unwrap();
        assert_eq!(
            fresh
                .authorize_at(
                    &store.conn,
                    RemoteActionClass::MutateGit,
                    false,
                    None,
                    None,
                    now + 2
                )
                .unwrap_err()
                .code,
            "remote_permission_denied"
        );
        // The old credential cannot establish one any more.
        assert_eq!(
            ConnectionAuth::establish(&store.conn, &store.db_path, &proof)
                .unwrap_err()
                .code,
            "remote_auth_invalid"
        );
    }

    #[test]
    fn deleting_a_device_rejects_its_connection_and_keeps_its_read_history() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let now = quiet_minute(&store.conn, &proof.device_id);
        for offset in 0..3 {
            read(&auth, &store.conn, now + offset).unwrap();
        }
        RemoteTrustService::delete_device(
            &store.conn,
            RemoteDeleteDeviceRequest {
                device_id: proof.device_id.clone(),
                reason: None,
            },
        )
        .unwrap();
        assert_eq!(
            read(&auth, &store.conn, now + 4).unwrap_err().code,
            "remote_device_unknown"
        );
        auth.flush().unwrap();
        let rows = aggregated_reads(&store.conn, RemoteActionClass::ReadAgentSession);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].event_count, 3);
        assert_eq!(rows[0].device_id, None);
    }

    #[test]
    fn a_rename_keeps_the_connection_and_the_new_name_is_audited() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let epoch = auth.epoch_changes();
        let now = quiet_minute(&store.conn, &proof.device_id);
        RemoteTrustService::rename_device(
            &store.conn,
            RemoteRenameDeviceRequest {
                device_id: proof.device_id.clone(),
                display_name: "Tablet".to_string(),
            },
        )
        .unwrap();
        assert!(epoch.has_changed().unwrap());
        let context = read(&auth, &store.conn, now).unwrap();
        assert_eq!(context.display_name, "Tablet");
        assert!(auth.rejections().borrow().is_none());
        auth.flush().unwrap();
        assert!(
            aggregated_reads(&store.conn, RemoteActionClass::ReadAgentSession)[0]
                .redacted_summary
                .starts_with("Device 'Tablet' requested")
        );
    }

    #[test]
    fn connections_of_one_device_share_one_row_per_minute_and_drop_flushes() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let first = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let second = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let now = quiet_minute(&store.conn, &proof.device_id);
        for offset in 0..4 {
            read(&first, &store.conn, now + offset).unwrap();
        }
        for offset in 0..6 {
            read(&second, &store.conn, now + 10 + offset).unwrap();
        }
        first.flush().unwrap();
        // The last clone going away writes what is still pending.
        drop(second);
        let rows = aggregated_reads(&store.conn, RemoteActionClass::ReadAgentSession);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].event_count, 10);
        assert_eq!(rows[0].created_at_ms, now + 15);
        assert!(
            rows[0]
                .redacted_summary
                .contains("(10 reads in this minute")
        );
    }

    #[tokio::test]
    async fn only_the_connection_credential_is_answered_from_the_scope() {
        let store = store();
        let proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-a",
        );
        let other = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-b",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &proof).unwrap();
        let forged = RemoteAuthProof {
            device_id: proof.device_id.clone(),
            auth_token: "auth-forged".to_string(),
        };
        assert!(scope_for(&proof).is_none());
        run_scoped(Some(auth), true, async {
            assert!(scope_for(&proof).is_some_and(|scope| scope.read_only));
            assert!(scope_for(&forged).is_none());
            assert!(scope_for(&other).is_none());
            // A proof the scope does not answer for is authenticated in
            // full, and fails on its own merits.
            let error = RemoteTrustService::authorize_request(
                &store.conn,
                forged.clone(),
                RemoteActionClass::ReadProject,
                None,
                None,
            )
            .unwrap_err();
            assert_eq!(error.code, "remote_auth_invalid");
            RemoteTrustService::authorize_request(
                &store.conn,
                other.clone(),
                RemoteActionClass::ReadProject,
                None,
                None,
            )
            .unwrap();
        })
        .await;
        // Without the scope nothing is answered from it.
        assert!(scope_for(&proof).is_none());
        assert!(audits(&store.conn).iter().any(|row| {
            row.action == RemoteAuditAction::PermissionAllowed
                && row.device_id.as_ref() == Some(&other.device_id)
        }));
    }

    #[test]
    fn device_epochs_avoids_offline_allocations_and_reclaims_unused_entries() {
        let has_epoch = |device_id: &DeviceId| {
            device_epochs()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(device_id)
        };

        let store = store();

        // 1. Failed unauthenticated probes with random unknown DeviceIds leave
        //    zero entries in `device_epochs()`.
        for _ in 0..8 {
            let probe = RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "invalid-token".to_string(),
            };
            let error = ConnectionAuth::establish(&store.conn, &store.db_path, &probe).unwrap_err();
            assert_eq!(error.code, "remote_device_unknown");
            assert!(
                !has_epoch(&probe.device_id),
                "failed establish for unknown device leaked a device_epochs entry"
            );
        }

        // Wrong credential and revoked device failures also reclaim immediately.
        let paired = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-epoch-1",
        );
        let wrong_token = RemoteAuthProof {
            device_id: paired.device_id.clone(),
            auth_token: "wrong-secret".to_string(),
        };
        assert_eq!(
            ConnectionAuth::establish(&store.conn, &store.db_path, &wrong_token)
                .unwrap_err()
                .code,
            "remote_auth_invalid"
        );
        assert!(!has_epoch(&paired.device_id));

        RemoteTrustService::revoke_device(
            &store.conn,
            RemoteRevokeDeviceRequest {
                device_id: paired.device_id.clone(),
                reason: None,
            },
        )
        .unwrap();
        // 2. Invalidating an offline device does not allocate a channel.
        assert!(!has_epoch(&paired.device_id));
        let offline_id = DeviceId::new();
        invalidate_device(&offline_id);
        assert!(!has_epoch(&offline_id));

        assert_eq!(
            ConnectionAuth::establish(&store.conn, &store.db_path, &paired)
                .unwrap_err()
                .code,
            "remote_device_revoked"
        );
        assert!(!has_epoch(&paired.device_id));

        // 3. Active connection receives invalidations and reclaims on drop only
        //    when no live receivers remain.
        let active_proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-epoch-2",
        );
        let auth = ConnectionAuth::establish(&store.conn, &store.db_path, &active_proof).unwrap();
        assert!(has_epoch(&active_proof.device_id));
        let mut epoch = auth.epoch_changes();
        assert!(!epoch.has_changed().unwrap());

        invalidate_device(&active_proof.device_id);
        assert!(epoch.has_changed().unwrap());
        let _ = *epoch.borrow_and_update();

        // Dropping `auth` while a cloned receiver is still alive MUST keep the
        // sender so subsequent invalidations still deliver.
        drop(auth);
        assert!(has_epoch(&active_proof.device_id));
        invalidate_device(&active_proof.device_id);
        assert!(epoch.has_changed().unwrap());

        // Dropping the last receiver lets subsequent invalidation reclaim it.
        drop(epoch);
        invalidate_device(&active_proof.device_id);
        assert!(!has_epoch(&active_proof.device_id));

        // Normal drop order (cloned receiver drops before ConnectionAuth)
        // reclaims immediately on ConnectionAuth drop.
        let auth2 = ConnectionAuth::establish(&store.conn, &store.db_path, &active_proof).unwrap();
        let epoch2 = auth2.epoch_changes();
        assert!(has_epoch(&active_proof.device_id));
        drop(epoch2);
        assert!(has_epoch(&active_proof.device_id));
        drop(auth2);
        assert!(!has_epoch(&active_proof.device_id));

        // 4. Idle pruning reclaims orphaned zero-receiver entries once the map
        //    reaches DEVICE_EPOCHS_PRUNE_THRESHOLD without touching live ones.
        let orphan_proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-epoch-3",
        );
        let orphan_auth =
            ConnectionAuth::establish(&store.conn, &store.db_path, &orphan_proof).unwrap();
        let orphan_rx = orphan_auth.epoch_changes();
        drop(orphan_auth);
        drop(orphan_rx);
        assert!(has_epoch(&orphan_proof.device_id));

        let live_proof = pair(
            &store.conn,
            RemoteDevicePermissionLevel::FullControl,
            "key-epoch-4",
        );
        let live_auth =
            ConnectionAuth::establish(&store.conn, &store.db_path, &live_proof).unwrap();

        let mut fillers = Vec::with_capacity(DEVICE_EPOCHS_PRUNE_THRESHOLD);
        for _ in 0..DEVICE_EPOCHS_PRUNE_THRESHOLD {
            let id = DeviceId::new();
            let rx = subscribe_device_epoch(&id);
            fillers.push((id, rx));
        }
        let trigger_id = DeviceId::new();
        let trigger_rx = subscribe_device_epoch(&trigger_id);

        assert!(
            !has_epoch(&orphan_proof.device_id),
            "idle pruning must reclaim zero-receiver entries"
        );
        assert!(
            has_epoch(&live_proof.device_id),
            "idle pruning must never drop a sender with live receivers"
        );

        // Clean up test subscriptions so parallel tests observe a tidy map.
        drop(trigger_rx);
        prune_unused_device_epoch(&trigger_id);
        for (id, rx) in fillers {
            drop(rx);
            prune_unused_device_epoch(&id);
        }
        drop(live_auth);
        assert!(!has_epoch(&live_proof.device_id));
    }
}
