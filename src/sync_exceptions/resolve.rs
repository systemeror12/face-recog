//! What the three Offline Sync Exception resolutions share (FR-010, NFR-002,
//! NFR-005, FR-3 D4).
//!
//! [`super::resolve_retry`], [`super::resolve_match`], and
//! [`super::resolve_dismiss`] each run from a `Kiosk` session, for that
//! `Kiosk`'s exceptions only, or from an `Admin`'s dashboard session, for any.
//! On a `Kiosk` the Guard rail rules apply ([`GuardAuthority`]): the acting
//! `Operator` needs `kiosk.manual_check_in`, and an `Unattended` `Kiosk` needs
//! `username` (optional) and `password` or `pin` in the body. A dashboard
//! ignores those fields. Recording a walk-in `Visitor` also needs
//! `kiosk.visitor_register`.
//!
//! HTTP 200 returns [`Resolved`]:
//!
//! ```json
//! {
//!   "exception": { "as in the list": "with resolution set" },
//!   "attendance": {
//!     "record_id": "...", "outcome": "checked_in | checked_out",
//!     "person_id": "...", "full_name": "Ana Santos",
//!     "recorded_at": "captured time", "attendance_date": "2026-03-10"
//!   },
//!   "audit_log_id": 42,
//!   "resolved_by": { "operator_id": "...", "username": "...", "reauth_method": null }
//! }
//! ```
//!
//! `attendance` is `null` for a dismissal. A refusal writes nothing and leaves
//! the exception as it was:
//!
//! - 409 [`ALREADY_RESOLVED_ERROR`]: someone settled it first. The body adds
//!   `status` and `resolved_at`.
//! - 409 [`NOT_RECORDED_ERROR`]: the entry still cannot be recorded. The body
//!   adds `failure_code`, a [`FailureCode`]. With `invalid_entry` the status is
//!   422 instead, because a field must be corrected.
//! - 422 with a [`RejectionCode`] as `error`, such as `lrn_not_allowed`.
//! - 422 `validation`: a bad note or reason, or missing re-authentication.
//! - 403 `forbidden`: another `Kiosk`'s exception, a dashboard session of
//!   anyone but an `Admin`, or a missing permission. 404 `not_found`: no such
//!   exception. 401 and 429 match [`crate::attendance::undo_http`].
//!
//! # Rules
//!
//! - One transaction locks the exception row, records the entry, settles the
//!   exception, and appends the `Audit Log` entries. Locks are taken in this
//!   order: the `Kiosk` row (`Kiosk` sessions only), the exception, then those
//!   of [`replay::apply_in`].
//! - The exception row stays the idempotency record of its `client_entry_id`.
//!   No receipt is written, so a late replay answers `already_parked`.
//! - The entry keeps its captured time and mode. An entry parked for
//!   `clock_skew` can be recorded once someone reviewed it, unless the time is
//!   in the future or more than 7 days old as seen when it arrived. Such an
//!   entry can only be dismissed.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::list::{ExceptionView, Scope};
use super::park::{AUDIT_ENTITY_TYPE, Failure};
use super::replay::{self, Application, ApplyError, EntryOutcome, check_clock};
use super::{FailureCode, QueuedEntry, QueuedPayload, RejectionCode, holds_lrn_like};
use crate::app::AppState;
use crate::attendance::manual_checkin::{GuardAuthority, NOTE_TOO_LONG_MESSAGE, RecordedBy};
use crate::attendance::{NOT_ENROLLED_MESSAGE, ScanOutcome, publish_outcome};
use crate::audit::{self, AuditActor, AuditEntry};
use crate::auth::{AuthSession, ReauthRequest, rbac};
use crate::error::AppError;
use crate::kiosks::control::{self, RailAction};
use crate::settings;

/// `error` code when the exception was settled before.
pub const ALREADY_RESOLVED_ERROR: &str = "already_resolved";
pub const ALREADY_RESOLVED_MESSAGE: &str = "This exception was already resolved or dismissed.";
/// `error` code when the entry still cannot be recorded.
pub const NOT_RECORDED_ERROR: &str = "entry_not_recorded";
/// Message for a note or reason that holds an `LRN` or could.
pub const NOTE_HOLDS_LRN_MESSAGE: &str = "Do not write an LRN or another 12-digit number here.";
/// Message for a note or reason with characters that cannot be stored.
pub const UNPRINTABLE_NOTE_MESSAGE: &str = "The text contains unreadable characters.";

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Why a resolution was refused. Nothing was written.
#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error(transparent)]
    App(#[from] AppError),
    #[error("sync exception is already {status}")]
    AlreadyResolved {
        status: String,
        resolved_at: Option<DateTime<Utc>>,
    },
    /// The entry still fails validation.
    #[error("entry not recorded: {}", .0.code.as_db_str())]
    NotRecorded(Failure),
    /// The edited entry may not be stored.
    #[error("edited entry refused: {}", .0.as_str())]
    Rejected(RejectionCode),
}

impl From<sqlx::Error> for ResolveError {
    fn from(err: sqlx::Error) -> Self {
        Self::App(err.into())
    }
}

impl From<ApplyError> for ResolveError {
    fn from(err: ApplyError) -> Self {
        match err {
            ApplyError::Failed(failure) => Self::NotRecorded(failure),
            ApplyError::Server(err) => Self::App(err),
        }
    }
}

impl IntoResponse for ResolveError {
    fn into_response(self) -> Response {
        let (status, body) = match self {
            Self::App(err) => return err.into_response(),
            Self::AlreadyResolved {
                status,
                resolved_at,
            } => (
                StatusCode::CONFLICT,
                json!({
                    "error": ALREADY_RESOLVED_ERROR,
                    "message": ALREADY_RESOLVED_MESSAGE,
                    "status": status,
                    "resolved_at": resolved_at,
                }),
            ),
            Self::NotRecorded(Failure { code, detail }) => (
                if code == FailureCode::InvalidEntry {
                    StatusCode::UNPROCESSABLE_ENTITY
                } else {
                    StatusCode::CONFLICT
                },
                json!({
                    "error": NOT_RECORDED_ERROR,
                    "message": if code == FailureCode::PersonNotActive {
                        NOT_ENROLLED_MESSAGE
                    } else {
                        detail.as_str()
                    },
                    "failure_code": code,
                }),
            ),
            Self::Rejected(code) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": code, "message": code.message() }),
            ),
        };
        (status, Json(body)).into_response()
    }
}

// ---------------------------------------------------------------------------
// Request checks
// ---------------------------------------------------------------------------

/// The trimmed optional note of a retry or match. A blank one is absent. It
/// goes into the append-only `Audit Log`, so it must not hold an `LRN`.
pub(super) fn optional_note(note: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(note) = note.map(str::trim).filter(|note| !note.is_empty()) else {
        return Ok(None);
    };
    if note.chars().count() > settings::MAX_REASON_CHARS {
        return Err(AppError::Validation(NOTE_TOO_LONG_MESSAGE));
    }
    check_audit_text(note)?;
    Ok(Some(note.to_owned()))
}

/// Refuses text the `Audit Log` must not or cannot keep.
pub(super) fn check_audit_text(text: &str) -> Result<(), AppError> {
    if text.contains('\0') {
        Err(AppError::Validation(UNPRINTABLE_NOTE_MESSAGE))
    } else if holds_lrn_like(text) {
        Err(AppError::Validation(NOTE_HOLDS_LRN_MESSAGE))
    } else {
        Ok(())
    }
}

/// The `Operator` behind a lookup or resolution.
pub(super) enum Actor {
    Guard(GuardAuthority),
    Admin { operator_id: Uuid, username: String },
}

impl Actor {
    /// Authorizes an `Admin` by their dashboard session and anyone else by the
    /// Guard rail rules. Validate the rest of the request first, so a bad one
    /// never spends a lockout attempt.
    pub(super) async fn authorize(
        pool: &PgPool,
        session: &AuthSession,
        reauth: &ReauthRequest,
    ) -> Result<Self, AppError> {
        match Scope::of(session)? {
            Scope::Campus => Ok(Self::Admin {
                operator_id: session.operator.id,
                username: session.operator.username.clone(),
            }),
            Scope::Kiosk(_) => {
                GuardAuthority::authorize(pool, session, RailAction::ManualCheckIn, reauth)
                    .await
                    .map(Self::Guard)
            }
        }
    }

    fn operator_id(&self) -> Uuid {
        match self {
            Self::Guard(authority) => authority.operator_id,
            Self::Admin { operator_id, .. } => *operator_id,
        }
    }

    fn audit_context(&self) -> Value {
        match self {
            Self::Guard(authority) => authority.audit_context(),
            Self::Admin { operator_id, .. } => json!({
                "session_operator_id": operator_id,
                "reauth_method": null,
            }),
        }
    }

    fn resolved_by(self) -> RecordedBy {
        match self {
            Self::Guard(authority) => RecordedBy {
                operator_id: authority.operator_id,
                username: authority.username,
                reauth_method: authority.reauth_method,
            },
            Self::Admin {
                operator_id,
                username,
            } => RecordedBy {
                operator_id,
                username,
                reauth_method: None,
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Transaction
// ---------------------------------------------------------------------------

/// The three resolution actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    Retry,
    Match,
    Dismiss,
}

impl Action {
    /// `offline_sync_exceptions.status` afterwards.
    const fn status(self) -> &'static str {
        match self {
            Self::Retry | Self::Match => "resolved",
            Self::Dismiss => "dismissed",
        }
    }

    const fn audit_action(self) -> &'static str {
        match self {
            Self::Retry => super::resolve_retry::AUDIT_ACTION,
            Self::Match => super::resolve_match::AUDIT_ACTION,
            Self::Dismiss => super::resolve_dismiss::AUDIT_ACTION,
        }
    }

    /// `Audit Log` reason without a note. A dismissal always has one.
    const fn default_reason(self) -> &'static str {
        match self {
            Self::Retry => "Offline entry edited and retried",
            Self::Match => "Offline entry matched to an existing Person",
            Self::Dismiss => "Offline entry dismissed",
        }
    }
}

/// How to record a parked entry.
pub(super) struct Recording {
    pub(super) action: Action,
    /// `None` finds the `Person` by the entry's identifier.
    pub(super) person_id: Option<Uuid>,
    pub(super) payload: QueuedPayload,
    /// Names of the payload fields the `Operator` changed.
    pub(super) edited_fields: Vec<String>,
    pub(super) note: Option<String>,
}

/// The `Attendance Record` a resolution wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecordedAttendance {
    pub record_id: Uuid,
    pub outcome: EntryOutcome,
    pub person_id: Uuid,
    pub full_name: String,
    /// The captured time, now the `time_in` or `time_out`.
    pub recorded_at: DateTime<Utc>,
    pub attendance_date: NaiveDate,
}

/// A committed resolution. See the module docs for the JSON shape.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Resolved {
    pub exception: ExceptionView,
    /// `None` for a dismissal.
    pub attendance: Option<RecordedAttendance>,
    /// The `Audit Log` entry of the exception. The `Attendance Record` has its
    /// own.
    pub audit_log_id: i64,
    pub resolved_by: RecordedBy,
}

#[derive(sqlx::FromRow)]
struct LockedRow {
    status: String,
    resolved_at: Option<DateTime<Utc>>,
    kiosk_id: Uuid,
    client_entry_id: Uuid,
    entry_kind: String,
    queued_at: DateTime<Utc>,
    received_at: DateTime<Utc>,
    queued_by_operator_id: Option<Uuid>,
    failure_code: String,
    payload: Value,
}

/// A pending exception locked in an open transaction. Dropping it rolls back.
pub(super) struct Resolver<'a> {
    state: &'a AppState,
    tx: Transaction<'static, Postgres>,
    actor: Actor,
    exception_id: Uuid,
    row: LockedRow,
}

impl<'a> Resolver<'a> {
    /// Authorizes the caller for `exception_id` and locks it. Refuses one
    /// that is out of scope before checking a credential.
    pub(super) async fn begin(
        state: &'a AppState,
        session: &AuthSession,
        exception_id: Uuid,
        reauth: &ReauthRequest,
    ) -> Result<Self, ResolveError> {
        let scope = Scope::of(session)?;
        // An exception never changes its Kiosk, so this needs no lock.
        let kiosk_id: Option<Uuid> =
            sqlx::query_scalar("SELECT kiosk_id FROM offline_sync_exceptions WHERE id = $1")
                .bind(exception_id)
                .fetch_optional(&state.pool)
                .await?;
        scope.require(kiosk_id.ok_or(AppError::NotFound)?)?;
        let actor = Actor::authorize(&state.pool, session, reauth).await?;

        let mut tx = state.pool.begin().await?;
        if let Actor::Guard(authority) = &actor {
            authority.lock_kiosk(&mut tx).await?;
        }
        let row: LockedRow = sqlx::query_as(
            "SELECT status, resolved_at, kiosk_id, client_entry_id, entry_kind, queued_at,
                    received_at, queued_by_operator_id, failure_code, payload
             FROM offline_sync_exceptions WHERE id = $1 FOR UPDATE",
        )
        .bind(exception_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::NotFound)?;
        if row.status != "pending" {
            return Err(ResolveError::AlreadyResolved {
                status: row.status,
                resolved_at: row.resolved_at,
            });
        }
        Ok(Self {
            state,
            tx,
            actor,
            exception_id,
            row,
        })
    }

    pub(super) fn tx(&mut self) -> &mut Transaction<'static, Postgres> {
        &mut self.tx
    }

    /// The stored entry. An unreadable one can only be dismissed.
    pub(super) fn payload(&self) -> Result<QueuedPayload, ResolveError> {
        serde_json::from_value(self.row.payload.clone())
            .map_err(|_| ResolveError::Rejected(RejectionCode::MalformedEntry))
    }

    /// Records the entry and settles the exception as `resolved`.
    pub(super) async fn record(mut self, recording: Recording) -> Result<Resolved, ResolveError> {
        self.require_permission(&recording.payload).await?;
        // A reviewed entry may have come from a clock that is off, but a time
        // that cannot be real would corrupt the Person's attendance.
        let row = &self.row;
        check_clock(row.queued_at, row.received_at, row.received_at)
            .map_err(ResolveError::NotRecorded)?;

        let entry = QueuedEntry {
            client_entry_id: row.client_entry_id,
            queued_at: row.queued_at,
            queued_by_operator_id: row.queued_by_operator_id,
            payload: recording.payload,
        };
        let application = Application {
            kiosk_id: row.kiosk_id,
            operator_id: self.actor.operator_id(),
            entry: &entry,
            person_id: recording.person_id,
            audit_context: control::merge(
                json!({
                    "client_entry_id": entry.client_entry_id,
                    "queued_by_operator_id": entry.queued_by_operator_id,
                    "sync_exception_id": self.exception_id,
                    "resolution": recording.action,
                }),
                self.actor.audit_context(),
            ),
        };
        let outcome = replay::apply_in(&mut self.tx, &application).await?;
        self.settle(
            recording.action,
            recording.note,
            recording.edited_fields,
            Some(outcome),
        )
        .await
    }

    /// Settles the exception as `dismissed`. Records no attendance.
    pub(super) async fn dismiss(self, reason: String) -> Result<Resolved, ResolveError> {
        self.settle(Action::Dismiss, Some(reason), Vec::new(), None)
            .await
    }

    /// A `Guard` without `kiosk.visitor_register` must not record a walk-in
    /// through an exception either.
    async fn require_permission(&mut self, payload: &QueuedPayload) -> Result<(), AppError> {
        let operator_id = self.actor.operator_id();
        let held = rbac::load(&mut self.tx, operator_id)
            .await?
            .ok_or(AppError::Forbidden)?;
        if held.permissions.contains(payload.permission()) {
            Ok(())
        } else {
            Err(AppError::Forbidden)
        }
    }

    /// Settles the locked exception with its `Audit Log` entry, commits, and
    /// pushes the realtime events.
    async fn settle(
        mut self,
        action: Action,
        note: Option<String>,
        edited_fields: Vec<String>,
        outcome: Option<ScanOutcome>,
    ) -> Result<Resolved, ResolveError> {
        let attendance = match &outcome {
            Some(outcome) => Some(describe(&mut self.tx, outcome).await?),
            None => None,
        };
        let record_id = attendance.as_ref().map(|attendance| attendance.record_id);
        let resolved_at: DateTime<Utc> = sqlx::query_scalar(
            "UPDATE offline_sync_exceptions
             SET status = $2, resolved_at = now(), resolved_by_operator_id = $3,
                 resolution_note = $4, resolved_attendance_record_id = $5
             WHERE id = $1 AND status = 'pending'
             RETURNING resolved_at",
        )
        .bind(self.exception_id)
        .bind(action.status())
        .bind(self.actor.operator_id())
        .bind(&note)
        .bind(record_id)
        .fetch_one(&mut *self.tx)
        .await?;

        // As when parking, the payload stays out of the append-only log. The
        // names of the edited fields say what changed.
        let after = json!({
            "status": action.status(),
            "resolution": action,
            "resolved_at": resolved_at,
            "attendance_record_id": record_id,
            "person_id": attendance.as_ref().map(|attendance| attendance.person_id),
            "edited_fields": edited_fields,
            "kiosk_id": self.row.kiosk_id,
            "client_entry_id": self.row.client_entry_id,
        });
        let audit = audit::append(
            &mut self.tx,
            &AuditEntry::new(
                AuditActor::Operator(self.actor.operator_id()),
                action.audit_action(),
                AUDIT_ENTITY_TYPE,
                note.as_deref().unwrap_or(action.default_reason()),
            )
            .entity_id(self.exception_id.to_string())
            .before(json!({
                "status": "pending",
                "resolved_at": null,
                "attendance_record_id": null,
                "entry_kind": self.row.entry_kind,
                "queued_at": self.row.queued_at,
                "failure_code": self.row.failure_code,
            }))
            .after(control::merge(after, self.actor.audit_context())),
        )
        .await
        .map_err(|err| AppError::Internal(err.into()))?;
        let exception = ExceptionView::load(&mut self.tx, self.exception_id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        self.tx.commit().await?;

        tracing::info!(
            exception_id = %self.exception_id,
            kiosk_id = %self.row.kiosk_id,
            operator_id = %self.actor.operator_id(),
            ?action,
            "offline sync exception settled"
        );
        let AppState { realtime, pool, .. } = self.state;
        if let Some(outcome) = &outcome {
            publish_outcome(realtime, pool, outcome).await;
        }
        realtime
            .publish_sync_exception_resolved(pool, self.exception_id)
            .await;
        Ok(Resolved {
            exception,
            attendance,
            audit_log_id: audit.id,
            resolved_by: self.actor.resolved_by(),
        })
    }
}

/// The recorded session with the `Person`'s name.
async fn describe(
    tx: &mut Transaction<'_, Postgres>,
    outcome: &ScanOutcome,
) -> Result<RecordedAttendance, AppError> {
    let (record_id, entry_outcome) = replay::recorded(outcome)?;
    let session = outcome.session().ok_or(sqlx::Error::RowNotFound)?;
    let full_name: String = sqlx::query_scalar(
        "SELECT concat_ws(' ', given_name, middle_name, family_name, name_suffix)
         FROM people WHERE id = $1",
    )
    .bind(session.person_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(RecordedAttendance {
        record_id,
        outcome: entry_outcome,
        person_id: session.person_id,
        full_name,
        recorded_at: session.time_out.unwrap_or(session.time_in),
        attendance_date: session.attendance_date,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfr_005_notes_are_trimmed_and_never_hold_an_lrn() {
        assert_eq!(optional_note(None).unwrap(), None);
        assert_eq!(optional_note(Some("  ")).unwrap(), None);
        assert_eq!(
            optional_note(Some(" typo in the ID ")).unwrap().as_deref(),
            Some("typo in the ID")
        );
        let long = "x".repeat(settings::MAX_REASON_CHARS + 1);
        for (note, expected) in [
            (long.as_str(), NOTE_TOO_LONG_MESSAGE),
            ("was LRN 1234", NOTE_HOLDS_LRN_MESSAGE),
            ("really 000000000142", NOTE_HOLDS_LRN_MESSAGE),
            ("nul\0", UNPRINTABLE_NOTE_MESSAGE),
        ] {
            match optional_note(Some(note)) {
                Err(AppError::Validation(message)) => assert_eq!(message, expected),
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
    }

    #[test]
    fn fr_010_only_an_invalid_field_is_unprocessable() {
        for code in FailureCode::ALL {
            let status = ResolveError::NotRecorded(code.into())
                .into_response()
                .status();
            let expected = if code == FailureCode::InvalidEntry {
                StatusCode::UNPROCESSABLE_ENTITY
            } else {
                StatusCode::CONFLICT
            };
            assert_eq!(status, expected, "{code:?}");
        }
    }
}
