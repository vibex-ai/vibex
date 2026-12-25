//! Generic typed bidirectional bridge between any host (GPUI desktop, mobile,
//! tests) and an embedded Native Shell (`nsh`) UI root.
//!
//! Host → NSH pushes immutable snapshots (`S`) with optional dirty-gating and
//! frame-coalesced subscription delivery.
//! NSH → Host emits strongly-typed commands (`C`) over an unbounded MPSC channel.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures_util::StreamExt as _;
use nsh_core::prelude::*;

/// Generic snapshot + command bridge for NSH surfaces.
pub struct NshBridge<S, C> {
    latest: Mutex<S>,
    subscribers: Mutex<Vec<UnboundedSender<S>>>,
    commands: UnboundedSender<C>,
    reduced_motion: AtomicBool,
}

impl<S, C> NshBridge<S, C>
where
    S: Clone + Send + 'static,
    C: Send + 'static,
{
    pub fn new(initial: S) -> (Arc<Self>, UnboundedReceiver<C>) {
        let (cmd_tx, cmd_rx) = unbounded();
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            subscribers: Mutex::new(Vec::new()),
            commands: cmd_tx,
            reduced_motion: AtomicBool::new(false),
        });
        (bridge, cmd_rx)
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        self.reduced_motion.store(reduced, Ordering::Relaxed);
    }

    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion.load(Ordering::Relaxed)
    }

    /// Unconditionally replace the latest snapshot and notify all live subscribers.
    pub fn push_snapshot(&self, snapshot: S) {
        *self
            .latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot.clone();
        let mut subs = self
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        subs.retain(|tx| tx.unbounded_send(snapshot.clone()).is_ok());
    }

    /// Push `snapshot` only when it differs from the currently stored latest
    /// snapshot, returning `true` if a broadcast occurred.
    pub fn push_snapshot_if_changed(&self, snapshot: S) -> bool
    where
        S: PartialEq,
    {
        let changed = {
            let mut guard = self
                .latest
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *guard == snapshot {
                false
            } else {
                *guard = snapshot.clone();
                true
            }
        };
        if changed {
            let mut subs = self
                .subscribers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            subs.retain(|tx| tx.unbounded_send(snapshot.clone()).is_ok());
        }
        changed
    }

    pub fn latest_snapshot(&self) -> S
    where
        S: Default,
    {
        self.latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn latest_snapshot_cloned(&self) -> Option<S> {
        Some(
            self.latest
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
        )
    }

    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<S> {
        let (tx, rx) = unbounded();
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(tx);
        rx
    }

    pub fn send(&self, cmd: C) {
        let _ = self.commands.unbounded_send(cmd);
    }

    pub fn has_subscribers(&self) -> bool {
        !self
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    }
}

/// Hook for NSH root components: fetches `Arc<NshBridge<S, C>>` from the NSH
/// `EngineContext` (or falls back to a default bridge in isolated preview/tests)
/// and returns a reactive `Signal<S>` fed by coalesced snapshot updates.
pub fn use_bridge_snapshot<S, C>() -> (Arc<NshBridge<S, C>>, Signal<S>)
where
    S: Clone + Default + PartialEq + Send + Sync + 'static,
    C: Send + Sync + 'static,
{
    let bridge: Arc<NshBridge<S, C>> = engine_context::<Arc<NshBridge<S, C>>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| NshBridge::new(S::default()).0);

    let snapshot = signal(bridge.latest_snapshot());

    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });

    (bridge, snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_recovers_from_poisoned_latest_and_subscribers_mutexes() {
        let (bridge, _cmd_rx) = NshBridge::<String, ()>::new("initial".to_string());

        let _ = std::thread::spawn({
            let bridge = Arc::clone(&bridge);
            move || {
                let _guard = bridge.latest.lock().unwrap();
                panic!("intentional latest poison");
            }
        })
        .join();
        let _ = std::thread::spawn({
            let bridge = Arc::clone(&bridge);
            move || {
                let _guard = bridge.subscribers.lock().unwrap();
                panic!("intentional subscribers poison");
            }
        })
        .join();

        assert!(bridge.latest.is_poisoned());
        assert!(bridge.subscribers.is_poisoned());

        assert_eq!(bridge.latest_snapshot(), "initial");
        assert_eq!(bridge.latest_snapshot_cloned().as_deref(), Some("initial"));
        assert!(!bridge.has_subscribers());

        let mut rx = bridge.subscribe_snapshots();
        assert!(bridge.has_subscribers());

        bridge.push_snapshot("v2".to_string());
        assert_eq!(bridge.latest_snapshot(), "v2");
        assert_eq!(rx.try_recv().ok().as_deref(), Some("v2"));

        assert!(!bridge.push_snapshot_if_changed("v2".to_string()));
        assert!(bridge.push_snapshot_if_changed("v3".to_string()));
        assert_eq!(bridge.latest_snapshot_cloned().as_deref(), Some("v3"));
        assert_eq!(rx.try_recv().ok().as_deref(), Some("v3"));
    }
}
