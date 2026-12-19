//! Live `Admin` dashboard feed (FR-008, NFR-002, NFR-003).
//!
//! - [`bus`]: the in-process [`RealtimeBus`] stored in
//!   [`crate::AppState::realtime`]. Publishers call
//!   [`RealtimeBus::publish`] (or a `publish_*` helper that loads the payload)
//!   after their transaction commits.
//! - [`events`]: the PII-safe [`RealtimeEvent`] payloads and loaders.
//! - [`snapshot`]: today's state for first load and reconnects.
//! - [`stream`]: the SSE stream.
//!
//! Routes, both needing `realtime.view` (an `Admin` in a dashboard session).
//! A missing session answers HTTP 401 and a missing permission HTTP 403:
//!
//! - `GET /api/realtime/snapshot`: [`RealtimeSnapshot`] as JSON.
//! - `GET /api/realtime/events`: `text/event-stream` (see [`stream`]).

pub mod bus;
pub mod events;
pub mod snapshot;
pub mod stream;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};

pub use bus::{Envelope, RealtimeBus, RealtimeEvent, StreamSettings};
pub use events::{
    AttendanceChange, AttendanceRecordView, AttendanceUpdated, Headcount, OperationalDay,
    SpoofAlert, SyncExceptionParked, SyncExceptionResolved,
};
pub use snapshot::RealtimeSnapshot;

use crate::app::AppState;
use crate::auth::{Require, perm};
use crate::error::AppError;

/// Path of the SSE stream.
pub const EVENTS_PATH: &str = "/api/realtime/events";
/// Path of the initial snapshot.
pub const SNAPSHOT_PATH: &str = "/api/realtime/snapshot";

/// Routes mounted under the application router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(EVENTS_PATH, get(stream::events))
        .route(SNAPSHOT_PATH, get(get_snapshot))
}

async fn get_snapshot(
    State(state): State<AppState>,
    _: Require<perm::RealtimeView>,
) -> Result<Json<RealtimeSnapshot>, AppError> {
    Ok(Json(snapshot::load(&state.pool, &state.realtime).await?))
}
