//! Pacing, flow control and priority lanes for what the desktop writes to the
//! Relay (#61, phase 5).
//!
//! The Relay gives a sender no backpressure. A frame it cannot queue for a
//! slow device, or cannot afford under the room's or the address's byte
//! budget, is dropped, and the refusal counts against the desktop's address
//! until it is banned. A dropped encrypted frame also breaks the device's
//! strict frame order, so its session ends. Everything the desktop sends a
//! Relay peer therefore goes through three gates here:
//!
//! - a token bucket built from the limits the Relay advertises at
//!   `/api/info`, shared by every peer that shares those limits;
//! - a per-peer flow window, released by the device's `flow_ack_v1`
//!   acknowledgements, so no more than half the Relay's per-connection queue
//!   is ever unread (a device without acknowledgements gets its own bucket at
//!   half rate instead);
//! - five priority lanes per peer, so control frames and the RPCs a person is
//!   waiting on overtake the live stream, which overtakes background reads,
//!   which overtake background invalidations. Under pressure the two event
//!   lanes collapse into what the device already knows how to recover from,
//!   so nothing is dropped without the device being told.
//!
//! Everything here is plain state over an explicit clock; the Relay writer in
//! `relay.rs` seals frames in the order this module releases them.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::Notify;
use tokio::time::Instant;
use vibex_core::{
    EventId, REMOTE_EVENT_BATCH_MAX_BYTES, REMOTE_EVENT_BATCH_MAX_EVENTS,
    REMOTE_EVENT_BATCH_WINDOW_MS, RemoteControlMessageV2, RemoteDeviceRenamed, RemoteEventBatchV2,
    RemoteEventV2, RemoteJsonMessageV2, RemoteRelayBehindV1, RemoteRpcRequestV2,
    RemoteRuntimeRenamed, RemoteSidebarEventPayload, RequestId, VibexSessionId, unix_timestamp_ms,
};
use vibex_remote::RelayRemoteOutbound;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

/// Sending rate when the Relay advertises no sustained byte limit.
pub(crate) const FALLBACK_RATE_BYTES_PER_SEC: u64 = 256 * KIB;
/// Bucket depth when the Relay advertises no burst limit.
pub(crate) const FALLBACK_BURST_BYTES: u64 = 2 * MIB;
/// The Relay server's default per-connection queue, assumed when `/api/info`
/// cannot be read.
pub(crate) const FALLBACK_MAX_QUEUE_BYTES: u64 = 4 * MIB;
/// Half the Relay's 128-frame outbound queue per connection.
pub(crate) const WINDOW_FRAMES: u32 = 64;
/// How long an acknowledging peer may keep a full window without
/// acknowledging anything before its session is reset.
///
/// A device that reads acknowledges within 250 ms of reading, so a window
/// that stays full this long means the device stopped reading or never will:
/// a frame to it was lost (an older Relay drops without telling the sender,
/// and a lost frame breaks the device's strict counter order), or it went
/// away without the Relay noticing yet. Longer than the gateway's 45 s
/// keepalive timeout, so a device that is merely silent is closed by that
/// first.
pub(crate) const WINDOW_STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the shared bucket holds after a `bandwidth_limit` notice that
/// named no wait, and the bounds on a wait it named. The ceiling is the
/// Relay's own cap on a refused frame's hint.
const DEFAULT_FEEDBACK_HOLD: Duration = Duration::from_secs(1);
const MIN_FEEDBACK_HOLD: Duration = Duration::from_millis(100);
const MAX_FEEDBACK_HOLD: Duration = Duration::from_secs(60);

/// Live events queued for one peer past which the lane collapses: its
/// `agent_session` events into per-session "behind" markers, and its other
/// events and resync notices to what the device needs to recover (see
/// [`PeerPacing::collapse_live`]).
///
/// Must stay above the most timeline items one subscription's replay sends
/// ([`vibex_core::REMOTE_REPLAY_MAX_ITEMS`], 128, from the replay caches), so
/// that a whole replay arriving at once never trips the collapse and is undone
/// into a "behind" marker. The `const` assertion below holds the two apart.
pub(crate) const LIVE_COLLAPSE_FRAMES: usize = 256;
const _: () = assert!(LIVE_COLLAPSE_FRAMES > vibex_core::REMOTE_REPLAY_MAX_ITEMS as usize);
pub(crate) const LIVE_COLLAPSE_BYTES: usize = 2 * MIB as usize;
/// The newest `agent_notification` events a collapse keeps; older ones are
/// dropped, as the gateway drops the notifications its own queue lagged on.
/// The gap in their sequence still tells the device.
pub(crate) const LIVE_KEPT_NOTIFICATIONS: usize = 16;
/// Background invalidations queued for one peer past which they collapse to
/// one per channel.
pub(crate) const BACKGROUND_COLLAPSE_FRAMES: usize = 32;
pub(crate) const BACKGROUND_COLLAPSE_BYTES: usize = 256 * KIB as usize;
/// Bulk frames (background RPC responses and binary streams, which never
/// collapse) a peer may have queued before its bulk outbound stops being
/// read; see [`PeerIntake`].
pub(crate) const PEER_INTAKE_LIMIT_BYTES: usize = 4 * MIB as usize;
/// Requests whose lane is remembered until their response is queued.
const REQUEST_LANES_CAPACITY: usize = 512;
/// Envelope a sealed frame adds around its payload, for estimates.
const SEAL_OVERHEAD_BYTES: usize = 512;

/// The `/api/info.limits` fields the pacer reads. Every field is optional: a
/// Relay before these limits, or a self-hosted one without them, omits them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayAdvertisedLimits {
    #[serde(default)]
    pub sustained_bytes_per_sec_per_room: Option<u64>,
    #[serde(default)]
    pub burst_bytes_per_room: Option<u64>,
    #[serde(default)]
    pub sustained_bytes_per_sec_per_ip: Option<u64>,
    #[serde(default)]
    pub burst_bytes_per_ip: Option<u64>,
    #[serde(default)]
    pub max_queue_bytes_per_connection: Option<u64>,
}

/// What the desktop allows itself on one Relay, derived from its limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RelayPacing {
    /// Shared sending rate: three quarters of the tighter sustained limit.
    pub rate_bytes_per_sec: u64,
    /// Shared bucket depth: half the tightest of the burst limits and the
    /// per-connection queue.
    pub burst_bytes: u64,
    /// Unacknowledged bytes one acknowledging peer may have outstanding:
    /// half the Relay's per-connection queue.
    pub window_bytes: u64,
    /// Unacknowledged frames one acknowledging peer may have outstanding.
    pub window_frames: u32,
}

impl Default for RelayPacing {
    fn default() -> Self {
        Self::from_limits(&RelayAdvertisedLimits::default())
    }
}

impl RelayPacing {
    pub(crate) fn from_limits(limits: &RelayAdvertisedLimits) -> Self {
        let positive = |value: Option<u64>| value.filter(|value| *value > 0);
        let tightest = |values: [Option<u64>; 2]| values.into_iter().flatten().min();
        let queue = positive(limits.max_queue_bytes_per_connection);
        let sustained = tightest([
            positive(limits.sustained_bytes_per_sec_per_room),
            positive(limits.sustained_bytes_per_sec_per_ip),
        ]);
        let rate_bytes_per_sec = sustained
            .map(|sustained| sustained.saturating_mul(3) / 4)
            .unwrap_or(FALLBACK_RATE_BYTES_PER_SEC)
            .max(1);
        let burst_limit = tightest([
            positive(limits.burst_bytes_per_room),
            positive(limits.burst_bytes_per_ip),
        ]);
        let burst_bytes = match burst_limit {
            Some(burst) => burst.min(queue.unwrap_or(u64::MAX)) / 2,
            None => FALLBACK_BURST_BYTES.min(queue.map_or(u64::MAX, |queue| queue / 2)),
        }
        .max(1);
        let window_bytes = (queue.unwrap_or(FALLBACK_MAX_QUEUE_BYTES) / 2).max(1);
        Self {
            rate_bytes_per_sec,
            burst_bytes,
            window_bytes,
            window_frames: WINDOW_FRAMES,
        }
    }
}

/// A token bucket over an explicit clock. Tokens may go negative: a frame
/// larger than the bucket goes out when the bucket is full and leaves a debt
/// the rate pays back before anything else goes (control frames excepted;
/// see [`Lane::Control`]).
#[derive(Debug, Clone)]
pub(crate) struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    refilled_at: Instant,
    /// Nothing waits its turn before this (a Relay `bandwidth_limit`).
    held_until: Option<Instant>,
}

impl TokenBucket {
    pub(crate) fn new(rate_bytes_per_sec: u64, burst_bytes: u64, now: Instant) -> Self {
        let burst = burst_bytes.max(1) as f64;
        Self {
            rate: rate_bytes_per_sec.max(1) as f64,
            burst,
            tokens: burst,
            refilled_at: now,
            held_until: None,
        }
    }

    fn refill(&mut self, now: Instant) {
        if now > self.refilled_at {
            let elapsed = now.duration_since(self.refilled_at).as_secs_f64();
            self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
            self.refilled_at = now;
        }
    }

    pub(crate) fn reconfigure(&mut self, rate_bytes_per_sec: u64, burst_bytes: u64, now: Instant) {
        self.refill(now);
        self.rate = rate_bytes_per_sec.max(1) as f64;
        self.burst = burst_bytes.max(1) as f64;
        self.tokens = self.tokens.min(self.burst);
    }

    /// How long until `bytes` may go (zero when it may go now). A frame
    /// larger than the bucket waits for a full bucket.
    pub(crate) fn wait_for(&mut self, bytes: usize, now: Instant) -> Duration {
        if let Some(until) = self.held_until {
            if now < until {
                return until - now;
            }
            self.held_until = None;
        }
        self.refill(now);
        let needed = (bytes as f64).min(self.burst);
        if self.tokens >= needed {
            return Duration::ZERO;
        }
        // Rounded up so the caller never wakes a hair too early and spins.
        Duration::from_secs_f64((needed - self.tokens) / self.rate) + Duration::from_millis(1)
    }

    /// Spends `bytes`, whether or not they were available.
    pub(crate) fn take(&mut self, bytes: usize, now: Instant) {
        self.refill(now);
        self.tokens -= bytes as f64;
    }

    /// Holds everything that waits its turn until `until`: the Relay
    /// refused a frame at a bandwidth limit, and every connection sharing
    /// this bucket spends from the same room and address budgets.
    pub(crate) fn hold_until(&mut self, until: Instant) {
        self.held_until = Some(self.held_until.map_or(until, |held| held.max(until)));
    }
}

/// How long the shared bucket holds after the Relay refused a frame at a
/// bandwidth limit (`sender_feedback_v1`), from the wait the notice named.
pub(crate) fn feedback_hold(retry_after_ms: Option<u64>) -> Duration {
    retry_after_ms
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_FEEDBACK_HOLD)
        .clamp(MIN_FEEDBACK_HOLD, MAX_FEEDBACK_HOLD)
}

const MAX_SHARED_RELAY_BUCKETS: usize = 64;

fn shared_bucket_in_map(
    buckets: &mut HashMap<String, Arc<Mutex<TokenBucket>>>,
    relay_key: &str,
    pacing: &RelayPacing,
    now: Instant,
) -> Arc<Mutex<TokenBucket>> {
    if !buckets.contains_key(relay_key) && buckets.len() >= MAX_SHARED_RELAY_BUCKETS {
        buckets.retain(|_, existing| Arc::strong_count(existing) > 1);
    }
    let bucket = buckets
        .entry(relay_key.to_string())
        .or_insert_with(|| {
            Arc::new(Mutex::new(TokenBucket::new(
                pacing.rate_bytes_per_sec,
                pacing.burst_bytes,
                now,
            )))
        })
        .clone();
    bucket
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .reconfigure(pacing.rate_bytes_per_sec, pacing.burst_bytes, now);
    bucket
}

/// The bucket shared by every Relay connection in this process that reaches
/// the same Relay: the Relay's room and address limits both count all of
/// them, so a second room on the same Relay must not get a second budget.
pub(crate) fn shared_bucket(
    relay_key: &str,
    pacing: &RelayPacing,
    now: Instant,
) -> Arc<Mutex<TokenBucket>> {
    static BUCKETS: OnceLock<Mutex<HashMap<String, Arc<Mutex<TokenBucket>>>>> = OnceLock::new();
    let buckets = BUCKETS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut buckets = buckets
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    shared_bucket_in_map(&mut buckets, relay_key, pacing, now)
}

/// Where a frame waits, most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Lane {
    /// Pong, close, subscription and attachment answers, acknowledgements.
    /// Small and bounded by what the device asks, so they never wait for
    /// the flow window or a bucket (they are still charged to both): a
    /// `Pong` or `Close` must get out even when bulk traffic left a debt or
    /// filled the window.
    Control = 0,
    /// Responses to requests a person is waiting on (`is_priority`), and the
    /// desktop's own requests to the device.
    Interactive = 1,
    /// Live events for the sessions the device subscribed to, and the resync
    /// notices about them.
    Live = 2,
    /// Responses to background reads, and binary streams.
    Background = 3,
    /// Projection invalidations (sidebar, files, git, settings).
    BackgroundEvents = 4,
}

const LANE_COUNT: usize = 5;
const LANES: [Lane; LANE_COUNT] = [
    Lane::Control,
    Lane::Interactive,
    Lane::Live,
    Lane::Background,
    Lane::BackgroundEvents,
];

impl Lane {
    fn index(self) -> usize {
        self as usize
    }
}

/// Channels whose events only say "re-read this projection": missing several
/// of them is the same as missing one. Mirrors the client's
/// `is_projection_invalidation_channel`.
fn is_invalidation_channel(channel: &str) -> bool {
    matches!(
        channel,
        "file" | "git" | "provider" | "device" | "sidebar" | "scheduled" | "automation"
    )
}

/// Counts what `serde_json` would write, without keeping it.
struct ByteCounter(usize);

impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// What a message is likely to weigh once sealed (base64 of the ciphertext
/// plus the envelope). Used for lane thresholds and intake only; the flow
/// window and the buckets charge the exact sealed size.
///
/// `raw_binary`: the peer advertised `relay_binary_v1`, so binary payloads
/// are sealed as they are instead of base64url-encoded first.
pub(crate) fn estimate_sealed_bytes(message: &RelayRemoteOutbound, raw_binary: bool) -> usize {
    let plain = match message {
        RelayRemoteOutbound::Binary(bytes) if raw_binary => bytes.len(),
        RelayRemoteOutbound::Binary(bytes) => bytes.len().div_ceil(3) * 4,
        RelayRemoteOutbound::Json { message, .. } => {
            let mut counter = ByteCounter(0);
            let _ = serde_json::to_writer(&mut counter, message);
            counter.0
        }
    };
    plain.div_ceil(3) * 4 + SEAL_OVERHEAD_BYTES
}

struct Queued {
    message: RelayRemoteOutbound,
    bytes: usize,
    /// Came through the bulk outbound and is counted in [`PeerIntake`]
    /// until it leaves.
    intake: bool,
    /// When it was queued: a live event waits at most
    /// [`REMOTE_EVENT_BATCH_WINDOW_MS`] from then for the next one.
    queued_at: Instant,
}

impl Queued {
    fn is_event(&self) -> bool {
        matches!(
            self.message.json_message(),
            Some(RemoteJsonMessageV2::Event(_))
        )
    }
}

/// Why a peer cannot send its next frame now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Blocked {
    /// Waiting for the device to acknowledge what it has. An acknowledgement
    /// arrives as an inbound frame, which wakes the writer; if none has by
    /// `stall_at`, the peer is [`Blocked::Stalled`].
    Window { stall_at: Instant },
    /// Rate-limited until then.
    Until(Instant),
    /// The window has been full for [`WINDOW_STALL_TIMEOUT`] with nothing
    /// acknowledged: the session cannot recover and must be reset.
    Stalled,
}

/// How a peer's bulk traffic is throttled when it backs up.
///
/// The gateway sends a Relay session's bulk traffic (background RPC
/// responses and binary streams) on its own channel
/// (`RelayAttachmentTasks::set_bulk_outbound`). The forwarder reads that
/// channel only while the bulk frames waiting in the lanes weigh less than
/// [`PEER_INTAKE_LIMIT_BYTES`], and counts each frame here before it hands it
/// on, so frames in transit to the lanes count too. Past the limit the bulk
/// channel fills and its producers wait (a background RPC keeps its pending
/// slot meanwhile, which bounds how many can wait). The session's other
/// outbound, with interactive responses, events, keepalives and `Close`, is
/// always read, so none of it ever waits behind bulk traffic.
#[derive(Debug, Default)]
pub(crate) struct PeerIntake {
    buffered: AtomicUsize,
    drained: Notify,
}

impl PeerIntake {
    /// Counts a bulk frame on its way to the lanes.
    pub(crate) fn reserve(&self, bytes: usize) {
        self.buffered.fetch_add(bytes, Ordering::AcqRel);
    }

    fn remove(&self, bytes: usize) {
        let mut current = self.buffered.load(Ordering::Acquire);
        loop {
            match self.buffered.compare_exchange_weak(
                current,
                current.saturating_sub(bytes),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
        self.drained.notify_waiters();
    }

    pub(crate) fn buffered(&self) -> usize {
        self.buffered.load(Ordering::Acquire)
    }

    /// Resolves once the peer's queued bulk frames are below the limit.
    pub(crate) async fn admit(&self) {
        loop {
            let drained = self.drained.notified();
            if self.buffered() < PEER_INTAKE_LIMIT_BYTES {
                return;
            }
            drained.await;
        }
    }
}

enum FlowMode {
    /// The device sends `flow_ack_v1`; sends are bounded by the window.
    Acked,
    /// An older device: its own bucket at half the shared rate.
    Legacy { bucket: TokenBucket },
}

/// Counters a test or a log line can read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PeerPacingStats {
    pub live_collapses: u64,
    pub live_events_collapsed: u64,
    pub behind_markers: u64,
    pub background_events_collapsed: u64,
    /// `event_batch` frames sealed for this peer.
    pub event_batches: u64,
}

/// Lanes and flow window for one Relay peer (one encrypted session; a device
/// that reconnects gets a new one, with a new counter space and window).
pub(crate) struct PeerPacing {
    lanes: [VecDeque<Queued>; LANE_COUNT],
    lane_bytes: [usize; LANE_COUNT],
    request_lanes: HashMap<RequestId, Lane>,
    request_order: VecDeque<RequestId>,
    mode: FlowMode,
    in_flight: VecDeque<(u64, u64)>,
    in_flight_bytes: u64,
    window_bytes: u64,
    window_frames: u32,
    /// When the window last moved: the first frame into an empty window,
    /// or an acknowledgement that released something.
    last_progress: Instant,
    intake: Arc<PeerIntake>,
    /// Size past which each event lane collapses next: never below its
    /// threshold, and twice what the last collapse left, so collapsing is
    /// amortised constant work per queued event.
    live_collapse_at: (usize, usize),
    background_collapse_at: (usize, usize),
    last_served: u64,
    stats: PeerPacingStats,
    /// The device opens raw binary plaintexts (`relay_binary_v1`).
    raw_binary: bool,
    /// The device reads `event_batch` frames (`event_batch_v1`).
    event_batch: bool,
}

impl Drop for PeerPacing {
    fn drop(&mut self) {
        // A forwarder still waiting on this peer must not wait forever.
        let buffered = self.intake.buffered();
        self.intake.remove(buffered);
    }
}

impl PeerPacing {
    /// `acknowledges`: the device advertised `flow_ack_v1` in its Relay hello.
    pub(crate) fn new(acknowledges: bool, pacing: &RelayPacing, now: Instant) -> Self {
        let mode = if acknowledges {
            FlowMode::Acked
        } else {
            let rate = (pacing.rate_bytes_per_sec / 2).max(1);
            FlowMode::Legacy {
                bucket: TokenBucket::new(rate, (pacing.burst_bytes / 2).max(1), now),
            }
        };
        Self {
            lanes: Default::default(),
            lane_bytes: [0; LANE_COUNT],
            request_lanes: HashMap::new(),
            request_order: VecDeque::new(),
            mode,
            in_flight: VecDeque::new(),
            in_flight_bytes: 0,
            window_bytes: pacing.window_bytes,
            window_frames: pacing.window_frames,
            last_progress: now,
            intake: Arc::new(PeerIntake::default()),
            live_collapse_at: (LIVE_COLLAPSE_FRAMES, LIVE_COLLAPSE_BYTES),
            background_collapse_at: (BACKGROUND_COLLAPSE_FRAMES, BACKGROUND_COLLAPSE_BYTES),
            last_served: 0,
            stats: PeerPacingStats::default(),
            raw_binary: false,
            event_batch: false,
        }
    }

    /// `raw_binary`: the device advertised `relay_binary_v1`, so its binary
    /// frames are estimated without the base64url step they no longer take.
    pub(crate) fn with_raw_binary(mut self, raw_binary: bool) -> Self {
        self.raw_binary = raw_binary;
        self
    }

    pub(crate) fn raw_binary(&self) -> bool {
        self.raw_binary
    }

    /// `event_batch`: the device's Remote hello advertised `event_batch_v1`,
    /// so the events next to each other in an event lane leave as one
    /// `event_batch` frame (see [`Self::pop_next`] and [`Self::hold_until`]).
    pub(crate) fn set_event_batch(&mut self, event_batch: bool) {
        self.event_batch = event_batch;
    }

    #[cfg(test)]
    pub(crate) fn acknowledges(&self) -> bool {
        matches!(self.mode, FlowMode::Acked)
    }

    pub(crate) fn intake(&self) -> Arc<PeerIntake> {
        self.intake.clone()
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> PeerPacingStats {
        self.stats
    }

    pub(crate) fn last_served(&self) -> u64 {
        self.last_served
    }

    #[cfg(test)]
    pub(crate) fn in_flight(&self) -> (u64, usize) {
        (self.in_flight_bytes, self.in_flight.len())
    }

    /// Remembers which lane the response to `request` belongs in.
    pub(crate) fn note_request(&mut self, request: &RemoteRpcRequestV2) {
        let lane = if request.is_priority() {
            Lane::Interactive
        } else {
            Lane::Background
        };
        if self
            .request_lanes
            .insert(request.request_id.clone(), lane)
            .is_none()
        {
            self.request_order.push_back(request.request_id.clone());
        }
        while self.request_order.len() > REQUEST_LANES_CAPACITY {
            if let Some(oldest) = self.request_order.pop_front() {
                self.request_lanes.remove(&oldest);
            }
        }
    }

    fn classify(&mut self, message: &RelayRemoteOutbound) -> Lane {
        let Some(message) = message.json_message() else {
            return Lane::Background;
        };
        match message {
            RemoteJsonMessageV2::Control(RemoteControlMessageV2::ResyncRequired(_)) => Lane::Live,
            RemoteJsonMessageV2::Control(_) => Lane::Control,
            RemoteJsonMessageV2::RpcResponse(response) => {
                // A response nobody recorded (a synthetic error) is small and
                // answers something the device is waiting on.
                self.answer_lane(&response.request_id, true)
            }
            // Every chunk of an answer goes in the answer's lane; the request
            // is forgotten with the last one.
            RemoteJsonMessageV2::RpcResponseChunk(chunk) => self.answer_lane(
                &chunk.request_id,
                chunk.index.saturating_add(1) >= chunk.count,
            ),
            RemoteJsonMessageV2::Event(event) if is_invalidation_channel(&event.channel) => {
                Lane::BackgroundEvents
            }
            RemoteJsonMessageV2::Event(_) | RemoteJsonMessageV2::EventBatch(_) => Lane::Live,
            RemoteJsonMessageV2::DeviceRpcRequest(_) => Lane::Interactive,
            RemoteJsonMessageV2::RpcRequest(_)
            | RemoteJsonMessageV2::DeviceRpcResponse(_)
            | RemoteJsonMessageV2::DeviceEvent(_)
            | RemoteJsonMessageV2::Unknown => Lane::Background,
        }
    }

    /// The lane of the answer to `request_id`: the one its request was
    /// noted in, else interactive. `last`: no more of the answer follows, so
    /// the request is forgotten.
    fn answer_lane(&mut self, request_id: &RequestId, last: bool) -> Lane {
        let lane = if last {
            let lane = self.request_lanes.remove(request_id);
            if lane.is_some() {
                self.request_order.retain(|id| id != request_id);
            }
            lane
        } else {
            self.request_lanes.get(request_id).copied()
        };
        lane.unwrap_or(Lane::Interactive)
    }

    /// Queues one outbound frame in its lane, collapsing the event lanes when
    /// they back up.
    pub(crate) fn enqueue(&mut self, message: RelayRemoteOutbound) -> Lane {
        let lane = self.classify(&message);
        let bytes = estimate_sealed_bytes(&message, self.raw_binary);
        self.push(lane, message, bytes, false);
        let over = |at: (usize, usize)| {
            self.lanes[lane.index()].len() > at.0 || self.lane_bytes[lane.index()] > at.1
        };
        match lane {
            Lane::Live if over(self.live_collapse_at) => {
                self.collapse_live();
                self.live_collapse_at =
                    self.next_collapse_at(Lane::Live, (LIVE_COLLAPSE_FRAMES, LIVE_COLLAPSE_BYTES));
            }
            Lane::BackgroundEvents if over(self.background_collapse_at) => {
                self.collapse_background();
                self.background_collapse_at = self.next_collapse_at(
                    Lane::BackgroundEvents,
                    (BACKGROUND_COLLAPSE_FRAMES, BACKGROUND_COLLAPSE_BYTES),
                );
            }
            _ => {}
        }
        lane
    }

    /// Queues a frame from the bulk outbound, which the forwarder already
    /// counted in [`PeerIntake`] as `bytes`.
    pub(crate) fn enqueue_bulk(&mut self, message: RelayRemoteOutbound, bytes: usize) {
        self.push(Lane::Background, message, bytes, true);
    }

    fn push(&mut self, lane: Lane, message: RelayRemoteOutbound, bytes: usize, intake: bool) {
        self.lane_bytes[lane.index()] += bytes;
        self.lanes[lane.index()].push_back(Queued {
            message,
            bytes,
            intake,
            queued_at: Instant::now(),
        });
    }

    fn next_collapse_at(&self, lane: Lane, floor: (usize, usize)) -> (usize, usize) {
        (
            floor
                .0
                .max(self.lanes[lane.index()].len().saturating_mul(2)),
            floor.1.max(self.lane_bytes[lane.index()].saturating_mul(2)),
        )
    }

    fn take_lane(&mut self, lane: Lane) -> VecDeque<Queued> {
        let taken = std::mem::take(&mut self.lanes[lane.index()]);
        self.lane_bytes[lane.index()] = 0;
        taken
    }

    /// Collapses the live lane to what the device needs to recover from
    /// everything in it, in one pass:
    ///
    /// - `agent_session` events become one marker per session. The marker
    ///   carries the outer sequence of the last event it replaces, so the
    ///   device's cursor sees the gap and asks for the catch-up it asks for
    ///   on any gap; its payload names the session and the timeline sequence
    ///   to catch up after. A marker from an earlier collapse folds in.
    /// - `ResyncRequired` notices keep the latest per domain.
    /// - `agent_notification` events keep the newest
    ///   [`LIVE_KEPT_NOTIFICATIONS`].
    /// - Any other channel (`runtime`, `terminal`, ...) keeps its latest
    ///   event, without payload when it stands for more than one: a
    ///   payload-less live event is a lag on that domain, which the device
    ///   answers by refetching it.
    ///
    /// If so many sessions were live that their markers alone are a backlog
    /// (over half the threshold), the markers fold into one for the whole
    /// domain (no session named), which the device answers with a full
    /// timeline refetch. What survives keeps its order.
    fn collapse_live(&mut self) {
        let items: Vec<Queued> = self.take_lane(Lane::Live).into();
        let (mut kept, mut skipped, mut markers) = collapse_live_items(items, false);
        if kept.len() > LIVE_COLLAPSE_FRAMES / 2 {
            let (whole, more_skipped, whole_markers) = collapse_live_items(kept, true);
            kept = whole;
            skipped += more_skipped;
            markers = whole_markers;
        }
        self.restore_lane(Lane::Live, kept.into());
        self.stats.live_collapses += 1;
        self.stats.live_events_collapsed += skipped;
        self.stats.behind_markers += markers;
        if skipped > 0 {
            tracing::info!(
                skipped,
                markers,
                "relay pacer collapsed live events for a slow peer"
            );
        }
    }

    /// Collapses the background-event lane, in one pass: each run of events
    /// on one invalidation channel keeps its latest, without its payload
    /// when it stands for more than one (a payload-less invalidation means
    /// "re-read all of it"). A `sidebar` run keeps the latest catalogue
    /// revision with `overflow` set, which tells a client that reads deltas
    /// to read from the revision it holds.
    ///
    /// A `device` event that renames the runtime or a device carries the new
    /// name the client applies without a refetch, so it is never folded:
    /// it ends the `device` run before it and is kept with its payload, and
    /// the run before it keeps its own latest event, so no gap (which the
    /// client would answer by refetching, and by dropping that frame) lands
    /// on a rename. Only if the lane is still a backlog after that (over
    /// half the threshold) is everything folded, renames included, into one
    /// payload-less event per channel; the device then refetches the
    /// projection.
    fn collapse_background(&mut self) {
        let items: Vec<Queued> = self.take_lane(Lane::BackgroundEvents).into();
        let before = items.len();
        let mut kept = collapse_background_items(items, true);
        if kept.len() > BACKGROUND_COLLAPSE_FRAMES / 2 {
            kept = collapse_background_items(kept, false);
        }
        self.stats.background_events_collapsed += before.saturating_sub(kept.len()) as u64;
        self.restore_lane(Lane::BackgroundEvents, kept.into());
    }

    fn restore_lane(&mut self, lane: Lane, items: VecDeque<Queued>) {
        for mut queued in items {
            if queued.bytes == 0 {
                queued.bytes = estimate_sealed_bytes(&queued.message, self.raw_binary);
            }
            self.lane_bytes[lane.index()] += queued.bytes;
            self.lanes[lane.index()].push_back(queued);
        }
    }

    #[cfg(test)]
    pub(crate) fn has_work(&self) -> bool {
        self.lanes.iter().any(|lane| !lane.is_empty())
    }

    /// The lane the next frame comes from, and what it is estimated to
    /// weigh once sealed. Frames are sealed only when they are sent, so the
    /// Relay frame counters always go out in order; the gates are checked
    /// against this estimate and charged the exact size afterwards.
    ///
    /// For a device that reads `event_batch` frames, an event at the head of
    /// an event lane stands for the batch it leaves in: the events next to
    /// it, up to [`REMOTE_EVENT_BATCH_MAX_EVENTS`] and
    /// [`REMOTE_EVENT_BATCH_MAX_BYTES`] of their estimated size.
    pub(crate) fn peek_next(&self) -> Option<(Lane, usize)> {
        let lane = self.next_lane()?;
        let (_, bytes) = self.next_run(lane)?;
        Some((lane, bytes))
    }

    /// The most urgent lane with something in it.
    fn next_lane(&self) -> Option<Lane> {
        LANES
            .into_iter()
            .find(|lane| !self.lanes[lane.index()].is_empty())
    }

    /// How many frames leave together from the head of `lane`, and their
    /// estimated size: one, unless the device reads `event_batch` frames and
    /// the head is a live event, when it is the run of events behind it that
    /// fits in one batch. A batch never reaches past anything that is not
    /// an event, so nothing is reordered.
    fn next_run(&self, lane: Lane) -> Option<(usize, usize)> {
        let queue = &self.lanes[lane.index()];
        let head = queue.front()?;
        if !self.event_batch
            || !matches!(lane, Lane::Live | Lane::BackgroundEvents)
            || !head.is_event()
        {
            return Some((1, head.bytes));
        }
        let mut count = 1;
        let mut bytes = head.bytes;
        for queued in queue.iter().skip(1) {
            if count >= REMOTE_EVENT_BATCH_MAX_EVENTS
                || !queued.is_event()
                || bytes.saturating_add(queued.bytes) > REMOTE_EVENT_BATCH_MAX_BYTES
            {
                break;
            }
            count += 1;
            bytes += queued.bytes;
        }
        Some((count, bytes))
    }

    /// Until when the next frame waits for company, if it does: a live event
    /// for a device that reads `event_batch` frames, whose batch is not
    /// full yet, waits up to [`REMOTE_EVENT_BATCH_WINDOW_MS`] from when it
    /// was queued for the events that may follow it. Only the event lanes
    /// wait, and only when nothing more urgent is queued for this peer:
    /// control frames and interactive answers never wait for a batch, and a
    /// background answer behind it waits at most that long.
    pub(crate) fn hold_until(&self, now: Instant) -> Option<Instant> {
        if !self.event_batch {
            return None;
        }
        let lane = self.next_lane()?;
        let head = self.lanes[lane.index()].front()?;
        if !matches!(lane, Lane::Live | Lane::BackgroundEvents) || !head.is_event() {
            return None;
        }
        let (count, bytes) = self.next_run(lane)?;
        let full = count >= REMOTE_EVENT_BATCH_MAX_EVENTS
            || count < self.lanes[lane.index()].len()
            || bytes >= REMOTE_EVENT_BATCH_MAX_BYTES;
        let at = head.queued_at + Duration::from_millis(REMOTE_EVENT_BATCH_WINDOW_MS);
        (!full && now < at).then_some(at)
    }

    /// Takes the next frame to seal, most urgent lane first: the run
    /// [`Self::peek_next`] weighed, which for several events is one
    /// `event_batch` frame. A batch is compressible only if every event in
    /// it is.
    pub(crate) fn pop_next(&mut self) -> Option<(Lane, RelayRemoteOutbound)> {
        let lane = self.next_lane()?;
        let (count, _) = self.next_run(lane)?;
        let mut taken = Vec::with_capacity(count);
        for _ in 0..count {
            let queued = self.lanes[lane.index()].pop_front()?;
            self.lane_bytes[lane.index()] =
                self.lane_bytes[lane.index()].saturating_sub(queued.bytes);
            if queued.intake {
                self.intake.remove(queued.bytes);
            }
            taken.push(queued.message);
        }
        if taken.len() == 1 {
            return taken.pop().map(|message| (lane, message));
        }
        let compressible = taken.iter().all(RelayRemoteOutbound::is_compressible);
        let events = taken
            .into_iter()
            .filter_map(|message| match message {
                RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::Event(event),
                    ..
                } => Some(event),
                _ => None,
            })
            .collect();
        self.stats.event_batches += 1;
        Some((
            lane,
            RelayRemoteOutbound::Json {
                message: RemoteJsonMessageV2::EventBatch(RemoteEventBatchV2 { events }),
                compressible,
            },
        ))
    }

    /// Whether the next frame, from `lane` and of `bytes`, may go now. A
    /// frame larger than the whole window goes alone; a control frame always
    /// goes.
    pub(crate) fn fits(&mut self, lane: Lane, bytes: usize, now: Instant) -> Result<(), Blocked> {
        if lane == Lane::Control {
            return Ok(());
        }
        match &mut self.mode {
            FlowMode::Acked => {
                let room = self.in_flight.len() < self.window_frames as usize
                    && self.in_flight_bytes.saturating_add(bytes as u64) <= self.window_bytes;
                if self.in_flight.is_empty() || room {
                    return Ok(());
                }
                let stall_at = self.last_progress + WINDOW_STALL_TIMEOUT;
                if now >= stall_at {
                    Err(Blocked::Stalled)
                } else {
                    Err(Blocked::Window { stall_at })
                }
            }
            FlowMode::Legacy { bucket } => {
                let wait = bucket.wait_for(bytes, now);
                if wait.is_zero() {
                    Ok(())
                } else {
                    Err(Blocked::Until(now + wait))
                }
            }
        }
    }

    /// Records a frame handed to the socket.
    pub(crate) fn on_sent(
        &mut self,
        counter: Option<u64>,
        bytes: usize,
        now: Instant,
        served: u64,
    ) {
        self.last_served = served;
        match &mut self.mode {
            FlowMode::Acked => {
                // Plaintext frames ride the Relay's control queue, which the
                // window does not cover.
                if let Some(counter) = counter {
                    if self.in_flight.is_empty() {
                        self.last_progress = now;
                    }
                    self.in_flight.push_back((counter, bytes as u64));
                    self.in_flight_bytes += bytes as u64;
                }
            }
            FlowMode::Legacy { bucket } => bucket.take(bytes, now),
        }
    }

    /// Releases every frame up to `counter`.
    pub(crate) fn on_ack(&mut self, counter: u64, now: Instant) {
        let mut released = 0_u64;
        while let Some(&(sent, bytes)) = self.in_flight.front() {
            if sent > counter {
                break;
            }
            self.in_flight.pop_front();
            released += bytes;
        }
        if released > 0 {
            self.in_flight_bytes = self.in_flight_bytes.saturating_sub(released);
            self.last_progress = now;
        }
    }
}

/// Whether `event` renames the runtime or a device: the payloads a client
/// applies from the `device` channel (as `vibex-remote-client` decodes them).
fn is_rename(event: &RemoteEventV2) -> bool {
    event.channel == "device"
        && event.payload.as_ref().is_some_and(|payload| {
            serde_json::from_value::<RemoteRuntimeRenamed>(payload.clone()).is_ok()
                || serde_json::from_value::<RemoteDeviceRenamed>(payload.clone()).is_ok()
        })
}

/// One pass of [`PeerPacing::collapse_background`] over `items`, in linear
/// time. `keep_renames`: a `device` rename ends its channel's run and is
/// kept as it is.
fn collapse_background_items(items: Vec<Queued>, keep_renames: bool) -> Vec<Queued> {
    struct Run {
        position: usize,
        queued: Queued,
        count: usize,
        sidebar: Option<RemoteSidebarEventPayload>,
    }
    fn finish(run: Run) -> (usize, Queued) {
        let mut queued = run.queued;
        if run.count > 1
            && let RelayRemoteOutbound::Json {
                message: RemoteJsonMessageV2::Event(event),
                ..
            } = &mut queued.message
        {
            event.payload = run.sidebar.map(|payload| {
                serde_json::to_value(RemoteSidebarEventPayload {
                    changed_session_ids: Vec::new(),
                    removed_session_ids: Vec::new(),
                    overflow: true,
                    ..payload
                })
                .unwrap_or_default()
            });
            queued.bytes = 0;
        }
        (run.position, queued)
    }
    let mut kept: Vec<(usize, Queued)> = Vec::new();
    let mut runs: HashMap<String, Run> = HashMap::new();
    for (position, queued) in items.into_iter().enumerate() {
        let Some(RemoteJsonMessageV2::Event(event)) = queued.message.json_message() else {
            kept.push((position, queued));
            continue;
        };
        if keep_renames && is_rename(event) {
            if let Some(run) = runs.remove(&event.channel) {
                kept.push(finish(run));
            }
            kept.push((position, queued));
            continue;
        }
        let sidebar = (event.channel == "sidebar")
            .then(|| {
                event.payload.as_ref().and_then(|payload| {
                    serde_json::from_value::<RemoteSidebarEventPayload>(payload.clone()).ok()
                })
            })
            .flatten();
        match runs.get_mut(&event.channel) {
            Some(run) => {
                if let Some(payload) = sidebar
                    && run
                        .sidebar
                        .as_ref()
                        .is_none_or(|held| payload.revision >= held.revision)
                {
                    run.sidebar = Some(payload);
                }
                run.position = position;
                run.count += 1;
                run.queued = queued;
            }
            None => {
                let channel = event.channel.clone();
                runs.insert(
                    channel,
                    Run {
                        position,
                        queued,
                        count: 1,
                        sidebar,
                    },
                );
            }
        }
    }
    kept.extend(runs.into_values().map(finish));
    // Each survivor sits where the last event it stands for sat, so every
    // channel's sequences stay ascending.
    kept.sort_unstable_by_key(|(position, _)| *position);
    kept.into_iter().map(|(_, queued)| queued).collect()
}

/// One pass of [`PeerPacing::collapse_live`] over `items`, in linear time.
/// `whole_domain`: every `agent_session` event folds into one marker that
/// names no session. Returns what is kept, in order, the timeline events it
/// replaced (markers folding in do not count again), and the markers made.
fn collapse_live_items(items: Vec<Queued>, whole_domain: bool) -> (Vec<Queued>, u64, u64) {
    struct Behind {
        position: usize,
        generation: u64,
        last_outer_sequence: u64,
        after_sequence: Option<u64>,
        skipped: u64,
    }
    struct Latest {
        position: usize,
        queued: Queued,
        count: usize,
    }
    let mut kept: Vec<(usize, Queued)> = Vec::new();
    let mut behind: HashMap<Option<VibexSessionId>, Behind> = HashMap::new();
    let mut resyncs: HashMap<String, (usize, Queued)> = HashMap::new();
    let mut channels: HashMap<String, Latest> = HashMap::new();
    let mut notifications: VecDeque<(usize, Queued)> = VecDeque::new();
    let mut skipped_total = 0_u64;
    for (position, queued) in items.into_iter().enumerate() {
        let event = match queued.message.json_message() {
            Some(RemoteJsonMessageV2::Event(event)) => event,
            Some(RemoteJsonMessageV2::Control(RemoteControlMessageV2::ResyncRequired(resync))) => {
                resyncs.insert(resync.domain.clone(), (position, queued));
                continue;
            }
            _ => {
                kept.push((position, queued));
                continue;
            }
        };
        match event.channel.as_str() {
            "agent_session" => {}
            "agent_notification" => {
                notifications.push_back((position, queued));
                if notifications.len() > LIVE_KEPT_NOTIFICATIONS {
                    notifications.pop_front();
                }
                continue;
            }
            _ => {
                match channels.get_mut(&event.channel) {
                    Some(latest) => {
                        latest.position = position;
                        latest.count += 1;
                        latest.queued = queued;
                    }
                    None => {
                        channels.insert(
                            event.channel.clone(),
                            Latest {
                                position,
                                queued,
                                count: 1,
                            },
                        );
                    }
                }
                continue;
            }
        }
        let (session_id, after_sequence, skipped) =
            match RemoteRelayBehindV1::from_payload(event.payload.as_ref()) {
                Some(marker) => (
                    marker.session_id,
                    marker.after_sequence,
                    marker.skipped_events,
                ),
                None => {
                    skipped_total += 1;
                    match timeline_position(event) {
                        Some((session_id, sequence)) => {
                            (Some(session_id), Some(sequence.saturating_sub(1)), 1)
                        }
                        None => (None, None, 1),
                    }
                }
            };
        let (session_id, after_sequence) = if whole_domain {
            (None, None)
        } else {
            (session_id, after_sequence)
        };
        let entry = behind.entry(session_id).or_insert(Behind {
            position,
            generation: event.generation,
            last_outer_sequence: event.sequence,
            after_sequence,
            skipped: 0,
        });
        entry.position = position;
        entry.generation = event.generation;
        entry.last_outer_sequence = entry.last_outer_sequence.max(event.sequence);
        entry.skipped += skipped;
    }
    let markers = behind.len() as u64;
    for (session_id, entry) in behind {
        let payload = RemoteRelayBehindV1 {
            session_id,
            after_sequence: entry.after_sequence,
            skipped_events: entry.skipped,
        }
        .to_payload();
        kept.push((
            entry.position,
            Queued {
                message: RelayRemoteOutbound::compressible(RemoteJsonMessageV2::Event(
                    RemoteEventV2 {
                        event_id: EventId::new(),
                        channel: "agent_session".to_string(),
                        generation: entry.generation,
                        sequence: entry.last_outer_sequence,
                        correlation_id: None,
                        payload: Some(payload),
                        emitted_at_ms: unix_timestamp_ms(),
                    },
                )),
                bytes: 0,
                intake: false,
                queued_at: Instant::now(),
            },
        ));
    }
    kept.extend(resyncs.into_values());
    kept.extend(notifications);
    for latest in channels.into_values() {
        let mut queued = latest.queued;
        if latest.count > 1
            && let RelayRemoteOutbound::Json {
                message: RemoteJsonMessageV2::Event(event),
                ..
            } = &mut queued.message
        {
            event.payload = None;
            queued.bytes = 0;
        }
        kept.push((latest.position, queued));
    }
    // Each survivor sits where the last item it stands for sat, so every
    // channel's sequences stay ascending.
    kept.sort_unstable_by_key(|(position, _)| *position);
    (
        kept.into_iter().map(|(_, queued)| queued).collect(),
        skipped_total,
        markers,
    )
}

/// The session and timeline sequence an `agent_session` event carries.
fn timeline_position(event: &RemoteEventV2) -> Option<(VibexSessionId, u64)> {
    let payload = event.payload.as_ref()?;
    let session_id = payload
        .get("sessionId")
        .and_then(|value| serde_json::from_value::<VibexSessionId>(value.clone()).ok())?;
    let sequence = payload
        .get("sequence")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    Some((session_id, sequence))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        RemoteFlowAckTracker, RemoteOperationKind, RemotePing, RemoteResyncRequired,
        RemoteRpcResponseV2, RemoteRpcResultMetadata, RemoteTimeoutClass,
    };

    fn official_limits() -> RelayAdvertisedLimits {
        RelayAdvertisedLimits {
            sustained_bytes_per_sec_per_room: Some(512 * KIB),
            burst_bytes_per_room: Some(32 * MIB),
            sustained_bytes_per_sec_per_ip: Some(768 * KIB),
            burst_bytes_per_ip: Some(48 * MIB),
            max_queue_bytes_per_connection: Some(6 * MIB),
        }
    }

    #[test]
    fn pacing_comes_from_the_relay_limits_with_conservative_fallbacks() {
        let official = RelayPacing::from_limits(&official_limits());
        assert_eq!(official.rate_bytes_per_sec, 384 * KIB);
        assert_eq!(official.burst_bytes, 3 * MIB);
        assert_eq!(official.window_bytes, 3 * MIB);
        assert_eq!(official.window_frames, 64);

        // The tighter of room and address wins, whichever it is.
        let ip_tighter = RelayPacing::from_limits(&RelayAdvertisedLimits {
            sustained_bytes_per_sec_per_ip: Some(200 * KIB),
            burst_bytes_per_ip: Some(MIB),
            ..official_limits()
        });
        assert_eq!(ip_tighter.rate_bytes_per_sec, 150 * KIB);
        assert_eq!(ip_tighter.burst_bytes, MIB / 2);

        // Nothing advertised (an older Relay, or /api/info unreachable).
        let nothing = RelayPacing::from_limits(&RelayAdvertisedLimits::default());
        assert_eq!(nothing.rate_bytes_per_sec, FALLBACK_RATE_BYTES_PER_SEC);
        assert_eq!(nothing.burst_bytes, FALLBACK_BURST_BYTES);
        assert_eq!(nothing.window_bytes, FALLBACK_MAX_QUEUE_BYTES / 2);
        assert_eq!(RelayPacing::default(), nothing);

        // A self-hosted Relay with only its queue limit: the fallback rate,
        // and a burst never deeper than half that queue.
        let queue_only = RelayPacing::from_limits(&RelayAdvertisedLimits {
            max_queue_bytes_per_connection: Some(MIB),
            ..RelayAdvertisedLimits::default()
        });
        assert_eq!(queue_only.rate_bytes_per_sec, 256 * KIB);
        assert_eq!(queue_only.burst_bytes, MIB / 2);
        assert_eq!(queue_only.window_bytes, MIB / 2);

        // Zeros mean "not configured", never "send nothing".
        let zeros = RelayPacing::from_limits(&RelayAdvertisedLimits {
            sustained_bytes_per_sec_per_room: Some(0),
            burst_bytes_per_room: Some(0),
            sustained_bytes_per_sec_per_ip: Some(0),
            burst_bytes_per_ip: Some(0),
            max_queue_bytes_per_connection: Some(0),
        });
        assert_eq!(zeros, nothing);

        let parsed: RelayAdvertisedLimits = serde_json::from_value(serde_json::json!({
            "maxQueueBytesPerConnection": 6 * MIB,
            "sustainedBytesPerSecPerRoom": 512 * KIB,
            "burstBytesPerRoom": 32 * MIB,
            "sustainedBytesPerSecPerIp": 768 * KIB,
            "burstBytesPerIp": 48 * MIB,
            "maxWebsocketFrameBytes": 3 * MIB,
        }))
        .unwrap();
        assert_eq!(parsed, official_limits());
    }

    #[test]
    fn bucket_holds_the_rate_and_lets_an_oversized_frame_go_alone() {
        let start = Instant::now();
        let mut bucket = TokenBucket::new(100 * KIB, 200 * KIB, start);
        assert_eq!(bucket.wait_for(150 * KIB as usize, start), Duration::ZERO);
        bucket.take(150 * KIB as usize, start);
        let wait = bucket.wait_for(100 * KIB as usize, start);
        assert!(
            wait >= Duration::from_millis(500) && wait <= Duration::from_millis(510),
            "{wait:?}"
        );
        // A frame larger than the bucket waits for a full bucket, then goes
        // and leaves a debt.
        let later = start + Duration::from_secs(10);
        assert_eq!(bucket.wait_for(MIB as usize, later), Duration::ZERO);
        bucket.take(MIB as usize, later);
        let wait = bucket.wait_for(1, later);
        assert!(wait >= Duration::from_secs(8), "{wait:?}");
    }

    fn binary(bytes: usize) -> RelayRemoteOutbound {
        RelayRemoteOutbound::Binary(vec![7; bytes])
    }

    fn acked_peer(window_bytes: u64) -> PeerPacing {
        PeerPacing::new(
            true,
            &RelayPacing {
                rate_bytes_per_sec: 100 * MIB,
                burst_bytes: 100 * MIB,
                window_bytes,
                window_frames: 64,
            },
            Instant::now(),
        )
    }

    fn window(now: Instant) -> Result<(), Blocked> {
        Err(Blocked::Window {
            stall_at: now + WINDOW_STALL_TIMEOUT,
        })
    }

    #[test]
    fn window_blocks_at_its_byte_and_frame_limits_and_resumes_on_ack() {
        let now = Instant::now();
        let mut peer = acked_peer(100 * KIB);
        assert!(peer.acknowledges());
        let lane = Lane::Background;
        // Bytes: 3 × 40 KiB does not fit a 100 KiB window.
        peer.on_sent(Some(1), 40 * KIB as usize, now, 1);
        assert_eq!(peer.fits(lane, 40 * KIB as usize, now), Ok(()));
        peer.on_sent(Some(2), 40 * KIB as usize, now, 2);
        assert_eq!(peer.fits(lane, 40 * KIB as usize, now), window(now));
        assert_eq!(
            peer.fits(lane, 10 * KIB as usize, now),
            Ok(()),
            "room for less"
        );
        peer.on_ack(1, now);
        assert_eq!(peer.in_flight(), (40 * KIB, 1));
        assert_eq!(peer.fits(lane, 40 * KIB as usize, now), Ok(()));
        peer.on_ack(2, now);

        // A frame larger than the whole window goes alone.
        assert_eq!(peer.fits(lane, MIB as usize, now), Ok(()));

        // Frames: 64 tiny frames fill the frame window.
        let mut peer = acked_peer(100 * MIB);
        for counter in 1..=64 {
            assert_eq!(peer.fits(lane, 100, now), Ok(()));
            peer.on_sent(Some(counter), 100, now, counter);
        }
        assert_eq!(peer.fits(lane, 100, now), window(now));
        peer.on_ack(32, now);
        assert_eq!(peer.in_flight(), (32 * 100, 32));
        assert_eq!(peer.fits(lane, 100, now), Ok(()));
        // A stale or repeated acknowledgement releases nothing more.
        peer.on_ack(10, now);
        assert_eq!(peer.in_flight(), (32 * 100, 32));
        // Plaintext frames are outside the window.
        peer.on_sent(None, 100, now, 65);
        assert_eq!(peer.in_flight(), (32 * 100, 32));
    }

    /// Control frames never wait: not for a full window, not for a debt in
    /// either bucket. They are still charged, so the window and the buckets
    /// account for them.
    #[test]
    fn control_frames_never_wait_for_the_window_or_a_bucket() {
        let now = Instant::now();
        let mut peer = acked_peer(100 * KIB);
        peer.on_sent(Some(1), 200 * KIB as usize, now, 1);
        assert_eq!(peer.fits(Lane::Interactive, 100, now), window(now));
        assert_eq!(peer.fits(Lane::Control, 100, now), Ok(()));
        peer.on_sent(Some(2), 100, now, 2);
        assert_eq!(peer.in_flight(), (200 * KIB + 100, 2));

        let mut legacy = PeerPacing::new(false, &RelayPacing::default(), now);
        legacy.on_sent(Some(1), 16 * MIB as usize, now, 1);
        assert!(matches!(
            legacy.fits(Lane::Interactive, 100, now),
            Err(Blocked::Until(_))
        ));
        assert_eq!(legacy.fits(Lane::Control, 100, now), Ok(()));
    }

    /// A window that stays full with nothing acknowledged (a frame to the
    /// device was lost, so it will never acknowledge past it) ends in
    /// `Stalled`, which resets the session, never in a wait without end.
    /// Any acknowledgement that releases something restarts the clock.
    #[test]
    fn a_window_full_with_nothing_acknowledged_stalls() {
        let start = Instant::now();
        let mut peer = acked_peer(100 * KIB);
        let lane = Lane::Live;
        peer.on_sent(Some(1), 60 * KIB as usize, start, 1);
        peer.on_sent(Some(2), 60 * KIB as usize, start, 2);
        let later = start + Duration::from_secs(30);
        assert_eq!(peer.fits(lane, 10, later), window(start));
        peer.on_ack(1, later);
        peer.on_sent(Some(3), 60 * KIB as usize, later, 3);
        assert_eq!(peer.fits(lane, 10, later), window(later));
        let stalled = later + WINDOW_STALL_TIMEOUT;
        assert_eq!(peer.fits(lane, 10, stalled), Err(Blocked::Stalled));
        // Control still goes, so a `Close` can.
        assert_eq!(peer.fits(Lane::Control, 10, stalled), Ok(()));
    }

    #[test]
    fn a_bandwidth_notice_holds_the_shared_bucket() {
        let now = Instant::now();
        let mut bucket = TokenBucket::new(100 * KIB, 200 * KIB, now);
        assert_eq!(bucket.wait_for(1, now), Duration::ZERO);
        bucket.hold_until(now + feedback_hold(Some(1_500)));
        assert_eq!(bucket.wait_for(1, now), Duration::from_millis(1_500));
        // A shorter hold never shortens a longer one.
        bucket.hold_until(now + feedback_hold(None));
        assert_eq!(
            bucket.wait_for(1, now + Duration::from_millis(500)),
            Duration::from_millis(1_000)
        );
        assert_eq!(
            bucket.wait_for(1, now + Duration::from_millis(1_500)),
            Duration::ZERO
        );
        // The Relay's hint is clamped: never shorter than 100 ms, never
        // longer than the Relay's own 60 s cap.
        assert_eq!(feedback_hold(Some(0)), Duration::from_millis(100));
        assert_eq!(feedback_hold(Some(600_000)), Duration::from_secs(60));
        assert_eq!(feedback_hold(None), Duration::from_secs(1));
    }

    #[test]
    fn a_peer_without_acknowledgements_runs_at_half_rate() {
        let start = Instant::now();
        let pacing = RelayPacing {
            rate_bytes_per_sec: 400 * KIB,
            burst_bytes: 200 * KIB,
            window_bytes: MIB,
            window_frames: 64,
        };
        let mut peer = PeerPacing::new(false, &pacing, start);
        assert!(!peer.acknowledges());
        // No window: frame count never blocks a legacy peer.
        // Send 16 KiB frames as fast as the peer allows for 10 s.
        let frame = 16 * KIB as usize;
        let mut now = start;
        let mut sent = 0_usize;
        let end = start + Duration::from_secs(10);
        while now < end {
            match peer.fits(Lane::Background, frame, now) {
                Ok(()) => {
                    peer.on_sent(Some(sent as u64 + 1), frame, now, 0);
                    sent += frame;
                }
                Err(Blocked::Until(until)) => now = until,
                Err(other) => panic!("a legacy peer has no window: {other:?}"),
            }
        }
        // Half of 400 KiB/s for 10 s, plus the half-size initial burst.
        let expected = 200 * KIB as usize * 10 + 100 * KIB as usize;
        assert!(
            sent <= expected + frame && sent + 3 * frame >= expected,
            "sent {sent} bytes, expected about {expected}"
        );
    }

    fn event(
        channel: &str,
        sequence: u64,
        payload: Option<serde_json::Value>,
    ) -> RelayRemoteOutbound {
        RelayRemoteOutbound::compressible(RemoteJsonMessageV2::Event(RemoteEventV2 {
            event_id: EventId::new(),
            channel: channel.to_string(),
            generation: 3,
            sequence,
            correlation_id: None,
            payload,
            emitted_at_ms: 0,
        }))
    }

    fn timeline(
        session: &VibexSessionId,
        outer: u64,
        timeline_sequence: u64,
    ) -> RelayRemoteOutbound {
        event(
            "agent_session",
            outer,
            Some(serde_json::json!({
                "sessionId": session,
                "sequence": timeline_sequence,
                "item": { "text": "x".repeat(64) },
            })),
        )
    }

    fn response(request: &RemoteRpcRequestV2) -> RelayRemoteOutbound {
        RelayRemoteOutbound::compressible(RemoteJsonMessageV2::RpcResponse(RemoteRpcResponseV2 {
            request_id: request.request_id.clone(),
            correlation_id: None,
            payload: None,
            error: None,
            metadata: RemoteRpcResultMetadata::default(),
            completed_at_ms: 0,
        }))
    }

    fn drain(peer: &mut PeerPacing) -> Vec<(Lane, RelayRemoteOutbound)> {
        std::iter::from_fn(|| peer.pop_next()).collect()
    }

    #[test]
    fn lanes_release_control_then_interactive_then_live_then_background() {
        let mut peer = acked_peer(MIB);
        let interactive = RemoteRpcRequestV2 {
            timeout_class: RemoteTimeoutClass::Interactive,
            ..RemoteRpcRequestV2::new(RemoteOperationKind::AgentSession, None)
        };
        let background = RemoteRpcRequestV2::new(
            RemoteOperationKind::WorkspaceFile,
            Some(serde_json::json!({ "type": "search_files", "data": {} })),
        );
        peer.note_request(&interactive);
        peer.note_request(&background);
        let session = VibexSessionId::new();
        // Queued least urgent first.
        assert_eq!(
            peer.enqueue(event("sidebar", 1, None)),
            Lane::BackgroundEvents
        );
        assert_eq!(peer.enqueue(response(&background)), Lane::Background);
        assert_eq!(peer.enqueue(binary(10)), Lane::Background);
        assert_eq!(peer.enqueue(timeline(&session, 1, 10)), Lane::Live);
        assert_eq!(
            peer.enqueue(event("agent_notification", 1, None)),
            Lane::Live
        );
        assert_eq!(peer.enqueue(response(&interactive)), Lane::Interactive);
        assert_eq!(
            peer.enqueue(RelayRemoteOutbound::compressible(
                RemoteJsonMessageV2::Control(RemoteControlMessageV2::Pong(RemotePing {
                    nonce: 1,
                    sent_at_ms: 0
                }))
            )),
            Lane::Control
        );
        let order: Vec<Lane> = drain(&mut peer).into_iter().map(|(lane, _)| lane).collect();
        assert_eq!(
            order,
            vec![
                Lane::Control,
                Lane::Interactive,
                Lane::Live,
                Lane::Live,
                Lane::Background,
                Lane::Background,
                Lane::BackgroundEvents,
            ]
        );
        // Within a lane, order is kept: the timeline event before the
        // notification queued after it.
        assert!(!peer.has_work());
        assert_eq!(
            peer.intake().buffered(),
            0,
            "intake is released as frames leave"
        );
    }

    #[test]
    fn background_invalidations_collapse_to_one_per_channel() {
        let mut peer = acked_peer(MIB);
        let mut sequence = 0;
        for revision in 1..=40_u64 {
            sequence += 1;
            peer.enqueue(event(
                "sidebar",
                sequence,
                Some(
                    serde_json::to_value(RemoteSidebarEventPayload {
                        catalog_epoch: 9,
                        revision,
                        changed_session_ids: vec![VibexSessionId::new()],
                        removed_session_ids: Vec::new(),
                        overflow: false,
                    })
                    .unwrap(),
                ),
            ));
            if revision % 4 == 0 {
                peer.enqueue(event("git", revision / 4, None));
            }
        }
        let queued = drain(&mut peer);
        assert!(
            queued.len() < 40,
            "the lane collapsed: {} left",
            queued.len()
        );
        assert!(peer.stats().background_events_collapsed > 0);
        let sidebar: Vec<RemoteEventV2> = queued
            .into_iter()
            .filter_map(|(lane, message)| {
                assert_eq!(lane, Lane::BackgroundEvents);
                match message {
                    RelayRemoteOutbound::Json {
                        message: RemoteJsonMessageV2::Event(event),
                        ..
                    } if event.channel == "sidebar" => Some(event),
                    _ => None,
                }
            })
            .collect();
        // The collapse kept exactly one sidebar invalidation at that point,
        // saying "dirty from the revision you hold", not which ids changed.
        let collapsed = sidebar
            .iter()
            .find(|event| {
                event
                    .payload
                    .as_ref()
                    .and_then(|payload| {
                        serde_json::from_value::<RemoteSidebarEventPayload>(payload.clone()).ok()
                    })
                    .is_some_and(|payload| payload.overflow)
            })
            .expect("one overflow sidebar invalidation");
        let payload: RemoteSidebarEventPayload =
            serde_json::from_value(collapsed.payload.clone().unwrap()).unwrap();
        assert!(payload.changed_session_ids.is_empty());
        assert_eq!(payload.catalog_epoch, 9);
        // The newest event at collapse time is what survives.
        assert_eq!(collapsed.sequence, payload.revision);
        // Sequences stay ascending, so the client's cursor never goes back.
        assert!(
            sidebar
                .windows(2)
                .all(|pair| pair[0].sequence < pair[1].sequence)
        );
    }

    #[test]
    fn live_events_collapse_into_per_session_behind_markers() {
        let mut peer = acked_peer(MIB);
        let a = VibexSessionId::new();
        let b = VibexSessionId::new();
        // Session a was sent up to timeline sequence 99 before the backlog.
        let mut outer = 0;
        let mut a_sequence = 100;
        let mut b_sequence = 500;
        // One notification among them makes the 256 timeline events overflow
        // the lane on the last one.
        for index in 0..LIVE_COLLAPSE_FRAMES {
            outer += 1;
            if index % 3 == 0 {
                b_sequence += 1;
                peer.enqueue(timeline(&b, outer, b_sequence));
            } else {
                a_sequence += 1;
                peer.enqueue(timeline(&a, outer, a_sequence));
            }
            if index == 10 {
                peer.enqueue(event("agent_notification", 1, None));
            }
        }
        let stats = peer.stats();
        assert_eq!(stats.live_events_collapsed, LIVE_COLLAPSE_FRAMES as u64);
        assert_eq!(stats.behind_markers, 2);
        // A second collapse folds the markers in instead of losing them: the
        // lane holds the two markers and the notification, so 254 more
        // events overflow it again.
        for _ in 0..LIVE_COLLAPSE_FRAMES - 2 {
            outer += 1;
            a_sequence += 1;
            peer.enqueue(timeline(&a, outer, a_sequence));
        }
        assert_eq!(peer.stats().behind_markers, 4);
        let queued = drain(&mut peer);
        let mut markers = Vec::new();
        let mut notifications = 0;
        for (lane, message) in queued {
            assert_eq!(lane, Lane::Live);
            let RelayRemoteOutbound::Json {
                message: RemoteJsonMessageV2::Event(event),
                ..
            } = message
            else {
                panic!("only events were queued");
            };
            match event.channel.as_str() {
                "agent_notification" => notifications += 1,
                "agent_session" => {
                    let behind = RemoteRelayBehindV1::from_payload(event.payload.as_ref())
                        .expect("every remaining timeline event is a marker");
                    markers.push((event.sequence, behind));
                }
                other => panic!("unexpected channel {other}"),
            }
        }
        assert_eq!(notifications, 1, "nothing but timeline events is dropped");
        assert_eq!(markers.len(), 2);
        assert!(
            markers[0].0 < markers[1].0,
            "markers keep sequences ascending"
        );
        let a_marker = markers
            .iter()
            .find(|(_, behind)| behind.session_id.as_ref() == Some(&a))
            .unwrap();
        assert_eq!(a_marker.1.after_sequence, Some(100), "catch up after 100");
        assert_eq!(a_marker.1.skipped_events, a_sequence - 100);
        assert_eq!(
            a_marker.1.skipped_events + b_marker_skipped(&markers, &b),
            peer.stats().live_events_collapsed
        );
        let b_marker = markers
            .iter()
            .find(|(_, behind)| behind.session_id.as_ref() == Some(&b))
            .unwrap();
        assert_eq!(b_marker.1.after_sequence, Some(500));
        // The newest dropped event's sequence: the device sees the gap.
        assert_eq!(markers.iter().map(|(seq, _)| *seq).max(), Some(outer));
    }

    fn b_marker_skipped(markers: &[(u64, RemoteRelayBehindV1)], b: &VibexSessionId) -> u64 {
        markers
            .iter()
            .filter(|(_, behind)| behind.session_id.as_ref() == Some(b))
            .map(|(_, behind)| behind.skipped_events)
            .sum()
    }

    fn resync(domain: &str) -> RelayRemoteOutbound {
        RelayRemoteOutbound::compressible(RemoteJsonMessageV2::Control(
            RemoteControlMessageV2::ResyncRequired(RemoteResyncRequired {
                domain: domain.to_string(),
                generation: 3,
                reason: "live event queue lagged".to_string(),
                authoritative_operation: domain.to_string(),
            }),
        ))
    }

    /// A paused or slow peer flooded on every live channel, not only
    /// `agent_session`: the lane stays bounded, collapsing is amortised
    /// constant work per event (a collapse leaves at most half the
    /// threshold, so the next one is at least that many events away), and
    /// each channel keeps what its device needs to recover, in order.
    #[test]
    fn a_live_flood_on_any_channel_stays_bounded_and_collapses_in_linear_time() {
        const EVENTS: usize = 20_000;
        let mut peer = acked_peer(MIB);
        let sessions: Vec<VibexSessionId> = (0..4).map(|_| VibexSessionId::new()).collect();
        for index in 0..EVENTS {
            let sequence = index as u64 + 1;
            let message = match index % 5 {
                0 => event("runtime", sequence, Some(serde_json::json!({ "n": index }))),
                1 => event(
                    "agent_notification",
                    sequence,
                    Some(serde_json::json!({ "n": index })),
                ),
                2 => resync("agent_session"),
                3 => event("terminal", sequence, None),
                _ => timeline(&sessions[index % 4], sequence, sequence),
            };
            assert_eq!(peer.enqueue(message), Lane::Live);
            assert!(peer.lanes[Lane::Live.index()].len() <= LIVE_COLLAPSE_FRAMES);
        }
        let stats = peer.stats();
        assert!(
            stats.live_collapses <= (EVENTS / (LIVE_COLLAPSE_FRAMES / 2)) as u64,
            "{} collapses for {EVENTS} events",
            stats.live_collapses
        );
        assert!(stats.live_collapses > 0);
        let mut last_sequence: HashMap<String, u64> = HashMap::new();
        let mut runtime_lag = false;
        let mut notifications = 0;
        let mut resyncs = 0;
        for (_, message) in drain(&mut peer) {
            match message {
                RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::Event(event),
                    ..
                } => {
                    let previous = last_sequence.insert(event.channel.clone(), event.sequence);
                    assert!(
                        previous.is_none_or(|previous| previous < event.sequence),
                        "{} went back",
                        event.channel
                    );
                    match event.channel.as_str() {
                        "runtime" => runtime_lag |= event.payload.is_none(),
                        "agent_notification" => notifications += 1,
                        _ => {}
                    }
                }
                RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::Control(RemoteControlMessageV2::ResyncRequired(_)),
                    ..
                } => resyncs += 1,
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(
            runtime_lag,
            "collapsed runtime events read as a runtime lag"
        );
        assert!(notifications <= LIVE_KEPT_NOTIFICATIONS + LIVE_COLLAPSE_FRAMES / 5 + 1);
        assert!(resyncs <= 1 + LIVE_COLLAPSE_FRAMES / 5 + 1);
    }

    /// More live sessions than markers can reasonably stand for: they fold
    /// into one marker for the whole domain.
    #[test]
    fn live_events_for_too_many_sessions_fold_into_one_domain_marker() {
        let mut peer = acked_peer(MIB);
        for index in 0..=LIVE_COLLAPSE_FRAMES as u64 {
            peer.enqueue(timeline(&VibexSessionId::new(), index + 1, 10));
        }
        let queued = drain(&mut peer);
        assert_eq!(queued.len(), 1);
        let RelayRemoteOutbound::Json {
            message: RemoteJsonMessageV2::Event(event),
            ..
        } = &queued[0].1
        else {
            panic!("a marker event");
        };
        let marker = RemoteRelayBehindV1::from_payload(event.payload.as_ref()).unwrap();
        assert_eq!(marker.session_id, None);
        assert_eq!(marker.after_sequence, None);
        assert_eq!(marker.skipped_events, LIVE_COLLAPSE_FRAMES as u64 + 1);
        assert_eq!(event.sequence, LIVE_COLLAPSE_FRAMES as u64 + 1);
    }

    /// A rename on the `device` channel carries the name the client applies
    /// without a refetch: a collapse keeps it with its payload, at its own
    /// sequence, and keeps the invalidations around it from landing a gap on
    /// it.
    #[test]
    fn background_collapse_keeps_device_rename_payloads() {
        let mut peer = acked_peer(MIB);
        let runtime_renamed = serde_json::to_value(RemoteRuntimeRenamed {
            display_name: "Studio".to_string(),
        })
        .unwrap();
        let device_renamed = serde_json::to_value(RemoteDeviceRenamed {
            device_id: vibex_core::DeviceId::new(),
            display_name: "Phone".to_string(),
        })
        .unwrap();
        for sequence in 1..=10 {
            peer.enqueue(event("device", sequence, None));
        }
        peer.enqueue(event("device", 11, Some(runtime_renamed.clone())));
        for sequence in 12..=20 {
            peer.enqueue(event("device", sequence, None));
        }
        peer.enqueue(event("device", 21, Some(device_renamed.clone())));
        // Enough other invalidations to overflow the lane.
        for sequence in 1..=BACKGROUND_COLLAPSE_FRAMES as u64 {
            peer.enqueue(event("git", sequence, None));
        }
        assert!(peer.stats().background_events_collapsed > 0);
        let device: Vec<(u64, Option<serde_json::Value>)> = drain(&mut peer)
            .into_iter()
            .filter_map(|(_, message)| match message {
                RelayRemoteOutbound::Json {
                    message: RemoteJsonMessageV2::Event(event),
                    ..
                } if event.channel == "device" => Some((event.sequence, event.payload)),
                _ => None,
            })
            .collect();
        assert_eq!(
            device,
            vec![
                (10, None),
                (11, Some(runtime_renamed)),
                (20, None),
                (21, Some(device_renamed)),
            ]
        );
    }

    /// What the forwarder does with a frame from the bulk outbound.
    fn enqueue_bulk(peer: &mut PeerPacing, message: RelayRemoteOutbound) {
        let bytes = estimate_sealed_bytes(&message, peer.raw_binary());
        peer.intake().reserve(bytes);
        peer.enqueue_bulk(message, bytes);
    }

    #[tokio::test]
    async fn intake_waits_while_bulk_frames_back_up() {
        let mut peer = acked_peer(MIB);
        let intake = peer.intake();
        // Frames from the session outbound never count.
        peer.enqueue(binary(8 * MIB as usize));
        assert_eq!(intake.buffered(), 0);
        peer.pop_next();
        for _ in 0..8 {
            enqueue_bulk(&mut peer, binary(MIB as usize / 2));
        }
        assert!(intake.buffered() >= PEER_INTAKE_LIMIT_BYTES);
        let waiter = tokio::spawn({
            let intake = intake.clone();
            async move { intake.admit().await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            !waiter.is_finished(),
            "intake must hold while the lanes are full"
        );
        while intake.buffered() >= PEER_INTAKE_LIMIT_BYTES {
            peer.pop_next();
        }
        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("intake resumes once the lanes drain")
            .unwrap();
        // Dropping the peer frees a waiter too.
        drop(peer);
        assert_eq!(intake.buffered(), 0);
    }

    /// The key property: a device that reads slowly over a Relay with the
    /// official limits never has more queued at the Relay than its
    /// per-connection queue allows, and the desktop never spends more than
    /// the room's sustained budget, so the Relay never charges a queue or
    /// bandwidth violation to the desktop's address.
    ///
    /// Discrete simulation at 1 ms: the desktop's gateway produces far more
    /// than the device can read (a streaming session, a big catalogue read,
    /// a file download); the Relay queues what the desktop sends and hands
    /// it to the device at the device's read speed; the device acknowledges
    /// with the shipped `flow_ack_v1` policy.
    #[test]
    fn a_slow_device_never_overflows_the_relay_queue() {
        const RELAY_QUEUE_BYTES: u64 = 6 * MIB;
        const RELAY_QUEUE_FRAMES: usize = 128;
        // A phone on a poor mobile link: a third of the desktop's rate.
        const DEVICE_READ_BYTES_PER_SEC: u64 = 128 * KIB;
        let limits = official_limits();
        let pacing = RelayPacing::from_limits(&limits);
        let start = Instant::now();
        let mut shared = TokenBucket::new(pacing.rate_bytes_per_sec, pacing.burst_bytes, start);
        // The Relay's own room bucket, which charges a violation when empty.
        let mut relay_room = TokenBucket::new(512 * KIB, 32 * MIB, start);
        let mut peer = PeerPacing::new(true, &pacing, start);
        let mut tracker = RemoteFlowAckTracker::default();
        let mut relay_queue: VecDeque<(u64, u64)> = VecDeque::new();
        let mut relay_queue_bytes = 0_u64;
        let mut max_queue_bytes = 0_u64;
        let mut max_queue_frames = 0_usize;
        let mut acks_in_transit: VecDeque<(Instant, u64)> = VecDeque::new();
        let mut read_credit = 0.0_f64;
        let mut counter = 0_u64;
        let mut delivered = 0_u64;
        let mut delivered_bytes = 0_u64;
        let session = VibexSessionId::new();
        let mut outer = 0_u64;
        let mut violations = 0;
        let ms = Duration::from_millis(1);
        for tick in 0..60_000_u64 {
            let now = start + ms * tick as u32;
            // Producer: a timeline chunk every 5 ms, a 512 KiB file chunk every
            // 200 ms, and a 1 MiB background response every 2 s.
            if tick % 5 == 0 {
                outer += 1;
                peer.enqueue(timeline(&session, outer, outer));
            }
            // The gateway's channel stops at the intake limit, like the
            // forwarder does.
            if tick % 200 == 0 && peer.intake().buffered() < PEER_INTAKE_LIMIT_BYTES {
                enqueue_bulk(&mut peer, binary(512 * KIB as usize));
            }
            if tick % 2_000 == 0 {
                let request = RemoteRpcRequestV2::new(RemoteOperationKind::AgentSession, None);
                peer.note_request(&request);
                peer.enqueue(RelayRemoteOutbound::compressible(
                    RemoteJsonMessageV2::RpcResponse(RemoteRpcResponseV2 {
                        payload: Some(serde_json::Value::String("y".repeat(MIB as usize))),
                        ..match response(&request) {
                            RelayRemoteOutbound::Json {
                                message: RemoteJsonMessageV2::RpcResponse(r),
                                ..
                            } => r,
                            _ => unreachable!(),
                        }
                    }),
                ));
            }
            // Acknowledgements reach the desktop 40 ms after they were sent.
            while acks_in_transit.front().is_some_and(|(at, _)| *at <= now) {
                let (_, acked) = acks_in_transit.pop_front().unwrap();
                peer.on_ack(acked, now);
            }
            // Writer: send what the gates allow.
            while let Some((lane, bytes)) = peer.peek_next() {
                if peer.fits(lane, bytes, now).is_err() || !shared.wait_for(bytes, now).is_zero() {
                    break;
                }
                // Sealed at send time; the estimate stands in for the
                // sealed size.
                peer.pop_next().unwrap();
                counter += 1;
                shared.take(bytes, now);
                peer.on_sent(Some(counter), bytes, now, tick);
                // The Relay's checks, in its order.
                if !relay_room.wait_for(bytes, now).is_zero() && bytes as f64 <= 32.0 * MIB as f64 {
                    violations += 1;
                }
                relay_room.take(bytes, now);
                if relay_queue_bytes + bytes as u64 > RELAY_QUEUE_BYTES
                    || relay_queue.len() >= RELAY_QUEUE_FRAMES
                {
                    violations += 1;
                }
                relay_queue.push_back((counter, bytes as u64));
                relay_queue_bytes += bytes as u64;
                max_queue_bytes = max_queue_bytes.max(relay_queue_bytes);
                max_queue_frames = max_queue_frames.max(relay_queue.len());
            }
            // Device: reads at its speed and acknowledges.
            read_credit += DEVICE_READ_BYTES_PER_SEC as f64 / 1_000.0;
            while let Some(&(frame_counter, bytes)) = relay_queue.front() {
                if read_credit < bytes as f64 {
                    break;
                }
                read_credit -= bytes as f64;
                relay_queue.pop_front();
                relay_queue_bytes -= bytes;
                delivered += 1;
                delivered_bytes += bytes;
                if let Some(ack) = tracker.on_frame(frame_counter, bytes, tick as i64) {
                    acks_in_transit.push_back((now + ms * 40, ack.received_counter));
                }
            }
            if relay_queue.is_empty() {
                read_credit = read_credit.min(64.0 * KIB as f64);
            }
            if let Some(ack) = tracker.due(tick as i64) {
                acks_in_transit.push_back((now + ms * 40, ack.received_counter));
            }
        }
        assert_eq!(violations, 0, "the Relay would have charged the desktop");
        assert!(
            max_queue_bytes <= pacing.window_bytes,
            "{max_queue_bytes} bytes waited at the Relay"
        );
        assert!(max_queue_bytes < RELAY_QUEUE_BYTES);
        assert!(max_queue_frames <= pacing.window_frames as usize);
        // Pacing did not starve the device: it read at its own speed nearly
        // the whole minute.
        assert!(
            delivered_bytes >= DEVICE_READ_BYTES_PER_SEC * 60 * 9 / 10,
            "the device read only {delivered_bytes} bytes in {delivered} frames"
        );
        // The live stream outran the device and was collapsed, not dropped.
        assert!(peer.stats().behind_markers > 0);
    }

    fn sequences(message: &RelayRemoteOutbound) -> Vec<u64> {
        match message.json_message() {
            Some(RemoteJsonMessageV2::Event(event)) => vec![event.sequence],
            Some(RemoteJsonMessageV2::EventBatch(batch)) => {
                batch.events.iter().map(|event| event.sequence).collect()
            }
            other => panic!("expected events, got {other:?}"),
        }
    }

    /// For a device that reads `event_batch` frames, the events next to each
    /// other in a lane leave as one frame, in order; a batch never reaches
    /// past a frame that is not an event, and is compressible only if every
    /// event in it is. Any other device gets them one frame each.
    #[test]
    fn queued_events_leave_in_batches_only_for_a_device_that_reads_them() {
        let session = VibexSessionId::new();
        let fill = |peer: &mut PeerPacing| {
            for outer in 1..=3 {
                peer.enqueue(timeline(&session, outer, outer));
            }
            peer.enqueue(resync("terminal"));
            peer.enqueue(timeline(&session, 4, 4));
            peer.enqueue(RelayRemoteOutbound::reply(RemoteJsonMessageV2::Control(
                RemoteControlMessageV2::Pong(RemotePing {
                    nonce: 1,
                    sent_at_ms: 0,
                }),
            )));
        };

        let mut legacy = acked_peer(MIB);
        fill(&mut legacy);
        let frames = drain(&mut legacy);
        assert_eq!(frames.len(), 6, "one frame each");

        let mut batching = acked_peer(MIB);
        batching.set_event_batch(true);
        fill(&mut batching);
        let (lane, bytes) = batching.peek_next().unwrap();
        assert_eq!(lane, Lane::Control, "control frames still go first");
        let pong = estimate_sealed_bytes(&batching.lanes[0][0].message, false);
        assert_eq!(bytes, pong);
        batching.pop_next().unwrap();
        // The three events ahead of the resync notice, weighed together.
        let (lane, bytes) = batching.peek_next().unwrap();
        assert_eq!(lane, Lane::Live);
        let three: usize = batching.lanes[Lane::Live.index()]
            .iter()
            .take(3)
            .map(|queued| queued.bytes)
            .sum();
        assert_eq!(bytes, three);
        let frames = drain(&mut batching);
        assert_eq!(frames.len(), 3);
        assert!(matches!(
            frames[0].1.json_message(),
            Some(RemoteJsonMessageV2::EventBatch(_))
        ));
        assert!(frames[0].1.is_compressible());
        assert_eq!(sequences(&frames[0].1), vec![1, 2, 3]);
        assert!(matches!(
            frames[1].1.json_message(),
            Some(RemoteJsonMessageV2::Control(
                RemoteControlMessageV2::ResyncRequired(_)
            ))
        ));
        assert_eq!(sequences(&frames[2].1), vec![4]);
        assert_eq!(batching.stats().event_batches, 1);

        // An event that may not be compressed keeps its whole batch so.
        let mut peer = acked_peer(MIB);
        peer.set_event_batch(true);
        peer.enqueue(timeline(&session, 1, 1));
        let Some(RemoteJsonMessageV2::Event(second)) =
            timeline(&session, 2, 2).json_message().cloned()
        else {
            unreachable!();
        };
        peer.enqueue(RelayRemoteOutbound::json(RemoteJsonMessageV2::Event(
            second,
        )));
        let (_, batch) = peer.pop_next().unwrap();
        assert_eq!(sequences(&batch), vec![1, 2]);
        assert!(!batch.is_compressible());

        // A batch holds at most `REMOTE_EVENT_BATCH_MAX_EVENTS` events.
        let mut peer = acked_peer(100 * MIB);
        peer.set_event_batch(true);
        for outer in 0..REMOTE_EVENT_BATCH_MAX_EVENTS as u64 + 3 {
            peer.enqueue(event("runtime", outer + 1, None));
        }
        let (_, batch) = peer.pop_next().unwrap();
        assert_eq!(sequences(&batch).len(), REMOTE_EVENT_BATCH_MAX_EVENTS);
        let (_, rest) = peer.pop_next().unwrap();
        assert_eq!(sequences(&rest).len(), 3);
    }

    /// A lone live event waits a moment for company, only for a device that
    /// reads batches, only on the event lanes, and never once its batch is
    /// full or something is queued behind it.
    #[test]
    fn a_lone_event_waits_for_company_at_most_the_batch_window() {
        let window = Duration::from_millis(REMOTE_EVENT_BATCH_WINDOW_MS);
        let session = VibexSessionId::new();

        let mut legacy = acked_peer(MIB);
        legacy.enqueue(timeline(&session, 1, 1));
        assert_eq!(legacy.hold_until(Instant::now()), None);

        let mut peer = acked_peer(MIB);
        peer.set_event_batch(true);
        peer.enqueue(timeline(&session, 1, 1));
        let now = Instant::now();
        let at = peer.hold_until(now).expect("a lone event waits");
        assert!(at > now && at <= now + window);
        assert_eq!(peer.hold_until(at), None, "not past the window");

        // Something more urgent than the event goes without waiting.
        let request = RemoteRpcRequestV2 {
            timeout_class: RemoteTimeoutClass::Interactive,
            ..RemoteRpcRequestV2::new(RemoteOperationKind::AgentSession, None)
        };
        peer.note_request(&request);
        peer.enqueue(response(&request));
        assert_eq!(peer.hold_until(now), None);
        assert_eq!(peer.pop_next().unwrap().0, Lane::Interactive);
        assert!(peer.hold_until(now).is_some());

        // A frame that is not an event behind it: the batch cannot grow.
        peer.enqueue(resync("terminal"));
        assert_eq!(peer.hold_until(now), None);
        drain(&mut peer);

        // A full batch goes at once.
        for outer in 0..REMOTE_EVENT_BATCH_MAX_EVENTS as u64 {
            peer.enqueue(event("runtime", outer + 1, None));
        }
        assert_eq!(peer.hold_until(Instant::now()), None);
    }

    /// Every chunk of a chunked answer goes in the lane of its request; the
    /// request is forgotten with the last chunk.
    #[test]
    fn answer_chunks_share_their_request_lane() {
        let mut peer = acked_peer(MIB);
        let request = RemoteRpcRequestV2::new(RemoteOperationKind::AgentSession, None);
        peer.note_request(&request);
        let chunk = |index: u32| {
            RelayRemoteOutbound::compressible(RemoteJsonMessageV2::RpcResponseChunk(
                vibex_core::RemoteRpcResponseChunkV2 {
                    request_id: request.request_id.clone(),
                    index,
                    count: 3,
                    total_bytes: 30,
                    data: "0123456789".to_string(),
                },
            ))
        };
        for index in 0..3 {
            assert_eq!(peer.enqueue(chunk(index)), Lane::Background);
        }
        assert!(!peer.request_lanes.contains_key(&request.request_id));
        assert!(!peer.request_order.contains(&request.request_id));
        // Anything more for it is treated as an unrecorded answer.
        assert_eq!(peer.enqueue(response(&request)), Lane::Interactive);
    }

    #[test]
    fn shared_bucket_prunes_unreferenced_entries_at_capacity_while_retaining_active() {
        let mut buckets: HashMap<String, Arc<Mutex<TokenBucket>>> = HashMap::new();
        let pacing = RelayPacing::default();
        let now = Instant::now();

        let active_a = shared_bucket_in_map(&mut buckets, "relay-active-a", &pacing, now);
        let active_b = shared_bucket_in_map(&mut buckets, "relay-active-b", &pacing, now);
        for index in 0..(MAX_SHARED_RELAY_BUCKETS - 2) {
            let _idle =
                shared_bucket_in_map(&mut buckets, &format!("relay-idle-{index}"), &pacing, now);
        }
        assert_eq!(buckets.len(), MAX_SHARED_RELAY_BUCKETS);

        // Inserting a new distinct relay key at capacity prunes all unreferenced
        // (Arc::strong_count == 1) buckets while preserving active ones.
        let trigger_1 = shared_bucket_in_map(&mut buckets, "relay-trigger-1", &pacing, now);
        assert_eq!(buckets.len(), 3);
        assert!(!buckets.contains_key("relay-idle-0"));
        assert!(buckets.contains_key("relay-active-a"));
        assert!(buckets.contains_key("relay-active-b"));
        assert!(buckets.contains_key("relay-trigger-1"));
        assert!(Arc::ptr_eq(
            &active_a,
            &shared_bucket_in_map(&mut buckets, "relay-active-a", &pacing, now)
        ));
        assert!(Arc::ptr_eq(
            &active_b,
            &shared_bucket_in_map(&mut buckets, "relay-active-b", &pacing, now)
        ));

        // Dropping an active bucket allows it to be reclaimed on the next prune cycle.
        drop(active_a);
        for index in 0..(MAX_SHARED_RELAY_BUCKETS - 3) {
            let _idle = shared_bucket_in_map(
                &mut buckets,
                &format!("relay-idle-next-{index}"),
                &pacing,
                now,
            );
        }
        assert_eq!(buckets.len(), MAX_SHARED_RELAY_BUCKETS);

        let _trigger_2 = shared_bucket_in_map(&mut buckets, "relay-trigger-2", &pacing, now);
        assert!(!buckets.contains_key("relay-active-a"));
        assert!(buckets.contains_key("relay-active-b"));
        assert!(buckets.contains_key("relay-trigger-1"));
        assert!(buckets.contains_key("relay-trigger-2"));
        assert!(Arc::ptr_eq(
            &active_b,
            &shared_bucket_in_map(&mut buckets, "relay-active-b", &pacing, now)
        ));
        assert!(Arc::ptr_eq(
            &trigger_1,
            &shared_bucket_in_map(&mut buckets, "relay-trigger-1", &pacing, now)
        ));
    }

    #[test]
    fn shared_bucket_in_map_recovers_from_poisoned_bucket_mutex() {
        let mut buckets: HashMap<String, Arc<Mutex<TokenBucket>>> = HashMap::new();
        let initial_pacing = RelayPacing::default();
        let now = Instant::now();

        let bucket = shared_bucket_in_map(&mut buckets, "relay-poison", &initial_pacing, now);
        let _ = std::thread::spawn({
            let bucket = Arc::clone(&bucket);
            move || {
                let _guard = bucket.lock().unwrap();
                panic!("intentional bucket poison");
            }
        })
        .join();
        assert!(bucket.is_poisoned());

        let updated_pacing = RelayPacing {
            rate_bytes_per_sec: 123_456,
            burst_bytes: 246_912,
            ..RelayPacing::default()
        };
        let recovered = shared_bucket_in_map(&mut buckets, "relay-poison", &updated_pacing, now);
        assert!(Arc::ptr_eq(&bucket, &recovered));
        let locked = recovered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(locked.rate, 123_456.0);
        assert_eq!(locked.burst, 246_912.0);
    }
}
