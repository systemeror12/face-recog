//! Parking a queued entry as an Offline Sync Exception (FR-010, NFR-004,
//! NFR-005).

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::types::Json;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use super::{FailureCode, QueuedEntry, QueuedPayload, RejectionCode};
use crate::audit::{self, AuditActor, AuditEntry};
use crate::error::AppError;

/// `audit_log.action` for a parked entry.
pub const AUDIT_ACTION_PARK: &str = "offline_sync.exception_parked";
/// `audit_log.entity_type` for Offline Sync Exceptions.
pub const AUDIT_ENTITY_TYPE: &str = "offline_sync_exception";

/// Why an entry could not be recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: FailureCode,
    /// Text for the `Guard` or `Admin`, stored in `failure_detail`. It names
    /// nobody and repeats nothing from the payload.
    pub detail: String,
}

impl Failure {
    pub fn new(code: FailureCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

impl From<FailureCode> for Failure {
    fn from(code: FailureCode) -> Self {
        Self::new(code, code.message())
    }
}

/// What [`park_in`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParkOutcome {
    /// Written, not yet committed, with this exception id.
    Parked(Uuid),
    /// The entry holds an `LRN` under another type. Nothing was written.
    Refused(RejectionCode),
}

/// Parks `entry` for `kiosk_id` with its `Audit Log` entry, inside the
/// caller's transaction. `operator_id` is the authenticated `Operator` and
/// becomes the `Audit Log` actor.
///
/// The caller commits, then calls
/// [`crate::realtime::RealtimeBus::publish_sync_exception_parked`]. The entry
/// must not be parked already: one `(kiosk_id, client_entry_id)` parks once.
pub async fn park_in(
    tx: &mut Transaction<'_, Postgres>,
    kiosk_id: Uuid,
    operator_id: Uuid,
    entry: &QueuedEntry,
    received_at: DateTime<Utc>,
    failure: &Failure,
) -> Result<ParkOutcome, AppError> {
    if holds_stored_lrn(tx, &entry.payload).await? {
        return Ok(ParkOutcome::Refused(RejectionCode::LrnNotAllowed));
    }
    let entry_kind = entry.payload.entry_kind();
    let exception_id: Uuid = sqlx::query_scalar(
        "INSERT INTO offline_sync_exceptions
             (kiosk_id, client_entry_id, entry_kind, queued_at, received_at,
              queued_by_operator_id, payload, failure_code, failure_detail)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         RETURNING id",
    )
    .bind(kiosk_id)
    .bind(entry.client_entry_id)
    .bind(entry_kind.as_db_str())
    .bind(entry.queued_at)
    .bind(received_at)
    .bind(entry.queued_by_operator_id)
    .bind(Json(&entry.payload))
    .bind(failure.code.as_db_str())
    .bind(&failure.detail)
    .fetch_one(&mut **tx)
    .await?;
    // The payload can hold a name and contact number, so it stays out of the
    // append-only log.
    audit::append(
        tx,
        &AuditEntry::new(
            AuditActor::Operator(operator_id),
            AUDIT_ACTION_PARK,
            AUDIT_ENTITY_TYPE,
            format!("Offline entry not recorded: {}", failure.code.message()),
        )
        .entity_id(exception_id.to_string())
        .before(json!({ "status": null }))
        .after(json!({
            "status": "pending",
            "kiosk_id": kiosk_id,
            "client_entry_id": entry.client_entry_id,
            "entry_kind": entry_kind,
            "queued_at": entry.queued_at,
            "queued_by_operator_id": entry.queued_by_operator_id,
            "failure_code": failure.code,
        })),
    )
    .await
    .map_err(|err| AppError::Internal(err.into()))?;
    Ok(ParkOutcome::Parked(exception_id))
}

/// Whether the payload holds a number that is some `Person`'s `LRN`, for
/// example one typed as a `STUDENT_NO`.
pub(super) async fn holds_stored_lrn(
    conn: &mut PgConnection,
    payload: &QueuedPayload,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM person_identifiers
             WHERE identifier_type = 'LRN' AND identifier_value = ANY($1))",
    )
    .bind(payload.lrn_candidates())
    .fetch_one(conn)
    .await
}
