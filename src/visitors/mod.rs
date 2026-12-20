//! Walk-in `Visitor` search, registration, and check-in, with opt-in
//! biometrics (FR-006, FR-011, FR-012, NFR-002, NFR-003, NFR-005, FR-4 D1 to
//! D4).
//!
//! Three `Guard` rail endpoints, all `POST` from the `Kiosk` browser's own
//! session, so no name or contact number lands in a URL:
//!
//! - [`search`] (`/api/kiosks/current/visitors/search`) finds active returning
//!   `Visitors` before a new one is created.
//! - [`register_walkin`] (`/api/kiosks/current/visitors/register`) creates a
//!   `Visitor` and checks them in.
//! - [`checkin_existing`] (`/api/kiosks/current/visitors/check-in`) checks a
//!   returning `Visitor` in with fresh visit details.
//!
//! Both writes take an optional `biometrics` object that also records consent
//! and stores face embeddings in the same transaction. See
//! [`enroll_biometrics`] for it and its refusals. Without it, no
//! `Consent Record` or embedding is written.
//!
//! Each needs `kiosk.visitor_register`, and a password or PIN in the body on
//! an `Unattended` `Kiosk` ([`GuardAuthority`]). Both writes always check in,
//! whatever the `Kiosk` mode, and answer HTTP 200 with [`VisitorCheckedIn`]:
//! the confirmation card a face scan shows, including the `undo` grant, plus
//! `person_id`, `record_id`, `person_created`, `pass_no`, `audit_log_id`,
//! `duplicate_confirmed`, `recorded_by`, and `biometrics` (what was enrolled,
//! or `null`).
//!
//! Refusals write nothing. Besides the usual `validation`, `forbidden`, and
//! re-authentication errors, HTTP 409 has these `error` codes:
//!
//! - `pass_no_in_use`: the pass is on another open visit.
//! - `visitor_exists`: an active `Visitor` has the same name and contact
//!   number. The body adds their `person_id`, to check in instead.
//! - `duplicate_check_in`: the `Visitor` was logged inside the per-person
//!   cooldown. The body adds `recent_duplicate`. Send `confirm_duplicate` to
//!   record anyway.
//! - `conflict`: the `Person` is archived, inactive, or not a `Visitor`.
//!
//! # Passes
//!
//! A `PASS_NO` is a reusable physical pass (FR-4 D1). The visit it was handed
//! out for keeps it in `attendance_records.pass_no`, unique among open visits.
//! The `PASS_NO` `Person Identifier` only says which `Visitor` had it last, so
//! it moves to the new holder at check-in.
//!
//! # Reuse
//!
//! [`register_walkin::register_walkin_in`] and
//! [`checkin_existing::checkin_existing_in`] are the transaction steps. An
//! offline replay passes the captured time and `offline_queued` in a
//! [`VisitorEntry`]. The caller commits, then calls
//! [`crate::attendance::publish_outcome`], and opens an Undo window if it wants one.
//! On an error the caller must roll back.
//!
//! Locks are taken in this order: the `Kiosk` row, the contact number, the
//! `Person`, the pass.

pub mod checkin_existing;
pub mod enroll_biometrics;
pub mod register_walkin;
pub mod search;

use std::fmt;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use self::enroll_biometrics::EnrolledBiometrics;
use crate::app::AppState;
use crate::attendance::manual_checkin::{DUPLICATE_ERROR, GuardAuthority, RecordedBy};
use crate::attendance::manual_lookup::{IdentifierType, LookupQuery, RecentDuplicate};
use crate::attendance::{
    AttendanceEntry, AttendanceError, COOLDOWN_MESSAGE, EntryMethod, GuardNotice, ScanOutcome,
    VisitDetails, publish_outcome, record_entry_in, undo,
};
use crate::audit::{self, AuditActor, AuditEntry, AuditError, AuditRecord};
use crate::error::AppError;
use crate::kiosks::scan_ws::{
    Confirmation, KioskGuardNotice, KioskUndo, ScanResult, ScanResultKind,
};
use crate::kiosks::{KioskMode, control};

/// Longest accepted visit purpose or host, in characters.
pub const MAX_VISIT_TEXT_CHARS: usize = 200;
/// Longest accepted `PASS_NO`, in characters.
pub const MAX_PASS_NO_CHARS: usize = 64;

/// `error` code for a pass on another open visit.
pub const PASS_NO_IN_USE_ERROR: &str = "pass_no_in_use";
/// `error` code for registering a `Visitor` who already exists.
pub const VISITOR_EXISTS_ERROR: &str = "visitor_exists";

pub const PASS_NO_IN_USE_MESSAGE: &str =
    "This pass is on another open visit. Check that visit out first or use another pass.";
pub const VISITOR_EXISTS_MESSAGE: &str =
    "A Visitor with this name and contact number already exists. Check them in instead.";
pub const NOT_A_VISITOR_MESSAGE: &str = "This Person is not a Visitor. Use Manual Check-In.";
pub const INVALID_PURPOSE_MESSAGE: &str = "Enter the visit purpose, at most 200 characters.";
pub const INVALID_HOST_MESSAGE: &str = "Enter who the visit is for, at most 200 characters.";
pub const INVALID_PASS_NO_MESSAGE: &str = "Enter or scan the pass number, at most 64 characters.";
pub const INVALID_CONTACT_MESSAGE: &str = "Enter a contact number with 7 to 15 digits.";

/// The index that keeps a pass on one open visit (migration 0004).
const OPEN_PASS_NO_INDEX: &str = "attendance_records_open_pass_no_key";

/// Trims `value` and refuses it when blank, longer than `max` characters, or
/// holding control characters.
fn required_text(value: &str, max: usize, message: &'static str) -> Result<String, AppError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(AppError::Validation(message));
    }
    Ok(value.to_owned())
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// Visit fields of a request or a queued offline entry, not yet checked.
#[derive(Clone, Deserialize)]
pub struct VisitInput {
    pub visit_purpose: String,
    /// Who or which office is visited.
    pub visit_host: String,
    /// Typed or scanned. A scanned `PASS_NO:V-014` is stored as `V-014`.
    pub pass_no: String,
}

/// Checked details of one visit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visit {
    purpose: String,
    host: String,
    pass_no: String,
}

impl Visit {
    pub fn new(input: &VisitInput) -> Result<Self, AppError> {
        let invalid_pass = || AppError::Validation(INVALID_PASS_NO_MESSAGE);
        // The Manual Check-In lookup reads the same QR strings, so both must
        // agree on what the pass number is.
        let pass_no = match LookupQuery::parse(&input.pass_no).map_err(|_| invalid_pass())? {
            LookupQuery::Typed {
                identifier_type: IdentifierType::PassNo,
                value,
            }
            | LookupQuery::Text(value) => value,
            LookupQuery::Typed { .. } => return Err(invalid_pass()),
        };
        Ok(Self {
            purpose: required_text(
                &input.visit_purpose,
                MAX_VISIT_TEXT_CHARS,
                INVALID_PURPOSE_MESSAGE,
            )?,
            host: required_text(
                &input.visit_host,
                MAX_VISIT_TEXT_CHARS,
                INVALID_HOST_MESSAGE,
            )?,
            pass_no: required_text(&pass_no, MAX_PASS_NO_CHARS, INVALID_PASS_NO_MESSAGE)?,
        })
    }

    pub fn pass_no(&self) -> &str {
        &self.pass_no
    }

    fn details(&self) -> VisitDetails<'_> {
        VisitDetails {
            purpose: &self.purpose,
            host: &self.host,
            pass_no: &self.pass_no,
        }
    }
}

/// A contact number kept as text, so a leading zero and 11 digits survive
/// (FR-012). `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct ContactNumber(String);

impl ContactNumber {
    /// Accepts 7 to 15 digits with an optional leading `+`, and drops spaces,
    /// hyphens, dots, and parentheses between them.
    pub fn parse(input: &str) -> Option<Self> {
        let number: String = input
            .trim()
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '.' | '(' | ')'))
            .collect();
        let digits = number.strip_prefix('+').unwrap_or(&number);
        let valid = (7..=15).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit());
        valid.then_some(Self(number))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The digits to compare by. `9171234567`, `09171234567`, and
    /// `+639171234567` are one Philippine mobile number. [`contact_key_sql`]
    /// does the same to stored text.
    fn key(&self) -> &str {
        let digits = self.0.strip_prefix('+').unwrap_or(&self.0);
        ["63", "0"]
            .into_iter()
            .filter_map(|prefix| digits.strip_prefix(prefix))
            .find(|rest| rest.len() == 10 && rest.starts_with('9'))
            .unwrap_or(digits)
    }

    /// The last four digits, enough to tell two people apart.
    fn last_four(&self) -> &str {
        &self.0[self.0.len() - 4..]
    }
}

impl fmt::Debug for ContactNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContactNumber(<redacted>)")
    }
}

/// SQL for [`ContactNumber::key`] of `people AS p`.
macro_rules! contact_key_sql {
    () => {
        r"regexp_replace(regexp_replace(p.contact_info, '\D', '', 'g'), '^(63|0)(?=9\d{9}$)', '')"
    };
}
use contact_key_sql;

/// SQL for whether `people AS p` has a face embedding a scan can match now.
/// `$scope` is the placeholder bound to the biometric consent scope.
macro_rules! active_embeddings_sql {
    ($scope:literal) => {
        concat!(
            "EXISTS (
                 SELECT 1 FROM face_embeddings AS fe
                 JOIN consent_records AS c ON c.id = fe.consent_record_id
                 WHERE fe.person_id = p.id AND c.withdrawn_at IS NULL
                   AND c.consent_scope = ",
            $scope,
            " AND (fe.expires_at IS NULL OR fe.expires_at > now()))"
        )
    };
}
use active_embeddings_sql;

// ---------------------------------------------------------------------------
// Transaction step
// ---------------------------------------------------------------------------

/// How, when, and by whom a `Visitor` check-in was captured.
#[derive(Debug, Clone)]
pub struct VisitorEntry<'a> {
    pub kiosk_id: Uuid,
    /// The live `Kiosk` mode, or the one captured offline. Only audited: a
    /// walk-in is always a check-in.
    pub kiosk_mode: KioskMode,
    /// Now, or the `Kiosk` time captured with an offline entry.
    pub recorded_at: DateTime<Utc>,
    /// Recorded on the `Attendance Record` and as the `Audit Log` actor.
    pub operator_id: Uuid,
    pub visit: &'a Visit,
    /// Flags an offline replay (FR-010).
    pub offline_queued: bool,
    /// JSON object added to the `Audit Log` after state, for example
    /// [`GuardAuthority::audit_context`]. Must not hold a name or contact
    /// number.
    pub audit_context: Value,
}

impl<'a> VisitorEntry<'a> {
    /// An online entry recorded now.
    fn live(authority: &GuardAuthority, kiosk_mode: KioskMode, visit: &'a Visit) -> Self {
        Self {
            kiosk_id: authority.kiosk_id,
            kiosk_mode,
            recorded_at: Utc::now(),
            operator_id: authority.operator_id,
            visit,
            offline_queued: false,
            audit_context: authority.audit_context(),
        }
    }
}

/// A recorded `Visitor` check-in, not yet committed.
#[derive(Debug, Clone, PartialEq)]
pub struct VisitorRecord {
    pub person_id: Uuid,
    /// Whether this entry created the `Visitor`.
    pub person_created: bool,
    /// Always `CheckedIn`. Pass it to [`publish_outcome`] and
    /// [`undo::issue_for_outcome`] after the commit.
    pub outcome: ScanOutcome,
    pub audit: AuditRecord,
    /// The duplicate that `allow_duplicate` overrode, if there was one.
    pub overridden_duplicate: Option<RecentDuplicate>,
}

/// Why a `Visitor` entry was refused or failed. Roll the transaction back.
#[derive(Debug, thiserror::Error)]
pub enum VisitorEntryError {
    /// Unknown or inactive `Person`, or an entry older than the `Visitor`'s
    /// latest one ([`AttendanceError::OutOfOrder`]).
    #[error(transparent)]
    Attendance(AttendanceError),
    #[error("person is not a visitor")]
    NotAVisitor,
    /// Another open visit has the pass.
    #[error("pass is on another open visit")]
    PassNoInUse,
    /// An active `Visitor` has the same name and contact number. Check them
    /// in with [`checkin_existing::checkin_existing_in`] instead.
    #[error("visitor already exists")]
    AlreadyRegistered { person_id: Uuid },
    #[error("visitor audit error: {0}")]
    Audit(#[from] AuditError),
}

impl From<AttendanceError> for VisitorEntryError {
    fn from(err: AttendanceError) -> Self {
        // `assert_pass_free` reports this first, except when a Guard Undo
        // reopens the pass's last visit at the same moment.
        if let AttendanceError::Database(sqlx::Error::Database(db)) = &err
            && db.constraint() == Some(OPEN_PASS_NO_INDEX)
        {
            return Self::PassNoInUse;
        }
        Self::Attendance(err)
    }
}

impl From<sqlx::Error> for VisitorEntryError {
    fn from(err: sqlx::Error) -> Self {
        AttendanceError::Database(err).into()
    }
}

/// First keys of the two-key advisory locks taken here ("PASS", "VSTR"). The
/// second key is a hash of the text.
const PASS_LOCK_NAMESPACE: i32 = 0x5041_5353;
const CONTACT_LOCK_NAMESPACE: i32 = 0x5653_5452;

/// Takes an advisory lock on `text`, ignoring case, until `tx` ends.
async fn lock_text(
    tx: &mut Transaction<'_, Postgres>,
    namespace: i32,
    text: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext(lower($2)))")
        .bind(namespace)
        .bind(text)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Locks the pass and refuses it when another `Person`'s open visit has it.
/// The `Visitor`'s own open visit does not count, because checking in again
/// ends it.
async fn assert_pass_free(
    tx: &mut Transaction<'_, Postgres>,
    person_id: Uuid,
    pass_no: &str,
) -> Result<(), VisitorEntryError> {
    lock_text(tx, PASS_LOCK_NAMESPACE, pass_no).await?;
    let in_use: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM attendance_records
             WHERE status = 'open' AND lower(pass_no) = lower($1) AND person_id <> $2)",
    )
    .bind(pass_no)
    .bind(person_id)
    .fetch_one(&mut **tx)
    .await?;
    if in_use {
        Err(VisitorEntryError::PassNoInUse)
    } else {
        Ok(())
    }
}

/// Makes `pass_no` the `Visitor`'s one `PASS_NO` `Person Identifier`, taking
/// it from the `Visitor` who had it last. Other kinds of `Person` keep theirs.
/// Past holders stay on their `Attendance Records`.
async fn assign_pass(
    tx: &mut Transaction<'_, Postgres>,
    person_id: Uuid,
    pass_no: &str,
) -> Result<(), sqlx::Error> {
    // Rows are locked in id order, so two Visitors swapping passes at two
    // Kiosks cannot deadlock.
    sqlx::query(
        "WITH stale AS (
             SELECT i.id FROM person_identifiers AS i
             JOIN people AS p ON p.id = i.person_id
             WHERE i.identifier_type = 'PASS_NO'
               AND (i.person_id = $1
                    OR (p.person_type = 'visitor' AND lower(i.identifier_value) = lower($2)))
             ORDER BY i.id
             FOR UPDATE OF i)
         DELETE FROM person_identifiers WHERE id IN (SELECT id FROM stale)",
    )
    .bind(person_id)
    .bind(pass_no)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO person_identifiers (person_id, identifier_type, identifier_value)
         VALUES ($1, 'PASS_NO', $2)",
    )
    .bind(person_id)
    .bind(pass_no)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Checks the `Visitor` in with their pass and appends the `Audit Log` entry.
/// The caller holds the `Person` lock and settled any recent duplicate.
async fn record_visit_in(
    tx: &mut Transaction<'_, Postgres>,
    person_id: Uuid,
    person_created: bool,
    overridden_duplicate: Option<RecentDuplicate>,
    entry: &VisitorEntry<'_>,
) -> Result<VisitorRecord, VisitorEntryError> {
    let pass_no = entry.visit.pass_no();
    assert_pass_free(tx, person_id, pass_no).await?;
    let method = EntryMethod::Manual {
        operator_id: entry.operator_id,
    };
    let outcome = record_entry_in(
        tx,
        &AttendanceEntry {
            person_id,
            kiosk_id: entry.kiosk_id,
            mode: KioskMode::CheckIn,
            recorded_at: entry.recorded_at,
            method,
            offline_queued: entry.offline_queued,
            allow_duplicate: overridden_duplicate.is_some(),
            visit: Some(entry.visit.details()),
        },
    )
    .await?;
    let ScanOutcome::CheckedIn {
        session,
        guard_notice,
    } = outcome
    else {
        // `CheckIn` mode past the cooldown always checks in.
        return Err(sqlx::Error::RowNotFound.into());
    };
    assign_pass(tx, person_id, pass_no).await?;

    let (action, reason) = if person_created {
        (
            register_walkin::AUDIT_ACTION,
            "Walk-in Visitor registration",
        )
    } else {
        (checkin_existing::AUDIT_ACTION, "Returning Visitor check-in")
    };
    let previous =
        guard_notice.map(|GuardNotice::MissedCheckoutMarked { record_id, .. }| record_id);
    let previous_session =
        |status: &str| previous.map(|id| json!({ "record_id": id, "status": status }));
    // Names, contact numbers, purpose, and host stay out of the append-only
    // log. The Person and the Attendance Record hold them.
    let after = json!({
        "status": "open",
        "time_in": session.time_in,
        "check_in_method": method.as_db_str(),
        "check_in_kiosk_id": entry.kiosk_id,
        "check_in_operator_id": entry.operator_id,
        "previous_session": previous_session("missed_checkout"),
        "person_id": person_id,
        "person_created": person_created,
        "pass_no": pass_no,
        "kiosk_id": entry.kiosk_id,
        "kiosk_mode": entry.kiosk_mode,
        "offline_queued": entry.offline_queued,
        "duplicate_of": overridden_duplicate,
    });
    let audit = audit::append(
        tx,
        &AuditEntry::new(
            AuditActor::Operator(entry.operator_id),
            action,
            undo::AUDIT_ENTITY_TYPE,
            reason,
        )
        .entity_id(session.record_id.to_string())
        .before(json!({
            "status": null,
            "time_in": null,
            "previous_session": previous_session("open"),
        }))
        .after(control::merge(after, entry.audit_context.clone())),
    )
    .await?;
    Ok(VisitorRecord {
        person_id,
        person_created,
        outcome,
        audit,
        overridden_duplicate,
    })
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

/// A committed `Visitor` check-in.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VisitorCheckedIn {
    /// The confirmation card, shaped like a face scan's.
    #[serde(flatten)]
    pub card: ScanResult,
    pub person_id: Uuid,
    pub record_id: Uuid,
    pub person_created: bool,
    pub pass_no: String,
    pub audit_log_id: i64,
    /// Whether `confirm_duplicate` overrode a real duplicate.
    pub duplicate_confirmed: bool,
    pub recorded_by: RecordedBy,
    /// `None` when the `Visitor` did not opt in with this request.
    pub biometrics: Option<EnrolledBiometrics>,
}

/// Outcome of a registration or returning check-in request. Everything but
/// `Recorded` is HTTP 409 and wrote nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum VisitorCheckIn {
    Recorded(Box<VisitorCheckedIn>),
    NeedsConfirmation(RecentDuplicate),
    PassNoInUse,
    AlreadyRegistered { person_id: Uuid },
}

impl VisitorCheckIn {
    /// The HTTP outcome of a failed transaction step.
    fn refused(err: VisitorEntryError) -> Result<Self, AppError> {
        match err {
            VisitorEntryError::PassNoInUse => Ok(Self::PassNoInUse),
            VisitorEntryError::AlreadyRegistered { person_id } => {
                Ok(Self::AlreadyRegistered { person_id })
            }
            VisitorEntryError::NotAVisitor => Err(AppError::Conflict(NOT_A_VISITOR_MESSAGE)),
            VisitorEntryError::Attendance(err) => Err(err.into()),
            VisitorEntryError::Audit(err) => Err(AppError::Internal(err.into())),
        }
    }
}

impl IntoResponse for VisitorCheckIn {
    fn into_response(self) -> Response {
        let body = match self {
            Self::Recorded(recorded) => return Json(recorded).into_response(),
            Self::NeedsConfirmation(duplicate) => json!({
                "error": DUPLICATE_ERROR,
                "message": COOLDOWN_MESSAGE,
                "recent_duplicate": duplicate,
            }),
            Self::PassNoInUse => json!({
                "error": PASS_NO_IN_USE_ERROR,
                "message": PASS_NO_IN_USE_MESSAGE,
            }),
            Self::AlreadyRegistered { person_id } => json!({
                "error": VISITOR_EXISTS_ERROR,
                "message": VISITOR_EXISTS_MESSAGE,
                "person_id": person_id,
            }),
        };
        (StatusCode::CONFLICT, Json(body)).into_response()
    }
}

/// Commits an online entry, then pushes `attendance_updated` events and opens
/// the Undo window.
async fn commit(
    state: &AppState,
    mut tx: Transaction<'_, Postgres>,
    authority: &GuardAuthority,
    visit: &Visit,
    record: VisitorRecord,
    biometrics: Option<EnrolledBiometrics>,
) -> Result<VisitorCheckIn, AppError> {
    let ScanOutcome::CheckedIn {
        session,
        guard_notice,
    } = record.outcome
    else {
        return Err(AppError::Internal(anyhow::anyhow!(
            "recorded visitor entry is not a check-in"
        )));
    };
    let (full_name, photo_path): (String, Option<String>) = sqlx::query_as(
        "SELECT concat_ws(' ', p.given_name, p.middle_name, p.family_name, p.name_suffix),
                CASE WHEN ip.kiosk_photo_display THEN p.enrollment_photo_path END
         FROM people AS p JOIN institution_profile AS ip ON ip.id = 1
         WHERE p.id = $1",
    )
    .bind(record.person_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    tracing::info!(
        record_id = %session.record_id,
        kiosk_id = %authority.kiosk_id,
        operator_id = %authority.operator_id,
        person_created = record.person_created,
        "visitor check-in committed"
    );
    publish_outcome(&state.realtime, &state.pool, &record.outcome).await;
    // The entry is committed, so a failure here must not look like one.
    let undo = undo::issue_for_outcome(
        &state.pool,
        &state.undo_tokens,
        authority.kiosk_id,
        &record.outcome,
    )
    .await
    .unwrap_or_else(|err| {
        tracing::error!(
            kiosk_id = %authority.kiosk_id,
            error = %err,
            "could not open the Guard Undo window"
        );
        None
    });

    Ok(VisitorCheckIn::Recorded(Box::new(VisitorCheckedIn {
        card: ScanResult {
            confirmation: Some(Confirmation {
                full_name,
                recorded_at: session.time_in,
                attendance_date: session.attendance_date,
                photo_path,
                undo: undo.map(|grant| KioskUndo {
                    undo_token: grant.token,
                    action: grant.action,
                    expires_at: grant.expires_at,
                }),
                guard_notice: guard_notice.map(KioskGuardNotice::from),
            }),
            ..ScanResult::prompt_only(ScanResultKind::CheckedIn)
        },
        person_id: record.person_id,
        record_id: session.record_id,
        person_created: record.person_created,
        pass_no: visit.pass_no.clone(),
        audit_log_id: record.audit.id,
        duplicate_confirmed: record.overridden_duplicate.is_some(),
        recorded_by: RecordedBy {
            operator_id: authority.operator_id,
            username: authority.username.clone(),
            reauth_method: authority.reauth_method,
        },
        biometrics,
    })))
}

/// Routes mounted under the application router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(search::routes())
        .merge(register_walkin::routes())
        .merge(checkin_existing::routes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(pass_no: &str) -> Result<Visit, AppError> {
        Visit::new(&VisitInput {
            visit_purpose: " Enrollment inquiry ".into(),
            visit_host: "Registrar office".into(),
            pass_no: pass_no.into(),
        })
    }

    #[test]
    fn fr_012_contact_numbers_stay_text_and_compare_as_one_mobile_number() {
        for (input, stored, key) in [
            ("09171234567", "09171234567", "9171234567"),
            ("9171234567", "9171234567", "9171234567"),
            ("+63 917 123 4567", "+639171234567", "9171234567"),
            ("0917-123-4567", "09171234567", "9171234567"),
            ("(02) 8123 4567", "0281234567", "0281234567"),
        ] {
            let number = ContactNumber::parse(input).unwrap();
            assert_eq!(number.as_str(), stored);
            assert_eq!(number.key(), key);
            assert_eq!(number.last_four(), "4567");
            assert!(!format!("{number:?}").contains("4567"));
        }
        for invalid in [
            "",
            "123456",
            "1234567890123456",
            "0917123456x",
            "91+71234567",
        ] {
            assert!(ContactNumber::parse(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn fr_012_scanned_pass_is_stored_as_the_lookup_reads_it() {
        for input in ["V-014", " V-014 ", "PASS_NO:V-014\r\n", "pass_no: V-014"] {
            let visit = visit(input).unwrap();
            assert_eq!(visit.pass_no(), "V-014");
            assert_eq!(visit.purpose, "Enrollment inquiry");
        }
        let long = "9".repeat(MAX_PASS_NO_CHARS + 1);
        for input in ["", "PASS_NO:", "STUDENT_NO:2026-00142", "V\u{0}14", &long] {
            assert!(
                matches!(
                    visit(input),
                    Err(AppError::Validation(INVALID_PASS_NO_MESSAGE))
                ),
                "{input:?}"
            );
        }
    }
}
