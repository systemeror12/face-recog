//! In-process typed broadcast bus for the live `Admin` dashboard (FR-008).
//!
//! [`RealtimeBus`] wraps a bounded [`tokio::sync::broadcast`] channel. It is
//! cheap to clone (one `Arc`), lives in [`crate::AppState::realtime`], and
//! publishing never blocks or fails: with no subscribers the event is simply
//! dropped, and a subscriber that falls more than the channel capacity behind
//! loses the oldest events instead of slowing writers down. The SSE stream
//! (see [`super::stream`]) turns that loss into a `resync` event and closes.
//!
//! Every published event gets a process-wide `sequence`, assigned and sent
//! under one lock so channel order and sequence order always match. The
//! snapshot endpoint reports the sequence it started from, so a client can
//! drop buffered events the snapshot already covers.
//!
//! Publishers call [`RealtimeBus::publish`] only after their database
//! transaction commits, so a subscriber never sees a change that later rolls
//! back. The `publish_*` helpers load the PII-safe payload from the database
//! and skip that query entirely when nobody is subscribed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

use super::events::{
    AttendanceChange, AttendanceUpdated, SpoofAlert, SyncExceptionParked, SyncExceptionResolved,
};

/// Default number of events a subscriber may fall behind before it lags.
pub const DEFAULT_CAPACITY: usize = 256;
/// Default interval between SSE keep-alive comments.
pub const DEFAULT_KEEP_ALIVE: Duration = Duration::from_secs(15);
/// Default interval between session re-checks on an open stream.
pub const DEFAULT_REVALIDATE_EVERY: Duration = Duration::from_secs(30);

/// One event on the bus. Serializes as `{"type": "...", "payload": {...}}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum RealtimeEvent {
    /// An `Attendance Record` was created, closed, undone, corrected, or
    /// marked `missed_checkout`, with the live present headcount.
    AttendanceUpdated(Box<AttendanceUpdated>),
    /// A `spoof_detected` `Scan Event` was persisted at a `Kiosk`.
    SpoofAlert(SpoofAlert),
    /// An offline sync replay parked an entry for Guard or Admin review.
    SyncExceptionParked(SyncExceptionParked),
    /// A Guard or Admin resolved or dismissed a parked entry.
    SyncExceptionResolved(SyncExceptionResolved),
}

impl RealtimeEvent {
    /// SSE `event:` name, equal to the JSON `type` tag.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::AttendanceUpdated(_) => "attendance_updated",
            Self::SpoofAlert(_) => "spoof_alert",
            Self::SyncExceptionParked(_) => "sync_exception_parked",
            Self::SyncExceptionResolved(_) => "sync_exception_resolved",
        }
    }
}

impl From<AttendanceUpdated> for RealtimeEvent {
    fn from(event: AttendanceUpdated) -> Self {
        Self::AttendanceUpdated(Box::new(event))
    }
}

impl From<SpoofAlert> for RealtimeEvent {
    fn from(event: SpoofAlert) -> Self {
        Self::SpoofAlert(event)
    }
}

impl From<SyncExceptionParked> for RealtimeEvent {
    fn from(event: SyncExceptionParked) -> Self {
        Self::SyncExceptionParked(event)
    }
}

impl From<SyncExceptionResolved> for RealtimeEvent {
    fn from(event: SyncExceptionResolved) -> Self {
        Self::SyncExceptionResolved(event)
    }
}

/// A published event with its sequence number. Serialized to JSON once at
/// publish time and shared by every subscriber.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Envelope {
    pub sequence: u64,
    pub published_at: DateTime<Utc>,
    #[serde(flatten)]
    pub event: RealtimeEvent,
}

/// What a [`Subscription`] received.
#[derive(Debug, Clone)]
pub enum Received {
    Event(Arc<PublishedEvent>),
    /// The subscriber fell behind and this many events were dropped for it.
    Lagged(u64),
    /// The bus is gone or shut down.
    Closed,
}

/// An [`Envelope`] plus its JSON text.
#[derive(Debug)]
pub struct PublishedEvent {
    pub envelope: Envelope,
    pub json: String,
}

/// Timing knobs for open SSE streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamSettings {
    /// Interval between SSE keep-alive comments.
    pub keep_alive: Duration,
    /// Interval between read-only session re-checks. A revoked, expired, or
    /// demoted session's stream ends at the next check (NFR-002).
    pub revalidate_every: Duration,
}

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            keep_alive: DEFAULT_KEEP_ALIVE,
            revalidate_every: DEFAULT_REVALIDATE_EVERY,
        }
    }
}

/// Cheap-to-clone handle to the realtime broadcast bus.
#[derive(Clone)]
pub struct RealtimeBus {
    inner: Arc<Inner>,
}

struct Inner {
    sender: broadcast::Sender<Arc<PublishedEvent>>,
    /// Last sequence handed out. Guarded by `publish_lock` for writes.
    sequence: AtomicU64,
    publish_lock: Mutex<()>,
    shutdown: watch::Sender<bool>,
    settings: StreamSettings,
}

impl std::fmt::Debug for RealtimeBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealtimeBus")
            .field("sequence", &self.sequence())
            .field("subscribers", &self.subscriber_count())
            .field("settings", &self.inner.settings)
            .finish()
    }
}

impl Default for RealtimeBus {
    fn default() -> Self {
        Self::new()
    }
}

impl RealtimeBus {
    /// A bus with [`DEFAULT_CAPACITY`] and default [`StreamSettings`].
    pub fn new() -> Self {
        Self::with_settings(DEFAULT_CAPACITY, StreamSettings::default())
    }

    /// A bus whose subscribers may fall `capacity` events behind before
    /// lagging. `capacity` must be at least 1.
    pub fn with_settings(capacity: usize, settings: StreamSettings) -> Self {
        let (sender, _) = broadcast::channel(capacity.max(1));
        let (shutdown, _) = watch::channel(false);
        Self {
            inner: Arc::new(Inner {
                sender,
                sequence: AtomicU64::new(0),
                publish_lock: Mutex::new(()),
                shutdown,
                settings,
            }),
        }
    }

    pub fn settings(&self) -> StreamSettings {
        self.inner.settings
    }

    /// Sequence of the most recently published event (0 before the first).
    pub fn sequence(&self) -> u64 {
        self.inner.sequence.load(Ordering::Acquire)
    }

    /// Number of live subscriptions.
    pub fn subscriber_count(&self) -> usize {
        self.inner.sender.receiver_count()
    }

    /// Publishes `event` to every current subscriber and returns its
    /// sequence. Never blocks on subscribers and never fails. Call it only
    /// after the change it describes has committed.
    pub fn publish(&self, event: impl Into<RealtimeEvent>) -> u64 {
        let event = event.into();
        // A poisoned lock only means another publisher panicked mid-send;
        // the guarded state is the atomic counter, which stays consistent.
        let _guard = self
            .inner
            .publish_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let sequence = self.inner.sequence.load(Ordering::Relaxed) + 1;
        let envelope = Envelope {
            sequence,
            published_at: Utc::now(),
            event,
        };
        let json = match serde_json::to_string(&envelope) {
            Ok(json) => json,
            Err(err) => {
                tracing::error!(%err, "could not serialize realtime event");
                return self.inner.sequence.load(Ordering::Relaxed);
            }
        };
        self.inner.sequence.store(sequence, Ordering::Release);
        let name = envelope.event.name();
        // `Err` only means nobody is subscribed right now.
        let delivered = self
            .inner
            .sender
            .send(Arc::new(PublishedEvent { envelope, json }))
            .unwrap_or(0);
        tracing::debug!(
            sequence,
            event = name,
            delivered,
            "realtime event published"
        );
        sequence
    }

    /// Starts a subscription. It sees every event published after this call.
    pub fn subscribe(&self) -> Subscription {
        Subscription {
            receiver: self.inner.sender.subscribe(),
            shutdown: self.inner.shutdown.subscribe(),
        }
    }

    /// Ends every open subscription and SSE stream, for example before a
    /// graceful server shutdown waits on open connections. Later
    /// subscriptions end immediately.
    pub fn shutdown(&self) {
        self.inner.shutdown.send_replace(true);
    }

    /// Whether [`RealtimeBus::shutdown`] was called.
    pub fn is_shut_down(&self) -> bool {
        *self.inner.shutdown.borrow()
    }

    /// Loads the PII-safe view of `Attendance Record` `record_id` and the
    /// present headcount, then publishes an `attendance_updated` event.
    ///
    /// Returns the event's sequence, or `None` when nobody is subscribed
    /// (the query is skipped), the record does not exist, or the query
    /// failed. Failures are logged, never returned, because the change has
    /// already committed and dashboards recover by reloading the snapshot.
    pub async fn publish_attendance_updated(
        &self,
        pool: &PgPool,
        record_id: Uuid,
        change: AttendanceChange,
    ) -> Option<u64> {
        if self.subscriber_count() == 0 {
            return None;
        }
        let loaded = async {
            let mut conn = pool.acquire().await?;
            AttendanceUpdated::load(&mut conn, record_id, change).await
        }
        .await;
        self.publish_loaded(loaded, "attendance_updated", record_id)
    }

    /// Loads `spoof_detected` `Scan Event` `scan_event_id` and publishes a
    /// `spoof_alert` event. Same return and error rules as
    /// [`RealtimeBus::publish_attendance_updated`].
    pub async fn publish_spoof_alert(&self, pool: &PgPool, scan_event_id: Uuid) -> Option<u64> {
        if self.subscriber_count() == 0 {
            return None;
        }
        let loaded = async {
            let mut conn = pool.acquire().await?;
            SpoofAlert::load(&mut conn, scan_event_id).await
        }
        .await;
        self.publish_loaded(loaded, "spoof_alert", scan_event_id)
    }

    /// Loads parked offline sync exception `exception_id` and publishes a
    /// `sync_exception_parked` event. Same return and error rules as
    /// [`RealtimeBus::publish_attendance_updated`].
    pub async fn publish_sync_exception_parked(
        &self,
        pool: &PgPool,
        exception_id: Uuid,
    ) -> Option<u64> {
        if self.subscriber_count() == 0 {
            return None;
        }
        let loaded = async {
            let mut conn = pool.acquire().await?;
            SyncExceptionParked::load(&mut conn, exception_id).await
        }
        .await;
        self.publish_loaded(loaded, "sync_exception_parked", exception_id)
    }

    /// Loads settled offline sync exception `exception_id` and publishes a
    /// `sync_exception_resolved` event. Same return and error rules as
    /// [`RealtimeBus::publish_attendance_updated`].
    pub async fn publish_sync_exception_resolved(
        &self,
        pool: &PgPool,
        exception_id: Uuid,
    ) -> Option<u64> {
        if self.subscriber_count() == 0 {
            return None;
        }
        let loaded = async {
            let mut conn = pool.acquire().await?;
            SyncExceptionResolved::load(&mut conn, exception_id).await
        }
        .await;
        self.publish_loaded(loaded, "sync_exception_resolved", exception_id)
    }

    fn publish_loaded<E: Into<RealtimeEvent>>(
        &self,
        loaded: Result<Option<E>, sqlx::Error>,
        event: &'static str,
        id: Uuid,
    ) -> Option<u64> {
        match loaded {
            Ok(Some(payload)) => Some(self.publish(payload)),
            Ok(None) => {
                tracing::warn!(event, %id, "realtime event source row not found");
                None
            }
            Err(err) => {
                tracing::warn!(event, %id, %err, "could not load realtime event payload");
                None
            }
        }
    }
}

/// One subscriber's view of the bus. Dropping it unsubscribes.
#[derive(Debug)]
pub struct Subscription {
    receiver: broadcast::Receiver<Arc<PublishedEvent>>,
    shutdown: watch::Receiver<bool>,
}

impl Subscription {
    /// Waits for the next event, a lag notice, or the end of the bus.
    pub async fn recv(&mut self) -> Received {
        if *self.shutdown.borrow() {
            return Received::Closed;
        }
        tokio::select! {
            biased;
            _ = self.shutdown.wait_for(|stop| *stop) => Received::Closed,
            received = self.receiver.recv() => match received {
                Ok(event) => Received::Event(event),
                Err(broadcast::error::RecvError::Lagged(skipped)) => Received::Lagged(skipped),
                Err(broadcast::error::RecvError::Closed) => Received::Closed,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::realtime::events::SpoofAlert;
    use chrono::TimeZone;

    fn alert(n: u8) -> SpoofAlert {
        SpoofAlert {
            scan_event_id: Uuid::from_u128(u128::from(n)),
            kiosk_id: Uuid::nil(),
            kiosk_name: "Gate A".to_owned(),
            occurred_at: Utc.with_ymd_and_hms(2026, 1, 5, 7, 30, 0).unwrap(),
            anti_spoof_score: Some(0.25),
            model_version: Some("facenox-test".to_owned()),
        }
    }

    #[tokio::test]
    async fn fr_008_publish_without_subscribers_never_blocks_or_fails() {
        let bus = RealtimeBus::new();
        assert_eq!(bus.subscriber_count(), 0);
        assert_eq!(bus.publish(alert(1)), 1);
        assert_eq!(bus.publish(alert(2)), 2);
        assert_eq!(bus.sequence(), 2);
    }

    #[tokio::test]
    async fn fr_008_subscribers_receive_events_in_sequence_order() {
        let bus = RealtimeBus::new();
        let mut first = bus.subscribe();
        let mut second = bus.clone().subscribe();
        bus.publish(alert(1));
        bus.publish(alert(2));
        for subscription in [&mut first, &mut second] {
            for expected in [1, 2] {
                match subscription.recv().await {
                    Received::Event(event) => {
                        assert_eq!(event.envelope.sequence, expected);
                        let json: serde_json::Value = serde_json::from_str(&event.json).unwrap();
                        assert_eq!(json["type"], "spoof_alert");
                        assert_eq!(json["sequence"], expected);
                        assert_eq!(json["payload"]["kiosk_name"], "Gate A");
                    }
                    other => panic!("expected an event, got {other:?}"),
                }
            }
        }
    }

    #[tokio::test]
    async fn fr_008_lagging_subscriber_is_told_and_writers_keep_going() {
        let bus = RealtimeBus::with_settings(4, StreamSettings::default());
        let mut slow = bus.subscribe();
        for n in 0..20 {
            bus.publish(alert(n));
        }
        assert_eq!(bus.sequence(), 20);
        match slow.recv().await {
            Received::Lagged(skipped) => assert_eq!(skipped, 16),
            other => panic!("expected a lag notice, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn fr_008_dropped_and_shut_down_subscriptions_release_cleanly() {
        let bus = RealtimeBus::new();
        let dropped = bus.subscribe();
        let mut open = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 2);
        drop(dropped);
        assert_eq!(bus.subscriber_count(), 1);

        bus.shutdown();
        assert!(bus.is_shut_down());
        assert!(matches!(open.recv().await, Received::Closed));
        assert!(matches!(bus.subscribe().recv().await, Received::Closed));
    }
}
