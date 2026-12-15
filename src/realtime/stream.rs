//! Authenticated `Admin`-only SSE stream of [`RealtimeEvent`]s (FR-008,
//! NFR-002, NFR-003).
//!
//! `GET /api/realtime/events` needs `realtime.view`, which only an `Admin`
//! in a dashboard session holds. The stream sends, in order:
//!
//! - `ready`: `{"sequence": n}`, the bus sequence when the subscription
//!   started. Load the snapshot after this arrives.
//! - `attendance_updated`, `spoof_alert`, `sync_exception_parked`,
//!   `sync_exception_resolved`: the JSON [`super::bus::Envelope`]
//!   (`sequence`, `published_at`, `type`, `payload`).
//! - `resync`: `{"skipped": n}` when this client fell too far behind. The
//!   stream then ends. Reconnect and reload the snapshot.
//! - `session_ended`: `{}` when a periodic re-check finds the session
//!   revoked, expired, or no longer allowed. The stream then ends. Do not
//!   reconnect without signing in again.
//!
//! Keep-alive comments flow every [`StreamSettings::keep_alive`]. The
//! session re-check reads the database without extending the idle deadline,
//! so an open stream alone does not keep a dashboard session alive.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::Stream;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::{Instant, Interval, MissedTickBehavior};
use uuid::Uuid;

use super::bus::{Received, StreamSettings, Subscription};
use crate::app::AppState;
use crate::auth::rbac::{self, Permission, PermissionOverrides};
use crate::auth::{Require, perm};
use crate::auth::{RolePreset, SessionKind};

/// Permission the stream and snapshot need.
pub const STREAM_PERMISSION: Permission = Permission::RealtimeView;

/// `GET /api/realtime/events`.
pub async fn events(
    State(state): State<AppState>,
    Require(session, _): Require<perm::RealtimeView>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let bus = &state.realtime;
    // Subscribe before reading the sequence, so nothing published after the
    // `ready` sequence can be missed.
    let subscription = bus.subscribe();
    let ready_sequence = bus.sequence();
    let settings = bus.settings();
    tracing::info!(
        operator_id = %session.operator.id,
        subscribers = bus.subscriber_count(),
        "realtime stream opened"
    );
    let stream = event_stream(
        subscription,
        state.pool.clone(),
        session.session_id,
        ready_sequence,
        settings,
    );
    Sse::new(stream).keep_alive(KeepAlive::new().interval(settings.keep_alive))
}

struct StreamState {
    subscription: Subscription,
    pool: PgPool,
    session_id: Uuid,
    revalidate: Interval,
    ready_sequence: Option<u64>,
    finished: bool,
}

fn control(name: &'static str, data: Value) -> Event {
    Event::default().event(name).data(data.to_string())
}

fn event_stream(
    subscription: Subscription,
    pool: PgPool,
    session_id: Uuid,
    ready_sequence: u64,
    settings: StreamSettings,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let period = settings.revalidate_every.max(Duration::from_millis(10));
    let mut revalidate = tokio::time::interval_at(Instant::now() + period, period);
    revalidate.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let state = StreamState {
        subscription,
        pool,
        session_id,
        revalidate,
        ready_sequence: Some(ready_sequence),
        finished: false,
    };
    futures_util::stream::unfold(state, |mut st| async move {
        let event = next_event(&mut st).await?;
        Some((Ok(event), st))
    })
}

/// The next SSE event, or `None` to end the stream.
async fn next_event(st: &mut StreamState) -> Option<Event> {
    if st.finished {
        return None;
    }
    if let Some(sequence) = st.ready_sequence.take() {
        return Some(control("ready", json!({ "sequence": sequence })));
    }
    loop {
        tokio::select! {
            received = st.subscription.recv() => match received {
                Received::Event(published) => {
                    return Some(
                        Event::default()
                            .event(published.envelope.event.name())
                            .id(published.envelope.sequence.to_string())
                            .data(published.json.as_str()),
                    );
                }
                Received::Lagged(skipped) => {
                    tracing::info!(%st.session_id, skipped, "realtime stream lagged; asking client to resync");
                    st.finished = true;
                    return Some(control("resync", json!({ "skipped": skipped })));
                }
                Received::Closed => return None,
            },
            _ = st.revalidate.tick() => match still_allowed(&st.pool, st.session_id).await {
                Ok(true) => continue,
                Ok(false) => {
                    tracing::info!(%st.session_id, "realtime stream session ended");
                    st.finished = true;
                    return Some(control("session_ended", json!({})));
                }
                Err(err) => {
                    // Fail closed. The client reconnects and is checked again.
                    tracing::warn!(%st.session_id, %err, "realtime stream session check failed");
                    return None;
                }
            },
        }
    }
}

/// Whether `session_id` is still live and may use [`STREAM_PERMISSION`].
/// Unlike [`crate::auth::session::validate`] it never extends the idle
/// deadline.
pub async fn still_allowed(pool: &PgPool, session_id: Uuid) -> Result<bool, sqlx::Error> {
    let row: Option<(String, Option<Uuid>, String, Value)> = sqlx::query_as(
        "SELECT s.session_kind, s.kiosk_id, o.role_preset, o.permissions
         FROM sessions AS s
         JOIN operators AS o ON o.id = s.operator_id
         WHERE s.id = $1
           AND o.is_active
           AND s.revoked_at IS NULL
           AND s.idle_expires_at > now()
           AND s.absolute_expires_at > now()",
    )
    .bind(session_id)
    .fetch_optional(pool)
    .await?;
    let Some((session_kind, kiosk_id, role_preset, stored)) = row else {
        return Ok(false);
    };
    let Some(preset) = RolePreset::from_db(&role_preset) else {
        return Ok(false);
    };
    let kind = match (session_kind.as_str(), kiosk_id) {
        ("dashboard", None) => SessionKind::Dashboard,
        (_, Some(id)) => SessionKind::Kiosk(id),
        _ => return Ok(false),
    };
    let permissions = rbac::for_session(
        rbac::resolve(preset, &PermissionOverrides::from_stored(&stored)),
        kind,
    );
    Ok(permissions.contains(STREAM_PERMISSION))
}
