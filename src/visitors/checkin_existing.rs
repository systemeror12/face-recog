//! Returning `Visitor` check-in with fresh visit details (FR-006, FR-012,
//! FR-4 D4).
//!
//! `POST /api/kiosks/current/visitors/check-in`, after a [`super::search`]
//! picked the `Visitor`:
//!
//! ```json
//! {
//!   "person_id": "from the search",
//!   "visit_purpose": "Enrollment inquiry", "visit_host": "Registrar office",
//!   "pass_no": "V-014",
//!   "confirm_duplicate": false,
//!   "username": "optional", "password": "or pin, when Unattended", "pin": "6 digits"
//! }
//! ```
//!
//! See [`super`] for the response and refusals. An earlier open visit is
//! marked `missed_checkout` and reported in `guard_notice`, as for a scan.

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{
    Visit, VisitInput, VisitorCheckIn, VisitorEntry, VisitorEntryError, VisitorRecord, commit,
    record_visit_in,
};
use crate::app::AppState;
use crate::attendance::manual_checkin::GuardAuthority;
use crate::attendance::manual_lookup::{self, RecentDuplicate};
use crate::attendance::{AttendanceError, lock_person};
use crate::auth::{AuthSession, ReauthRequest};
use crate::error::AppError;
use crate::kiosks::control::RailAction;

/// Path of the returning `Visitor` check-in endpoint.
pub const CHECK_IN_PATH: &str = "/api/kiosks/current/visitors/check-in";
/// `audit_log.action` for a returning `Visitor` check-in.
pub const AUDIT_ACTION: &str = "visitor.check_in";

/// What [`checkin_existing_in`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum ExistingOutcome {
    /// Written, not yet committed.
    Recorded(Box<VisitorRecord>),
    /// Inside the cooldown and not allowed. Nothing was written.
    Duplicate(RecentDuplicate),
}

/// Checks an active returning `Visitor` in inside the caller's transaction,
/// with their pass and `Audit Log` entry. `allow_duplicate` records inside the
/// per-person cooldown. Roll back on an error.
pub async fn checkin_existing_in(
    tx: &mut Transaction<'_, Postgres>,
    person_id: Uuid,
    allow_duplicate: bool,
    entry: &VisitorEntry<'_>,
) -> Result<ExistingOutcome, VisitorEntryError> {
    lock_person(tx, person_id).await?;
    let person_type: Option<String> =
        sqlx::query_scalar("SELECT person_type FROM people WHERE id = $1")
            .bind(person_id)
            .fetch_optional(&mut **tx)
            .await?;
    match person_type.as_deref() {
        None => return Err(AttendanceError::PersonNotFound.into()),
        Some("visitor") => {}
        Some(_) => return Err(VisitorEntryError::NotAVisitor),
    }
    let duplicate = manual_lookup::recent_duplicates(tx, &[person_id], entry.recorded_at)
        .await?
        .remove(&person_id);
    if let Some(duplicate) = duplicate {
        let last_recorded_at = duplicate.last_recorded_at;
        if entry.recorded_at < last_recorded_at {
            return Err(AttendanceError::OutOfOrder { last_recorded_at }.into());
        }
        if !allow_duplicate {
            return Ok(ExistingOutcome::Duplicate(duplicate));
        }
    }
    let record = record_visit_in(tx, person_id, false, duplicate, entry).await?;
    Ok(ExistingOutcome::Recorded(Box::new(record)))
}

/// Returning check-in body. See the module docs for the JSON shape.
#[derive(Clone, Deserialize)]
pub struct CheckInRequest {
    pub person_id: Uuid,
    #[serde(flatten)]
    pub visit: VisitInput,
    /// The `Guard` saw the duplicate warning and wants to record anyway.
    #[serde(default)]
    pub confirm_duplicate: bool,
    #[serde(flatten)]
    pub reauth: ReauthRequest,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(CHECK_IN_PATH, post(check_in_handler))
}

async fn check_in_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<CheckInRequest>,
) -> Result<VisitorCheckIn, AppError> {
    let visit = Visit::new(&body.visit)?;
    let authority = GuardAuthority::authorize(
        &state.pool,
        &session,
        RailAction::VisitorRegister,
        &body.reauth,
    )
    .await?;
    let mut tx = state.pool.begin().await?;
    let mode = authority.lock_kiosk(&mut tx).await?;
    // Take the time under the Person lock, so a scan that commits while this
    // one waits is never later than this entry.
    lock_person(&mut tx, body.person_id).await?;
    let entry = VisitorEntry::live(&authority, mode, &visit);
    // Returning without a commit drops the transaction, which rolls it back.
    match checkin_existing_in(&mut tx, body.person_id, body.confirm_duplicate, &entry).await {
        Ok(ExistingOutcome::Recorded(record)) => {
            commit(&state, tx, &authority, &visit, *record).await
        }
        Ok(ExistingOutcome::Duplicate(duplicate)) => {
            Ok(VisitorCheckIn::NeedsConfirmation(duplicate))
        }
        Err(err) => VisitorCheckIn::refused(err),
    }
}
