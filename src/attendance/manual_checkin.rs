//! Audited `Manual Check-In` (or Check-Out) at a `Kiosk` (FR-006, FR-009,
//! NFR-002, NFR-005, FR-3 D5).
//!
//! `POST /api/kiosks/current/manual-check-in`, from the `Kiosk` browser's own
//! session, after a lookup ([`super::manual_lookup`]) picked the `Person`.
//!
//! Request body ([`ManualCheckInRequest`]):
//!
//! ```json
//! {
//!   "person_id": "from the lookup",
//!   "reason": "biometric_opt_out | scan_fallback | offline_capture | other",
//!   "note": "required and non-blank when reason is other, else optional",
//!   "confirm_duplicate": false,
//!   "username": "optional, defaults to the Kiosk session's Operator",
//!   "password": "password or pin, required on an Unattended Kiosk",
//!   "pin": "6 digits"
//! }
//! ```
//!
//! The `Kiosk`'s current mode decides between a check-in and a check-out, as
//! for a face scan. HTTP 200 returns [`ManualCheckedIn`]. Its first fields are
//! the same confirmation card the scan WebSocket sends
//! ([`crate::kiosks::scan_ws::ScanResult`]), including the `undo` grant for
//! `POST /api/kiosks/current/undo`:
//!
//! ```json
//! {
//!   "outcome": "checked_in | checked_out", "prompt": "Checked in",
//!   "full_name": "Ana Santos", "recorded_at": "...", "attendance_date": "2026-03-10",
//!   "photo_path": null,
//!   "undo": { "undo_token": "...", "action": "check_in", "expires_at": "..." },
//!   "guard_notice": null,
//!   "record_id": "...", "reason": "biometric_opt_out",
//!   "audit_reason": "Biometric opt-out", "audit_log_id": 42,
//!   "duplicate_confirmed": false,
//!   "recorded_by": { "operator_id": "...", "username": "...", "reauth_method": null }
//! }
//! ```
//!
//! Refusals write nothing:
//!
//! - 409 `duplicate_check_in`: the `Person` was logged inside the per-person
//!   cooldown. The body adds `recent_duplicate`
//!   ([`super::manual_lookup::RecentDuplicate`]). Send the request again with
//!   `confirm_duplicate: true` to record anyway.
//! - 409 `conflict`: the `Person` is archived or inactive
//!   ([`super::NOT_ENROLLED_MESSAGE`]), or the `Kiosk` is in `Check-Out` mode
//!   and there is no open session
//!   ([`super::NO_ACTIVE_CHECK_IN_MESSAGE`]).
//! - 404 `not_found`: unknown `person_id`.
//! - 422 `validation`: bad reason or note, or missing re-authentication on an
//!   `Unattended` `Kiosk`. Session, permission, and re-authentication errors
//!   match [`super::undo_http`], with `kiosk.manual_check_in` as the
//!   permission.
//!
//! # Reuse
//!
//! [`record_manual_in`] is the transaction step: it records one
//! [`ManualEntry`] and its `Audit Log` entry in the caller's transaction. The
//! caller commits, then calls [`super::publish_outcome`], and opens an Undo
//! window if it wants one. An offline replay passes the captured time and
//! mode with `offline_queued`.
//! [`GuardAuthority`] is the Guard rail check any rail endpoint can use.
//!
//! Locks are taken in the same order as Guard Undo: the `Kiosk` row
//! (`FOR SHARE`), then the per-`Person` attendance lock.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::manual_lookup::{self, RecentDuplicate};
use super::{
    AttendanceEntry, AttendanceError, COOLDOWN_MESSAGE, EntryMethod, GuardNotice,
    NO_ACTIVE_CHECK_IN_MESSAGE, ScanOutcome, lock_person, publish_outcome, record_entry_in, undo,
};
use crate::app::AppState;
use crate::audit::{self, AuditActor, AuditEntry, AuditError, AuditRecord};
use crate::auth::reauth::{self, ReauthMethod};
use crate::auth::{AuthSession, ReauthRequest};
use crate::error::AppError;
use crate::kiosks::control::{self, RailAction};
use crate::kiosks::scan_ws::{
    Confirmation, KioskGuardNotice, KioskUndo, ScanResult, ScanResultKind,
};
use crate::kiosks::{KioskMode, LockMode, parse_lock_mode, parse_mode};
use crate::settings;

/// Path of the `Manual Check-In` endpoint.
pub const MANUAL_CHECK_IN_PATH: &str = "/api/kiosks/current/manual-check-in";

/// `audit_log.action` for a manual check-in.
pub const AUDIT_ACTION_MANUAL_CHECK_IN: &str = "attendance.manual_check_in";
/// `audit_log.action` for a manual check-out.
pub const AUDIT_ACTION_MANUAL_CHECK_OUT: &str = "attendance.manual_check_out";

/// `error` code of the duplicate warning.
pub const DUPLICATE_ERROR: &str = "duplicate_check_in";
/// Message for a Guard rail action on an `Unattended` `Kiosk` without
/// re-authentication.
pub const RAIL_REAUTH_REQUIRED_MESSAGE: &str =
    "Re-authenticate with a password or PIN to use the Guard rail on an Unattended Kiosk.";
/// Message for an `"Other..."` reason without a note.
pub const OTHER_NEEDS_NOTE_MESSAGE: &str = "Describe the reason when choosing Other.";
/// Message for a note longer than [`settings::MAX_REASON_CHARS`].
pub const NOTE_TOO_LONG_MESSAGE: &str = "The reason note must be at most 1000 characters.";

// ---------------------------------------------------------------------------
// Guard rail authority
// ---------------------------------------------------------------------------

/// The `Operator` behind a Guard rail action (NFR-002).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardAuthority {
    pub kiosk_id: Uuid,
    pub session_id: Uuid,
    /// The `Operator` who activated the `Kiosk`.
    pub session_operator_id: Uuid,
    /// The acting `Operator`. Differs from the session's when another `Guard`
    /// re-authenticated.
    pub operator_id: Uuid,
    pub username: String,
    /// `None` when the `Kiosk` session itself authorized the action
    /// (`Attended` only).
    pub reauth_method: Option<ReauthMethod>,
}

impl GuardAuthority {
    /// Authorizes `action` from a `Kiosk` session, with the same rules as
    /// [`undo::authorize`]: a password or PIN in `request` re-authenticates
    /// on any `Kiosk`, and without one the session's `Operator` acts, which
    /// only an `Attended` `Kiosk` allows. Either `Operator` must hold the
    /// action's permission.
    ///
    /// Validate the rest of the request first, so a bad one never spends a
    /// lockout attempt. A write must also call [`Self::lock_kiosk`].
    pub async fn authorize(
        pool: &PgPool,
        session: &AuthSession,
        action: RailAction,
        request: &ReauthRequest,
    ) -> Result<Self, AppError> {
        let kiosk_id = control::kiosk_of(session)?;
        let kiosk = control::current(pool, kiosk_id).await?;
        let offered = request.password.is_some()
            || request.pin.is_some()
            || request
                .username
                .as_deref()
                .is_some_and(|name| !name.trim().is_empty());
        let (operator_id, username, reauth_method) = if offered {
            let credential = request.credential()?;
            let reauthed =
                reauth::reauthenticate(pool, request.target(session.operator.id), credential)
                    .await?;
            reauthed.require(action.permission())?;
            (
                reauthed.operator_id,
                reauthed.username,
                Some(reauthed.method),
            )
        } else if kiosk.lock_mode == LockMode::Unattended {
            return Err(AppError::Validation(RAIL_REAUTH_REQUIRED_MESSAGE));
        } else {
            session.require(action.permission())?;
            (session.operator.id, session.operator.username.clone(), None)
        };
        Ok(Self {
            kiosk_id,
            session_id: session.session_id,
            session_operator_id: session.operator.id,
            operator_id,
            username,
            reauth_method,
        })
    }

    /// Locks the `Kiosk` row `FOR SHARE`, so a mode switch or takeover waits,
    /// and returns its mode. Checks again that the session is live and that
    /// an `Unattended` `Kiosk` was re-authenticated. Call it before taking
    /// the `Person` lock.
    pub async fn lock_kiosk(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<KioskMode, AppError> {
        let row: Option<(String, String, bool)> = sqlx::query_as(
            "SELECT k.mode, k.lock_mode,
                    EXISTS (
                        SELECT 1 FROM sessions AS s
                        WHERE s.id = $2 AND s.kiosk_id = k.id
                          AND s.revoked_at IS NULL
                          AND s.idle_expires_at > now()
                          AND s.absolute_expires_at > now())
             FROM kiosks AS k
             WHERE k.id = $1 AND k.is_active
             FOR SHARE OF k",
        )
        .bind(self.kiosk_id)
        .bind(self.session_id)
        .fetch_optional(&mut **tx)
        .await?;
        let (mode, lock_mode, live) = row.ok_or(AppError::NotFound)?;
        if !live {
            return Err(AppError::Unauthorized);
        }
        if parse_lock_mode(&lock_mode)? == LockMode::Unattended && self.reauth_method.is_none() {
            return Err(AppError::Validation(RAIL_REAUTH_REQUIRED_MESSAGE));
        }
        parse_mode(&mode)
    }

    /// Who authorized the action, for the `Audit Log` after state.
    pub fn audit_context(&self) -> Value {
        json!({
            "session_operator_id": self.session_operator_id,
            "reauth_method": self.reauth_method,
        })
    }
}

// ---------------------------------------------------------------------------
// Reasons
// ---------------------------------------------------------------------------

/// The 1-tap preset `Manual Check-In` reasons (FR-3 D5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualReasonCode {
    /// "Biometric opt-out"
    BiometricOptOut,
    /// "Scan fallback"
    ScanFallback,
    /// "Offline capture"
    OfflineCapture,
    /// "Other...", with a required note.
    Other,
}

impl ManualReasonCode {
    pub const ALL: [Self; 4] = [
        Self::BiometricOptOut,
        Self::ScanFallback,
        Self::OfflineCapture,
        Self::Other,
    ];

    /// The label the `Kiosk` shows.
    pub const fn label(self) -> &'static str {
        match self {
            Self::BiometricOptOut => "Biometric opt-out",
            Self::ScanFallback => "Scan fallback",
            Self::OfflineCapture => "Offline capture",
            Self::Other => "Other...",
        }
    }
}

/// A validated reason: a preset and an optional trimmed note, which `Other`
/// requires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualReason {
    code: ManualReasonCode,
    note: Option<String>,
}

impl ManualReason {
    /// Trims `note` and treats a blank one as absent. `Other` needs a note,
    /// and a note is at most [`settings::MAX_REASON_CHARS`] characters.
    pub fn new(code: ManualReasonCode, note: Option<&str>) -> Result<Self, AppError> {
        let note = note.map(str::trim).filter(|note| !note.is_empty());
        if note.is_some_and(|note| note.chars().count() > settings::MAX_REASON_CHARS) {
            return Err(AppError::Validation(NOTE_TOO_LONG_MESSAGE));
        }
        if code == ManualReasonCode::Other && note.is_none() {
            return Err(AppError::Validation(OTHER_NEEDS_NOTE_MESSAGE));
        }
        Ok(Self {
            code,
            note: note.map(str::to_owned),
        })
    }

    pub fn code(&self) -> ManualReasonCode {
        self.code
    }

    /// The `Audit Log` reason: the preset label, then the note when given.
    /// `Other` becomes `Other: <note>`.
    pub fn audit_text(&self) -> String {
        match (self.code, &self.note) {
            (ManualReasonCode::Other, Some(note)) => format!("Other: {note}"),
            (code, Some(note)) => format!("{}: {note}", code.label()),
            (code, None) => code.label().to_owned(),
        }
    }
}

// ---------------------------------------------------------------------------
// Transaction step
// ---------------------------------------------------------------------------

/// One manual entry to record and audit with [`record_manual_in`].
#[derive(Debug, Clone)]
pub struct ManualEntry<'a> {
    pub person_id: Uuid,
    pub kiosk_id: Uuid,
    /// The live `Kiosk` mode, or the mode captured with an offline entry.
    pub mode: KioskMode,
    /// Now, or the `Kiosk` time captured with an offline entry.
    pub recorded_at: DateTime<Utc>,
    /// Recorded on the `Attendance Record` and as the `Audit Log` actor.
    pub operator_id: Uuid,
    pub reason: &'a ManualReason,
    /// Records inside the cooldown, after the `Guard` confirmed the warning.
    pub allow_duplicate: bool,
    /// Flags an offline replay (FR-010).
    pub offline_queued: bool,
    /// JSON object added to the `Audit Log` after state, for example
    /// [`GuardAuthority::audit_context`]. Must not hold an `LRN` or the
    /// lookup text.
    pub audit_context: Value,
}

/// What [`record_manual_in`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum ManualOutcome {
    /// Written, not yet committed.
    Recorded(Box<ManualRecord>),
    /// Inside the cooldown and not allowed. Nothing was written.
    Duplicate(RecentDuplicate),
    /// `Check-Out` mode with no open session. Nothing was written.
    NoActiveCheckIn,
}

/// A recorded manual entry and its `Audit Log` row.
#[derive(Debug, Clone, PartialEq)]
pub struct ManualRecord {
    /// `CheckedIn` or `CheckedOut`. Pass it to [`super::publish_outcome`]
    /// and [`undo::issue_for_outcome`] after the commit.
    pub outcome: ScanOutcome,
    pub audit: AuditRecord,
    /// The duplicate that `allow_duplicate` overrode, if there was one.
    pub overridden_duplicate: Option<RecentDuplicate>,
}

/// Why a manual entry failed. Roll the transaction back.
#[derive(Debug, thiserror::Error)]
pub enum ManualEntryError {
    /// Unknown or inactive `Person`, or an entry older than the `Person`'s
    /// latest one ([`AttendanceError::OutOfOrder`]).
    #[error(transparent)]
    Attendance(#[from] AttendanceError),
    #[error("manual check-in audit error: {0}")]
    Audit(#[from] AuditError),
}

impl From<sqlx::Error> for ManualEntryError {
    fn from(err: sqlx::Error) -> Self {
        Self::Attendance(AttendanceError::Database(err))
    }
}

impl From<ManualEntryError> for AppError {
    fn from(err: ManualEntryError) -> Self {
        match err {
            ManualEntryError::Attendance(err) => err.into(),
            ManualEntryError::Audit(err) => AppError::Internal(err.into()),
        }
    }
}

/// Records `entry` as a manual check-in or check-out and appends its
/// `Audit Log` entry, both inside the caller's transaction. The attendance
/// rules are [`record_entry_in`]'s.
///
/// An entry older than the `Person`'s latest check-in or check-out is always
/// [`AttendanceError::OutOfOrder`], never a duplicate to confirm.
pub async fn record_manual_in(
    tx: &mut Transaction<'_, Postgres>,
    entry: &ManualEntry<'_>,
) -> Result<ManualOutcome, ManualEntryError> {
    let mut attendance = AttendanceEntry {
        person_id: entry.person_id,
        kiosk_id: entry.kiosk_id,
        mode: entry.mode,
        recorded_at: entry.recorded_at,
        method: EntryMethod::Manual {
            operator_id: entry.operator_id,
        },
        offline_queued: entry.offline_queued,
        allow_duplicate: false,
        visit: None,
    };
    let mut overridden_duplicate = None;
    // Try without the override first, so the Audit Log says whether it was
    // needed. A cooldown rejection wrote nothing and keeps the Person lock.
    let mut outcome = record_entry_in(tx, &attendance).await?;
    if let ScanOutcome::Cooldown {
        last_recorded_at, ..
    } = outcome
    {
        if entry.recorded_at < last_recorded_at {
            return Err(AttendanceError::OutOfOrder { last_recorded_at }.into());
        }
        let duplicate = manual_lookup::recent_duplicates(tx, &[entry.person_id], entry.recorded_at)
            .await?
            .remove(&entry.person_id)
            .ok_or(sqlx::Error::RowNotFound)?;
        if !entry.allow_duplicate {
            return Ok(ManualOutcome::Duplicate(duplicate));
        }
        overridden_duplicate = Some(duplicate);
        attendance.allow_duplicate = true;
        outcome = record_entry_in(tx, &attendance).await?;
    }

    let (action, record_id, before, after) = match &outcome {
        ScanOutcome::CheckedIn {
            session,
            guard_notice,
        } => {
            // A check-in over an open session also closes that one out.
            let (missed_before, missed_after) = match guard_notice {
                Some(GuardNotice::MissedCheckoutMarked { record_id, .. }) => (
                    json!({ "record_id": record_id, "status": "open" }),
                    json!({ "record_id": record_id, "status": "missed_checkout" }),
                ),
                None => (Value::Null, Value::Null),
            };
            (
                AUDIT_ACTION_MANUAL_CHECK_IN,
                session.record_id,
                json!({
                    "status": null,
                    "time_in": null,
                    "previous_session": missed_before,
                }),
                json!({
                    "status": "open",
                    "time_in": session.time_in,
                    "check_in_method": attendance.method.as_db_str(),
                    "check_in_kiosk_id": entry.kiosk_id,
                    "check_in_operator_id": entry.operator_id,
                    "previous_session": missed_after,
                }),
            )
        }
        ScanOutcome::CheckedOut { session } => (
            AUDIT_ACTION_MANUAL_CHECK_OUT,
            session.record_id,
            json!({
                "status": "open",
                "time_out": null,
                "check_out_method": null,
                "check_out_kiosk_id": null,
                "check_out_operator_id": null,
            }),
            json!({
                "status": "closed",
                "time_out": session.time_out,
                "check_out_method": attendance.method.as_db_str(),
                "check_out_kiosk_id": entry.kiosk_id,
                "check_out_operator_id": entry.operator_id,
            }),
        ),
        ScanOutcome::NoActiveCheckIn => return Ok(ManualOutcome::NoActiveCheckIn),
        // `allow_duplicate` never returns Cooldown.
        ScanOutcome::Cooldown { .. } => return Err(sqlx::Error::RowNotFound.into()),
    };
    let context = json!({
        "person_id": entry.person_id,
        "kiosk_id": entry.kiosk_id,
        "kiosk_mode": entry.mode,
        "manual_reason": entry.reason.code(),
        "offline_queued": entry.offline_queued,
        "duplicate_of": overridden_duplicate,
    });
    let audit = audit::append(
        tx,
        &AuditEntry::new(
            AuditActor::Operator(entry.operator_id),
            action,
            undo::AUDIT_ENTITY_TYPE,
            entry.reason.audit_text(),
        )
        .entity_id(record_id.to_string())
        .before(before)
        .after(control::merge(
            control::merge(after, context),
            entry.audit_context.clone(),
        )),
    )
    .await?;
    Ok(ManualOutcome::Recorded(Box::new(ManualRecord {
        outcome,
        audit,
        overridden_duplicate,
    })))
}

// ---------------------------------------------------------------------------
// Online Manual Check-In
// ---------------------------------------------------------------------------

/// `Manual Check-In` body. See the module docs for the JSON shape.
#[derive(Debug, Clone, Deserialize)]
pub struct ManualCheckInRequest {
    pub person_id: Uuid,
    pub reason: ManualReasonCode,
    #[serde(default)]
    pub note: Option<String>,
    /// The `Guard` saw the duplicate warning and wants to record anyway.
    #[serde(default)]
    pub confirm_duplicate: bool,
    #[serde(flatten)]
    pub reauth: ReauthRequest,
}

/// Who recorded a `Manual Check-In`, as returned to the `Kiosk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecordedBy {
    pub operator_id: Uuid,
    pub username: String,
    /// `password` or `pin`, or `null` when the `Attended` `Kiosk` session
    /// authorized it.
    pub reauth_method: Option<ReauthMethod>,
}

/// A committed `Manual Check-In`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ManualCheckedIn {
    /// The confirmation card, shaped like a face scan's.
    #[serde(flatten)]
    pub card: ScanResult,
    pub record_id: Uuid,
    pub reason: ManualReasonCode,
    /// The reason text stored in the `Audit Log`.
    pub audit_reason: String,
    pub audit_log_id: i64,
    /// Whether `confirm_duplicate` overrode a real duplicate.
    pub duplicate_confirmed: bool,
    pub recorded_by: RecordedBy,
}

/// Outcome of a `Manual Check-In` request.
#[derive(Debug, Clone, PartialEq)]
pub enum ManualCheckIn {
    Recorded(Box<ManualCheckedIn>),
    /// Needs `confirm_duplicate`. Nothing was written.
    NeedsConfirmation(RecentDuplicate),
}

/// HTTP 409 body of the duplicate warning.
#[derive(Debug, Serialize)]
struct DuplicateBody {
    error: &'static str,
    message: &'static str,
    recent_duplicate: RecentDuplicate,
}

impl IntoResponse for ManualCheckIn {
    fn into_response(self) -> Response {
        match self {
            Self::Recorded(recorded) => Json(recorded).into_response(),
            Self::NeedsConfirmation(recent_duplicate) => (
                StatusCode::CONFLICT,
                Json(DuplicateBody {
                    error: DUPLICATE_ERROR,
                    message: COOLDOWN_MESSAGE,
                    recent_duplicate,
                }),
            )
                .into_response(),
        }
    }
}

/// Records a `Manual Check-In` for `authority` in one transaction. After the
/// commit it pushes `attendance_updated` events and opens the Undo window.
pub async fn check_in(
    state: &AppState,
    authority: &GuardAuthority,
    person_id: Uuid,
    reason: &ManualReason,
    confirm_duplicate: bool,
) -> Result<ManualCheckIn, AppError> {
    let mut tx = state.pool.begin().await?;
    let mode = authority.lock_kiosk(&mut tx).await?;
    // Take the time under the Person lock, so a scan that commits while this
    // one waits is never later than this entry.
    lock_person(&mut tx, person_id).await?;
    let outcome = record_manual_in(
        &mut tx,
        &ManualEntry {
            person_id,
            kiosk_id: authority.kiosk_id,
            mode,
            recorded_at: Utc::now(),
            operator_id: authority.operator_id,
            reason,
            allow_duplicate: confirm_duplicate,
            offline_queued: false,
            audit_context: authority.audit_context(),
        },
    )
    .await?;
    let recorded = match outcome {
        ManualOutcome::Recorded(recorded) => recorded,
        // Dropping the transaction rolls it back. Nothing was written.
        ManualOutcome::Duplicate(duplicate) => {
            return Ok(ManualCheckIn::NeedsConfirmation(duplicate));
        }
        ManualOutcome::NoActiveCheckIn => {
            return Err(AppError::Conflict(NO_ACTIVE_CHECK_IN_MESSAGE));
        }
    };
    let (kind, session, guard_notice) = match recorded.outcome {
        ScanOutcome::CheckedIn {
            session,
            guard_notice,
        } => (ScanResultKind::CheckedIn, session, guard_notice),
        ScanOutcome::CheckedOut { session } => (ScanResultKind::CheckedOut, session, None),
        ScanOutcome::Cooldown { .. } | ScanOutcome::NoActiveCheckIn => {
            return Err(AppError::Internal(anyhow::anyhow!(
                "recorded manual entry has no session"
            )));
        }
    };
    let (full_name, photo_path): (String, Option<String>) = sqlx::query_as(
        "SELECT concat_ws(' ', p.given_name, p.middle_name, p.family_name, p.name_suffix),
                CASE WHEN ip.kiosk_photo_display THEN p.enrollment_photo_path END
         FROM people AS p JOIN institution_profile AS ip ON ip.id = 1
         WHERE p.id = $1",
    )
    .bind(person_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    tracing::info!(
        record_id = %session.record_id,
        kiosk_id = %authority.kiosk_id,
        operator_id = %authority.operator_id,
        outcome = ?kind,
        "manual check-in committed"
    );
    publish_outcome(&state.realtime, &state.pool, &recorded.outcome).await;
    // The entry is committed, so a failure here must not look like one.
    let undo = match undo::issue_for_outcome(
        &state.pool,
        &state.undo_tokens,
        authority.kiosk_id,
        &recorded.outcome,
    )
    .await
    {
        Ok(grant) => grant.map(|grant| KioskUndo {
            undo_token: grant.token,
            action: grant.action,
            expires_at: grant.expires_at,
        }),
        Err(err) => {
            tracing::error!(
                kiosk_id = %authority.kiosk_id,
                error = %err,
                "could not open the Guard Undo window"
            );
            None
        }
    };

    Ok(ManualCheckIn::Recorded(Box::new(ManualCheckedIn {
        card: ScanResult {
            confirmation: Some(Confirmation {
                full_name,
                recorded_at: session.time_out.unwrap_or(session.time_in),
                attendance_date: session.attendance_date,
                photo_path,
                undo,
                guard_notice: guard_notice.map(KioskGuardNotice::from),
            }),
            ..ScanResult::prompt_only(kind)
        },
        record_id: session.record_id,
        reason: reason.code(),
        audit_reason: recorded.audit.reason,
        audit_log_id: recorded.audit.id,
        duplicate_confirmed: recorded.overridden_duplicate.is_some(),
        recorded_by: RecordedBy {
            operator_id: authority.operator_id,
            username: authority.username.clone(),
            reauth_method: authority.reauth_method,
        },
    })))
}

/// Routes mounted under the application router.
pub fn routes() -> Router<AppState> {
    Router::new().route(MANUAL_CHECK_IN_PATH, post(check_in_handler))
}

async fn check_in_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<ManualCheckInRequest>,
) -> Result<ManualCheckIn, AppError> {
    let reason = ManualReason::new(body.reason, body.note.as_deref())?;
    let authority = GuardAuthority::authorize(
        &state.pool,
        &session,
        RailAction::ManualCheckIn,
        &body.reauth,
    )
    .await?;
    check_in(
        &state,
        &authority,
        body.person_id,
        &reason,
        body.confirm_duplicate,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fr_009_manual_reasons_match_the_presets() {
        assert_eq!(
            ManualReasonCode::ALL.map(ManualReasonCode::label),
            [
                "Biometric opt-out",
                "Scan fallback",
                "Offline capture",
                "Other..."
            ]
        );
        assert_eq!(
            ManualReasonCode::ALL.map(|code| json!(code)),
            [
                "biometric_opt_out",
                "scan_fallback",
                "offline_capture",
                "other"
            ]
        );
    }

    #[test]
    fn nfr_005_other_reason_needs_a_note_and_notes_are_bounded() {
        for note in [None, Some(""), Some("  \n")] {
            assert!(matches!(
                ManualReason::new(ManualReasonCode::Other, note),
                Err(AppError::Validation(OTHER_NEEDS_NOTE_MESSAGE))
            ));
        }
        let long = "x".repeat(settings::MAX_REASON_CHARS + 1);
        assert!(matches!(
            ManualReason::new(ManualReasonCode::ScanFallback, Some(&long)),
            Err(AppError::Validation(NOTE_TOO_LONG_MESSAGE))
        ));
        let text = |code, note| ManualReason::new(code, note).unwrap().audit_text();
        assert_eq!(
            text(ManualReasonCode::Other, Some(" Forgot glasses ")),
            "Other: Forgot glasses"
        );
        assert_eq!(
            text(ManualReasonCode::ScanFallback, Some("Low light")),
            "Scan fallback: Low light"
        );
        assert_eq!(
            text(ManualReasonCode::BiometricOptOut, Some(" ")),
            "Biometric opt-out"
        );
    }

    #[test]
    fn fr_009_request_defaults_to_no_duplicate_confirmation() {
        let body: ManualCheckInRequest = serde_json::from_value(json!({
            "person_id": Uuid::nil(),
            "reason": "scan_fallback",
            "pin": "480317",
        }))
        .unwrap();
        assert!(!body.confirm_duplicate);
        assert!(body.reauth.credential().is_ok());
        assert!(!format!("{body:?}").contains("480317"));
    }
}
