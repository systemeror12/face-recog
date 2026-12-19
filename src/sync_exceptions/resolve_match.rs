//! Resolving an Offline Sync Exception by matching it to an existing active
//! `Person` (FR-010, NFR-003, NFR-005, FR-3 D4).
//!
//! First `POST /api/sync-exceptions/people/lookup` finds the `Person`:
//!
//! ```json
//! {
//!   "query": "2026-00142 | PASS_NO:V-014 | Ana Santos",
//!   "username": "optional", "password": "or pin, on an Unattended Kiosk", "pin": "6 digits"
//! }
//! ```
//!
//! It is the `Manual Check-In` lookup ([`manual_lookup`]) with the same
//! response, for an `Admin`'s dashboard session as well as a `Kiosk` session.
//! An `LRN` is a search input only and no result carries one.
//! `recent_duplicate` is judged now, not at the captured time, so it says
//! nothing about whether the match will succeed.
//!
//! Then `POST /api/sync-exceptions/{exception_id}/match`:
//!
//! ```json
//! {
//!   "person_id": "from the lookup",
//!   "note": "optional, at most 1000 characters, without an LRN",
//!   "username": "optional", "password": "or pin, on an Unattended Kiosk", "pin": "6 digits"
//! }
//! ```
//!
//! It records the queued entry for that `Person`, whatever identifier was
//! typed. See [`super::resolve`] for the response and refusals. An archived or
//! inactive `Person` is HTTP 409 with `failure_code` `person_not_active` and
//! [`crate::attendance::NOT_ENROLLED_MESSAGE`]. A walk-in entry only matches a
//! `Visitor` (`not_a_visitor`).

use axum::extract::{Path, State};
use axum::routing::post;
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

use super::resolve::{Action, Actor, Recording, ResolveError, Resolved, Resolver, optional_note};
use crate::app::AppState;
use crate::attendance::manual_lookup::{self, LookupQuery, LookupRequest, LookupResult};
use crate::auth::{AuthSession, ReauthRequest};
use crate::error::AppError;

/// Path of the match endpoint.
pub const MATCH_PATH: &str = "/api/sync-exceptions/{exception_id}/match";
/// Path of the `Person` lookup for a match.
pub const LOOKUP_PATH: &str = "/api/sync-exceptions/people/lookup";
/// `audit_log.action` for a matched exception.
pub const AUDIT_ACTION: &str = "offline_sync.exception_matched";

/// Match body. See the module docs for the JSON shape.
#[derive(Debug, Clone, Deserialize)]
pub struct MatchRequest {
    pub person_id: Uuid,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(flatten)]
    pub reauth: ReauthRequest,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(LOOKUP_PATH, post(lookup_handler))
        .route(MATCH_PATH, post(match_handler))
}

async fn lookup_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<LookupRequest>,
) -> Result<Json<LookupResult>, AppError> {
    let query = LookupQuery::parse(&body.query)?;
    Actor::authorize(&state.pool, &session, &body.reauth).await?;
    let mut conn = state.pool.acquire().await?;
    let result = manual_lookup::search(&mut conn, &query, Utc::now()).await?;
    Ok(Json(result))
}

async fn match_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Path(exception_id): Path<Uuid>,
    Json(body): Json<MatchRequest>,
) -> Result<Json<Resolved>, ResolveError> {
    let note = optional_note(body.note.as_deref())?;
    let resolver = Resolver::begin(&state, &session, exception_id, &body.reauth).await?;
    let recording = Recording {
        action: Action::Match,
        person_id: Some(body.person_id),
        payload: resolver.payload()?,
        edited_fields: Vec::new(),
        note,
    };
    Ok(Json(resolver.record(recording).await?))
}
