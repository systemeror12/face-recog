//! Chronological, idempotent replay of a `Kiosk`'s offline queue (FR-008,
//! FR-010, NFR-002, NFR-004, NFR-005, FR-3 D1 to D3).
//!
//! `POST /api/kiosks/current/offline-replay`, from the `Kiosk` browser's own
//! session. The browser calls it by itself when the connection returns, so it
//! never asks for re-authentication, also on an `Unattended` `Kiosk`. The
//! session's `Operator` must hold `kiosk.manual_check_in` for a batch with
//! manual entries and `kiosk.visitor_register` for one with walk-ins.
//!
//! Request body ([`ReplayRequest`]), at most [`MAX_BATCH_ENTRIES`] entries:
//!
//! ```json
//! {
//!   "client_sent_at": "the Kiosk clock when it sends this request",
//!   "entries": [
//!     {
//!       "client_entry_id": "UUID generated when queued",
//!       "kind": "manual_check_in",
//!       "queued_at": "the Kiosk clock when captured",
//!       "queued_by_operator_id": "optional",
//!       "mode": "auto | check_in | check_out",
//!       "identifier_type": "STUDENT_NO | EMPLOYEE_NO | PASS_NO, optional for a typed QR",
//!       "identifier_value": "2026-00142 | STUDENT_NO:2026-00142",
//!       "reason": "biometric_opt_out | scan_fallback | offline_capture (default) | other",
//!       "note": "required when reason is other, else optional"
//!     },
//!     {
//!       "client_entry_id": "...", "kind": "walk_in_visitor", "queued_at": "...",
//!       "mode": "auto",
//!       "given_name": "Cara", "middle_name": null, "family_name": "Reyes",
//!       "name_suffix": null, "contact_number": "09171234567",
//!       "is_minor": false, "sex": "female | male, optional",
//!       "visit_purpose": "Enrollment inquiry", "visit_host": "Registrar office",
//!       "pass_no": "V-014"
//!     }
//!   ]
//! }
//! ```
//!
//! HTTP 200 returns a [`ReplayResponse`] with one [`EntryResult`] per entry,
//! in the order they were replayed. Entries that could not be read come last:
//!
//! ```json
//! {
//!   "received_at": "...",
//!   "results": [{
//!     "index": 0, "client_entry_id": "...",
//!     "status": "synced | already_synced | parked | already_parked | rejected",
//!     "outcome": "checked_in | checked_out, when synced",
//!     "record_id": "when synced", "exception_id": "when parked",
//!     "failure_code": "when parked or rejected", "message": "when parked or rejected"
//!   }]
//! }
//! ```
//!
//! Every result is final, so the `Kiosk` clears each listed entry from its
//! queue. A `rejected` entry is stored nowhere ([`super::RejectionCode`]), so
//! the `Kiosk` tells the `Guard` first. Sending it again gives the same answer.
//!
//! Any other status settles nothing for the entries of the request. The
//! `Kiosk` keeps the batch and sends it again, and entries that did commit
//! come back as `already_synced` or `already_parked`:
//!
//! - 401 `unauthorized`: the `Kiosk` session ended. Activate the `Kiosk` again.
//! - 403 `forbidden`: a dashboard session, or a missing permission. Nothing
//!   was written.
//! - 422: no `client_sent_at` or too many entries. Nothing was written.
//!
//! # Rules
//!
//! - Entries replay in `queued_at` order, then `client_entry_id` order. A
//!   `Kiosk` with more than one batch sends the oldest first, one at a time.
//! - Each entry runs in its own transaction, so a parked entry never undoes
//!   another one. That transaction also writes the receipt or the exception
//!   keyed by `(kiosk_id, client_entry_id)`, which makes a retry safe.
//! - The captured time and mode decide the check-in or check-out, with the
//!   same rules as a live entry. A conflict with what is already recorded
//!   parks the entry and leaves the record alone.
//! - A captured time that cannot be trusted parks the entry: see
//!   [`check_clock`].
//!
//! # Reuse
//!
//! [`apply_in`] records one [`QueuedEntry`] in the caller's transaction, with
//! or without a known `Person`, for resolving a parked entry.

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, Postgres, Transaction};
use uuid::Uuid;

use super::park::{self, Failure, ParkOutcome};
use super::{FailureCode, QueuedEntry, QueuedManual, QueuedPayload, QueuedVisitor, RejectionCode};
use crate::app::AppState;
use crate::attendance::manual_checkin::{
    ManualEntry, ManualEntryError, ManualOutcome, ManualReason, record_manual_in,
};
use crate::attendance::manual_lookup::{self, LookupQuery, LookupResult};
use crate::attendance::{AttendanceError, GuardNotice, ScanOutcome, publish_outcome};
use crate::auth::AuthSession;
use crate::error::AppError;
use crate::kiosks::control;
use crate::visitors::checkin_existing::{ExistingOutcome, checkin_existing_in};
use crate::visitors::register_walkin::{NewVisitor, register_walkin_in};
use crate::visitors::{Visit, VisitorEntry, VisitorEntryError};

/// Path of the offline replay endpoint.
pub const REPLAY_PATH: &str = "/api/kiosks/current/offline-replay";
/// Most entries one request may carry.
pub const MAX_BATCH_ENTRIES: usize = 200;
pub const BATCH_TOO_LARGE_MESSAGE: &str = "Send at most 200 queued entries at a time.";

/// How far a `Kiosk` clock may be off before its entries are parked
/// (FR-3 D3). Exactly this much is still accepted.
pub const MAX_CLOCK_SKEW: TimeDelta = TimeDelta::minutes(5);
/// Oldest entry that can be a real outage. Older means the `Kiosk` clock was
/// wrong at capture, for example reset to 1970 by a flat battery.
pub const MAX_QUEUE_AGE: TimeDelta = TimeDelta::days(7);

// ---------------------------------------------------------------------------
// Clock
// ---------------------------------------------------------------------------

/// Decides whether the captured time of an entry can be trusted.
///
/// An offline entry is normally in the past, by as long as the outage lasted,
/// so its age alone says nothing about the clock. Three separate checks do:
///
/// 1. `client_sent_at` is the `Kiosk` clock at the moment of sending, so it
///    must be within [`MAX_CLOCK_SKEW`] of the server's `received_at`, either
///    way. If not, the clock is wrong and every entry in the batch is suspect.
/// 2. `queued_at` must not be more than [`MAX_CLOCK_SKEW`] after
///    `received_at`. The clock was ahead at capture and corrected since.
/// 3. `queued_at` must not be more than [`MAX_QUEUE_AGE`] before
///    `received_at`.
pub fn check_clock(
    queued_at: DateTime<Utc>,
    client_sent_at: DateTime<Utc>,
    received_at: DateTime<Utc>,
) -> Result<(), Failure> {
    let skewed = |detail: &str| Err(Failure::new(FailureCode::ClockSkew, detail));
    if (client_sent_at - received_at).abs() > MAX_CLOCK_SKEW {
        skewed("The Kiosk clock is more than 5 minutes off the server clock.")
    } else if queued_at - received_at > MAX_CLOCK_SKEW {
        skewed("The entry was captured more than 5 minutes in the future.")
    } else if received_at - queued_at > MAX_QUEUE_AGE {
        skewed("The entry was captured more than 7 days ago.")
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Transaction step
// ---------------------------------------------------------------------------

/// How to record a queued entry with [`apply_in`].
#[derive(Clone)]
pub struct Application<'a> {
    /// The `Kiosk` that captured the entry.
    pub kiosk_id: Uuid,
    /// The authenticated `Operator`, recorded on the `Attendance Record` and
    /// as the `Audit Log` actor.
    pub operator_id: Uuid,
    pub entry: &'a QueuedEntry,
    /// The `Person` to record. `None` finds them by the queued identifier, or
    /// registers the queued walk-in `Visitor`.
    pub person_id: Option<Uuid>,
    /// JSON object added to the `Audit Log` after state. Must not hold a name
    /// or an identifier.
    pub audit_context: Value,
}

/// Why [`apply_in`] recorded nothing.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// The entry cannot be recorded as it is. Park it, or keep it parked.
    #[error("entry not recorded: {}", .0.code.as_db_str())]
    Failed(Failure),
    /// The server failed. Roll back and try again later.
    #[error(transparent)]
    Server(#[from] AppError),
}

impl From<Failure> for ApplyError {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

impl From<FailureCode> for ApplyError {
    fn from(code: FailureCode) -> Self {
        Self::Failed(code.into())
    }
}

impl From<sqlx::Error> for ApplyError {
    fn from(err: sqlx::Error) -> Self {
        Self::Server(err.into())
    }
}

impl From<AttendanceError> for ApplyError {
    fn from(err: AttendanceError) -> Self {
        match err {
            AttendanceError::PersonNotFound => FailureCode::PersonNotFound.into(),
            AttendanceError::PersonNotActive => FailureCode::PersonNotActive.into(),
            AttendanceError::OutOfOrder { .. } => FailureCode::OutOfOrder.into(),
            AttendanceError::Database(err) => err.into(),
        }
    }
}

/// A field the live endpoints would refuse with HTTP 422.
fn invalid(err: AppError) -> ApplyError {
    match err {
        AppError::Validation(message) => Failure::new(FailureCode::InvalidEntry, message).into(),
        err => ApplyError::Server(err),
    }
}

/// Records `application` as an `offline_queued` `Attendance Record` with its
/// `Audit Log` entry, at the captured time and in the captured mode, inside
/// the caller's transaction. The caller commits, then calls
/// [`publish_outcome`].
///
/// On [`ApplyError::Failed`] every write of this step is undone and `tx`
/// stays usable, so the caller can park the entry in the same transaction.
/// It checks neither the clock nor whether the entry was replayed before.
pub async fn apply_in(
    tx: &mut Transaction<'_, Postgres>,
    application: &Application<'_>,
) -> Result<ScanOutcome, ApplyError> {
    match &application.entry.payload {
        QueuedPayload::ManualCheckIn(manual) => {
            let mut step = tx.begin().await?;
            let recorded = apply_manual(&mut step, application, manual).await;
            finish(step, recorded).await
        }
        QueuedPayload::WalkInVisitor(visitor) => {
            let visit = Visit::new(&visitor.visit_input()).map_err(invalid)?;
            let person_id = match application.person_id {
                Some(person_id) => person_id,
                None => {
                    let newcomer = NewVisitor::new(&visitor.visitor_input()).map_err(invalid)?;
                    let entry = visitor_entry(application, visitor, &visit);
                    let mut step = tx.begin().await?;
                    match register_walkin_in(&mut step, &newcomer, &entry).await {
                        // The server knows this Visitor already. Undo the
                        // attempt and check them in instead.
                        Err(VisitorEntryError::AlreadyRegistered { person_id }) => {
                            step.rollback().await?;
                            person_id
                        }
                        recorded => {
                            let recorded = recorded.map(|record| record.outcome);
                            return finish(step, recorded.map_err(ApplyError::from)).await;
                        }
                    }
                }
            };
            let entry = visitor_entry(application, visitor, &visit);
            let mut step = tx.begin().await?;
            let recorded = apply_returning(&mut step, person_id, &entry).await;
            finish(step, recorded).await
        }
    }
}

/// Keeps or undoes the writes of one attempt.
async fn finish(
    step: Transaction<'_, Postgres>,
    recorded: Result<ScanOutcome, ApplyError>,
) -> Result<ScanOutcome, ApplyError> {
    if recorded.is_ok() {
        step.commit().await?;
    } else {
        step.rollback().await?;
    }
    recorded
}

async fn apply_manual(
    tx: &mut Transaction<'_, Postgres>,
    application: &Application<'_>,
    manual: &QueuedManual,
) -> Result<ScanOutcome, ApplyError> {
    let entry = application.entry;
    let reason = ManualReason::new(manual.reason, manual.note.as_deref()).map_err(invalid)?;
    let person_id = match application.person_id {
        Some(person_id) => person_id,
        None => find_person(tx, manual, entry.queued_at).await?,
    };
    let recorded = record_manual_in(
        tx,
        &ManualEntry {
            person_id,
            kiosk_id: application.kiosk_id,
            mode: manual.mode,
            recorded_at: entry.queued_at,
            operator_id: application.operator_id,
            reason: &reason,
            allow_duplicate: false,
            offline_queued: true,
            audit_context: application.audit_context.clone(),
        },
    )
    .await
    .map_err(|err| match err {
        ManualEntryError::Attendance(err) => err.into(),
        ManualEntryError::Audit(err) => ApplyError::Server(AppError::Internal(err.into())),
    })?;
    match recorded {
        ManualOutcome::Recorded(record) => {
            refuse_ending_other_kiosk_session(tx, application.kiosk_id, &record.outcome).await?;
            Ok(record.outcome)
        }
        ManualOutcome::Duplicate(_) => Err(FailureCode::DuplicateCheckIn.into()),
        ManualOutcome::NoActiveCheckIn => Err(FailureCode::NoActiveCheckIn.into()),
    }
}

/// The one active `Person` with the queued identifier. Never searches names
/// or `LRN`s.
async fn find_person(
    conn: &mut PgConnection,
    manual: &QueuedManual,
    queued_at: DateTime<Utc>,
) -> Result<Uuid, ApplyError> {
    let Some(identifier_type) = manual.identifier_type else {
        return Err(Failure::new(
            FailureCode::InvalidEntry,
            RejectionCode::UnsupportedIdentifier.message(),
        )
        .into());
    };
    let typed = format!(
        "{}:{}",
        identifier_type.as_db_str(),
        manual.identifier_value
    );
    let query = LookupQuery::parse(&typed).map_err(invalid)?;
    match manual_lookup::search(conn, &query, queued_at).await? {
        LookupResult::Found { matches, .. } => match matches.as_slice() {
            [only] => Ok(only.person_id),
            _ => Err(FailureCode::AmbiguousIdentifier.into()),
        },
        LookupResult::Inactive { .. } => Err(FailureCode::PersonNotActive.into()),
        LookupResult::NotFound { .. } => Err(FailureCode::PersonNotFound.into()),
    }
}

impl From<VisitorEntryError> for ApplyError {
    fn from(err: VisitorEntryError) -> Self {
        match err {
            VisitorEntryError::Attendance(err) => err.into(),
            VisitorEntryError::NotAVisitor => FailureCode::NotAVisitor.into(),
            VisitorEntryError::PassNoInUse => FailureCode::PassNoInUse.into(),
            VisitorEntryError::AlreadyRegistered { .. } => Self::Server(AppError::Internal(
                anyhow::anyhow!("returning visitor check-in tried to register"),
            )),
            VisitorEntryError::Audit(err) => Self::Server(AppError::Internal(err.into())),
        }
    }
}

fn visitor_entry<'a>(
    application: &Application<'_>,
    visitor: &QueuedVisitor,
    visit: &'a Visit,
) -> VisitorEntry<'a> {
    VisitorEntry {
        kiosk_id: application.kiosk_id,
        kiosk_mode: visitor.mode,
        recorded_at: application.entry.queued_at,
        operator_id: application.operator_id,
        visit,
        offline_queued: true,
        audit_context: application.audit_context.clone(),
    }
}

async fn apply_returning(
    tx: &mut Transaction<'_, Postgres>,
    person_id: Uuid,
    entry: &VisitorEntry<'_>,
) -> Result<ScanOutcome, ApplyError> {
    match checkin_existing_in(tx, person_id, false, entry).await? {
        ExistingOutcome::Recorded(record) => {
            refuse_ending_other_kiosk_session(tx, entry.kiosk_id, &record.outcome).await?;
            Ok(record.outcome)
        }
        ExistingOutcome::Duplicate(_) => Err(FailureCode::DuplicateCheckIn.into()),
    }
}

/// Refuses a check-in that marked another `Kiosk`'s session from the same
/// operational day `missed_checkout`. A live check-in may do that in front of
/// a `Guard`, but a replay must not overwrite what another `Kiosk` recorded
/// (FR-3 D3). A session left open on an earlier day is a real missed checkout.
async fn refuse_ending_other_kiosk_session(
    conn: &mut PgConnection,
    kiosk_id: Uuid,
    outcome: &ScanOutcome,
) -> Result<(), ApplyError> {
    let ScanOutcome::CheckedIn {
        session,
        guard_notice:
            Some(GuardNotice::MissedCheckoutMarked {
                record_id,
                attendance_date,
                ..
            }),
    } = outcome
    else {
        return Ok(());
    };
    if *attendance_date != session.attendance_date {
        return Ok(());
    }
    let elsewhere: bool = sqlx::query_scalar(
        "SELECT check_in_kiosk_id IS DISTINCT FROM $2 FROM attendance_records WHERE id = $1",
    )
    .bind(record_id)
    .bind(kiosk_id)
    .fetch_one(conn)
    .await?;
    if elsewhere {
        Err(FailureCode::OpenSessionElsewhere.into())
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Batch
// ---------------------------------------------------------------------------

/// Replay body. Entries stay raw here, so one unreadable entry never fails
/// the batch. It has no `Debug`, because entries are personal data.
#[derive(Clone, Deserialize)]
pub struct ReplayRequest {
    pub client_sent_at: DateTime<Utc>,
    pub entries: Vec<Value>,
}

/// What happened to one entry. Each is final.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryStatus {
    /// Recorded by this request.
    Synced,
    /// Recorded by an earlier request.
    AlreadySynced,
    /// Parked by this request as an Offline Sync Exception.
    Parked,
    /// Parked by an earlier request, whether or not it was resolved since.
    AlreadyParked,
    /// Refused and stored nowhere.
    Rejected,
}

/// What a synced entry recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryOutcome {
    CheckedIn,
    CheckedOut,
}

impl EntryOutcome {
    const fn as_db_str(self) -> &'static str {
        match self {
            Self::CheckedIn => "checked_in",
            Self::CheckedOut => "checked_out",
        }
    }
}

/// Result of one entry. It names no `Person` and repeats no payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EntryResult {
    /// Position in the request's `entries`.
    pub index: usize,
    /// `null` only for a `malformed_entry` without a readable id.
    pub client_entry_id: Option<Uuid>,
    pub status: EntryStatus,
    pub outcome: Option<EntryOutcome>,
    pub record_id: Option<Uuid>,
    pub exception_id: Option<Uuid>,
    /// A [`FailureCode`] when parked, or a [`RejectionCode`] when rejected.
    pub failure_code: Option<&'static str>,
    pub message: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayResponse {
    /// The server clock the entries were checked against.
    pub received_at: DateTime<Utc>,
    pub results: Vec<EntryResult>,
}

/// How one entry ended, before it becomes an [`EntryResult`].
enum Settled {
    Synced {
        again: bool,
        record_id: Uuid,
        outcome: EntryOutcome,
    },
    Parked {
        again: bool,
        exception_id: Uuid,
        code: FailureCode,
    },
    Rejected(RejectionCode),
}

impl Settled {
    fn into_result(self, index: usize, client_entry_id: Option<Uuid>) -> EntryResult {
        let blank = EntryResult {
            index,
            client_entry_id,
            status: EntryStatus::Rejected,
            outcome: None,
            record_id: None,
            exception_id: None,
            failure_code: None,
            message: None,
        };
        match self {
            Self::Synced {
                again,
                record_id,
                outcome,
            } => EntryResult {
                status: if again {
                    EntryStatus::AlreadySynced
                } else {
                    EntryStatus::Synced
                },
                outcome: Some(outcome),
                record_id: Some(record_id),
                ..blank
            },
            Self::Parked {
                again,
                exception_id,
                code,
            } => EntryResult {
                status: if again {
                    EntryStatus::AlreadyParked
                } else {
                    EntryStatus::Parked
                },
                exception_id: Some(exception_id),
                failure_code: Some(code.as_db_str()),
                message: Some(code.message()),
                ..blank
            },
            Self::Rejected(code) => EntryResult {
                failure_code: Some(code.as_str()),
                message: Some(code.message()),
                ..blank
            },
        }
    }
}

/// Replays a batch for the `Kiosk` of `session`. `received_at` is the server
/// clock when the request arrived.
pub async fn replay(
    state: &AppState,
    session: &AuthSession,
    request: &ReplayRequest,
    received_at: DateTime<Utc>,
) -> Result<ReplayResponse, AppError> {
    let kiosk_id = control::kiosk_of(session)?;
    if request.entries.len() > MAX_BATCH_ENTRIES {
        return Err(AppError::Validation(BATCH_TOO_LARGE_MESSAGE));
    }

    let mut entries = Vec::with_capacity(request.entries.len());
    let mut rejected = Vec::new();
    for (index, raw) in request.entries.iter().enumerate() {
        match QueuedEntry::parse(raw) {
            Ok(entry) => entries.push((index, entry)),
            Err(code) => {
                tracing::warn!(%kiosk_id, index, code = code.as_str(), "offline entry rejected");
                let id = raw["client_entry_id"].as_str();
                let id = id.and_then(|id| Uuid::parse_str(id).ok());
                rejected.push(Settled::Rejected(code).into_result(index, id));
            }
        }
    }
    // Check the whole batch first, so a refused one writes nothing.
    for (_, entry) in &entries {
        session.require(entry.payload.permission())?;
    }
    entries.sort_by_key(|(_, entry)| (entry.queued_at, entry.client_entry_id));

    let mut results = Vec::with_capacity(request.entries.len());
    for (index, mut entry) in entries {
        let clock = check_clock(entry.queued_at, request.client_sent_at, received_at);
        let settled = settle(state, session, kiosk_id, &mut entry, clock, received_at).await?;
        results.push(settled.into_result(index, Some(entry.client_entry_id)));
    }
    results.append(&mut rejected);
    Ok(ReplayResponse {
        received_at,
        results,
    })
}

/// Records or parks one entry in its own transaction, unless an earlier
/// request already did, then pushes the realtime event.
async fn settle(
    state: &AppState,
    session: &AuthSession,
    kiosk_id: Uuid,
    entry: &mut QueuedEntry,
    clock: Result<(), Failure>,
    received_at: DateTime<Utc>,
) -> Result<Settled, AppError> {
    let mut tx = state.pool.begin().await?;
    lock_queue(&mut tx, session.session_id, kiosk_id).await?;
    if let Some(settled) = settled_before(&mut tx, kiosk_id, entry.client_entry_id).await? {
        return Ok(settled);
    }
    entry.queued_by_operator_id = known_operator(&mut tx, entry.queued_by_operator_id).await?;

    let operator_id = session.operator.id;
    let applied = match clock {
        Ok(()) => {
            let application = Application {
                kiosk_id,
                operator_id,
                entry,
                person_id: None,
                audit_context: json!({
                    "client_entry_id": entry.client_entry_id,
                    "queued_by_operator_id": entry.queued_by_operator_id,
                    "replayed_at": received_at,
                }),
            };
            apply_in(&mut tx, &application).await
        }
        Err(failure) => Err(failure.into()),
    };
    match applied {
        Ok(outcome) => {
            let (record_id, entry_outcome) = recorded(&outcome)?;
            sqlx::query(
                "INSERT INTO offline_replay_receipts
                     (kiosk_id, client_entry_id, outcome, attendance_record_id)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(kiosk_id)
            .bind(entry.client_entry_id)
            .bind(entry_outcome.as_db_str())
            .bind(record_id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            tracing::info!(%kiosk_id, %record_id, "offline entry synced");
            publish_outcome(&state.realtime, &state.pool, &outcome).await;
            Ok(Settled::Synced {
                again: false,
                record_id,
                outcome: entry_outcome,
            })
        }
        Err(ApplyError::Failed(failure)) => {
            let parked =
                park::park_in(&mut tx, kiosk_id, operator_id, entry, received_at, &failure).await?;
            let exception_id = match parked {
                ParkOutcome::Parked(exception_id) => exception_id,
                ParkOutcome::Refused(code) => {
                    tracing::warn!(%kiosk_id, code = code.as_str(), "offline entry rejected");
                    return Ok(Settled::Rejected(code));
                }
            };
            tx.commit().await?;
            tracing::info!(
                %kiosk_id, %exception_id, code = failure.code.as_db_str(), "offline entry parked"
            );
            state
                .realtime
                .publish_sync_exception_parked(&state.pool, exception_id)
                .await;
            Ok(Settled::Parked {
                again: false,
                exception_id,
                code: failure.code,
            })
        }
        Err(ApplyError::Server(err)) => Err(err),
    }
}

/// The `Attendance Record` a recorded outcome wrote, and how.
pub(super) fn recorded(outcome: &ScanOutcome) -> Result<(Uuid, EntryOutcome), AppError> {
    match outcome {
        ScanOutcome::CheckedIn { session, .. } => Ok((session.record_id, EntryOutcome::CheckedIn)),
        ScanOutcome::CheckedOut { session } => Ok((session.record_id, EntryOutcome::CheckedOut)),
        ScanOutcome::Cooldown { .. } | ScanOutcome::NoActiveCheckIn => Err(AppError::Internal(
            anyhow::anyhow!("recorded offline entry has no session"),
        )),
    }
}

/// First key of the two-key advisory lock on one `Kiosk`'s queue ("OFFQ").
const QUEUE_LOCK_NAMESPACE: i32 = 0x4F46_4651;

/// Locks the `Kiosk` row `FOR SHARE`, checks that the session is still live,
/// and takes the `Kiosk`'s queue lock, so two copies of one batch settle each
/// entry once. Taken before any `Person`, contact, or pass lock.
///
/// Unlike the Guard rail, it accepts an `Unattended` `Kiosk` without
/// re-authentication: a `Guard` captured these entries already (NFR-002).
async fn lock_queue(
    tx: &mut Transaction<'_, Postgres>,
    session_id: Uuid,
    kiosk_id: Uuid,
) -> Result<(), AppError> {
    let live: Option<bool> = sqlx::query_scalar(
        "SELECT EXISTS (
                    SELECT 1 FROM sessions AS s
                    WHERE s.id = $2 AND s.kiosk_id = k.id
                      AND s.revoked_at IS NULL
                      AND s.idle_expires_at > now()
                      AND s.absolute_expires_at > now())
         FROM kiosks AS k
         WHERE k.id = $1 AND k.is_active
         FOR SHARE OF k",
    )
    .bind(kiosk_id)
    .bind(session_id)
    .fetch_optional(&mut **tx)
    .await?;
    if !live.ok_or(AppError::NotFound)? {
        return Err(AppError::Unauthorized);
    }
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::text))")
        .bind(QUEUE_LOCK_NAMESPACE)
        .bind(kiosk_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// What an earlier request did with the entry. Call it under the queue lock.
async fn settled_before(
    conn: &mut PgConnection,
    kiosk_id: Uuid,
    client_entry_id: Uuid,
) -> Result<Option<Settled>, AppError> {
    let synced: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT attendance_record_id, outcome FROM offline_replay_receipts
         WHERE kiosk_id = $1 AND client_entry_id = $2",
    )
    .bind(kiosk_id)
    .bind(client_entry_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((record_id, outcome)) = synced {
        let outcome = if outcome == EntryOutcome::CheckedOut.as_db_str() {
            EntryOutcome::CheckedOut
        } else {
            EntryOutcome::CheckedIn
        };
        return Ok(Some(Settled::Synced {
            again: true,
            record_id,
            outcome,
        }));
    }
    let parked: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, failure_code FROM offline_sync_exceptions
         WHERE kiosk_id = $1 AND client_entry_id = $2",
    )
    .bind(kiosk_id)
    .bind(client_entry_id)
    .fetch_optional(&mut *conn)
    .await?;
    parked
        .map(|(exception_id, code)| {
            let code = FailureCode::from_db(&code).ok_or_else(|| {
                AppError::Internal(anyhow::anyhow!(
                    "sync exception has an unknown failure code"
                ))
            })?;
            Ok(Settled::Parked {
                again: true,
                exception_id,
                code,
            })
        })
        .transpose()
}

/// Drops a claimed `Operator` id that does not exist, so it cannot fail the
/// entry.
async fn known_operator(
    conn: &mut PgConnection,
    claimed: Option<Uuid>,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM operators WHERE id = $1")
        .bind(claimed)
        .fetch_optional(conn)
        .await
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(REPLAY_PATH, post(replay_handler))
}

async fn replay_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<ReplayRequest>,
) -> Result<Json<ReplayResponse>, AppError> {
    Ok(Json(replay(&state, &session, &body, Utc::now()).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn fr_010_clock_check_allows_a_long_outage_but_not_a_wrong_clock() {
        let now = Utc.with_ymd_and_hms(2026, 3, 10, 8, 0, 0).unwrap();
        let second = TimeDelta::seconds(1);
        let ok = |queued_at, sent_at| check_clock(queued_at, sent_at, now).is_ok();

        // The age of an entry is the outage, not skew.
        for age in [TimeDelta::zero(), TimeDelta::hours(15), MAX_QUEUE_AGE] {
            assert!(ok(now - age, now), "{age}");
        }
        assert!(!ok(now - MAX_QUEUE_AGE - second, now));
        assert!(!ok(Utc.timestamp_opt(0, 0).unwrap(), now));

        // The sending clock, ahead and behind, whatever the entry says.
        assert!(ok(now, now + MAX_CLOCK_SKEW));
        assert!(ok(now, now - MAX_CLOCK_SKEW));
        assert!(!ok(now, now + MAX_CLOCK_SKEW + second));
        assert!(!ok(now, now - MAX_CLOCK_SKEW - second));

        // A capture in the future.
        assert!(ok(now + MAX_CLOCK_SKEW, now));
        assert!(!ok(now + MAX_CLOCK_SKEW + second, now));
    }
}
