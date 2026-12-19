//! Audited post-log Guard Undo (FR-006, FR-008, NFR-002, NFR-005).
//!
//! Every committed check-in or check-out opens a short Guard Undo window
//! (`undo_window_seconds`, default 30s). The window is an [`UndoGrant`] held
//! in the in-process [`UndoTokenStore`] on [`crate::AppState`]:
//!
//! 1. After a scan commits, the `Kiosk` handler calls [`issue_for_outcome`]
//!    (or [`UndoTokenStore::issue`]) and sends the grant to the `Kiosk` with
//!    the confirmation card. The grant names the record, the `Person`, the
//!    issuing `Kiosk`, whether it undoes a check-in or a check-out, and when
//!    the window closes.
//! 2. The `Guard` taps Undo and a 1-tap preset reason ([`UndoReasonCode`]).
//!    The `Kiosk` calls `POST /api/kiosks/current/undo` (see
//!    [`super::undo_http`]). [`authorize`] checks the token before any
//!    re-authentication, then requires `kiosk.undo`: from the `Kiosk`
//!    session on an `Attended` `Kiosk`, or from a password or PIN
//!    re-authentication on an `Unattended` one.
//! 3. [`undo`] claims the token, so a second tap or a second `Kiosk` cannot
//!    use it at the same time, and runs one transaction. Undo never deletes
//!    a row: it marks an `open` check-in `voided`, or reverts a `closed`
//!    check-out to `open` with an empty `time_out`. It refuses to void a
//!    check-in that already has a check-out. The change and its
//!    `attendance.undo_check_in` or `attendance.undo_check_out` `Audit Log`
//!    entry (before and after JSON) commit together.
//! 4. Only after the commit is the token consumed for good and an
//!    `attendance_updated` event with [`AttendanceChange::Undone`] pushed to
//!    the live `Admin` dashboard. If anything fails first, the transaction
//!    rolls back and the claim puts the token back, so the `Guard` can retry
//!    inside the same window.
//!
//! Locks are taken in this order: the `Kiosk` row (`FOR SHARE`, so a
//! concurrent mode switch or takeover waits), the per-`Person` attendance
//! lock ([`super::lock_person`], so Undo serializes with scans), then the
//! record row. Writers that hold the `Person` lock must not then lock a
//! `kiosks` row `FOR UPDATE`.
//!
//! Tokens live only in memory. A server restart ends every open window,
//! which is safe because the window is at most five minutes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{ScanOutcome, SessionSummary, lock_person};
use crate::audit::{self, AuditActor, AuditEntry, AuditError};
use crate::auth::reauth::{self, ReauthMethod};
use crate::auth::{AuthSession, Permission, ReauthRequest};
use crate::error::AppError;
use crate::kiosks::{LockMode, control};
use crate::realtime::{AttendanceChange, RealtimeBus};
use crate::settings;

/// `audit_log.entity_type` for Guard Undo entries.
pub const AUDIT_ENTITY_TYPE: &str = "attendance_record";
/// `audit_log.action` for a voided check-in.
pub const AUDIT_ACTION_UNDO_CHECK_IN: &str = "attendance.undo_check_in";
/// `audit_log.action` for a reverted check-out.
pub const AUDIT_ACTION_UNDO_CHECK_OUT: &str = "attendance.undo_check_out";

/// Message for an unknown, used, or other-`Kiosk` Undo token.
pub const UNDO_UNAVAILABLE_MESSAGE: &str = "This Undo is no longer available.";
/// Message for an Undo token past its window.
pub const UNDO_EXPIRED_MESSAGE: &str = "The Undo window has closed.";
/// Message for an Undo on an `Unattended` `Kiosk` without re-authentication.
pub const UNDO_REAUTH_REQUIRED_MESSAGE: &str =
    "Re-authenticate with a password or PIN to undo on an Unattended Kiosk.";
/// Message for voiding a check-in whose session already has a check-out.
pub const UNDO_CHECK_IN_HAS_CHECK_OUT_MESSAGE: &str =
    "This check-in already has a check-out. Undo the check-out first.";
/// Message for a record that changed since the scan in a way Undo cannot
/// reverse.
pub const UNDO_RECORD_CHANGED_MESSAGE: &str =
    "This Attendance Record changed after the scan and cannot be undone.";
/// Message for reverting a check-out while a newer session is open.
pub const UNDO_NEWER_OPEN_SESSION_MESSAGE: &str =
    "This Person has a newer open check-in, so the check-out cannot be reverted.";
/// Message for reverting a check-out whose `PASS_NO` was already handed to
/// another open visit.
pub const UNDO_PASS_NO_IN_USE_MESSAGE: &str = "This Visitor pass is already in use on another open visit, so the check-out cannot be reverted.";
/// Message for an `"Other..."` reason without a note.
pub const UNDO_OTHER_NEEDS_NOTE_MESSAGE: &str = "Describe the reason when choosing Other.";
/// Message for a note longer than [`settings::MAX_REASON_CHARS`].
pub const UNDO_NOTE_TOO_LONG_MESSAGE: &str = "The Undo note must be at most 1000 characters.";

/// Random bytes in an Undo token.
const TOKEN_BYTES: usize = 16;

/// What an Undo reverses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UndoAction {
    /// Void the `open` session the scan created.
    CheckIn,
    /// Revert the check-out the scan recorded, reopening the session.
    CheckOut,
}

impl UndoAction {
    /// The `Audit Log` action for this Undo.
    pub const fn audit_action(self) -> &'static str {
        match self {
            Self::CheckIn => AUDIT_ACTION_UNDO_CHECK_IN,
            Self::CheckOut => AUDIT_ACTION_UNDO_CHECK_OUT,
        }
    }
}

/// A random, opaque Undo token. Sent as 32 lowercase hex characters.
/// `Debug` is redacted.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct UndoToken([u8; TOKEN_BYTES]);

impl UndoToken {
    /// Draws a fresh token from the operating system's CSPRNG.
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = [0u8; TOKEN_BYTES];
        getrandom::fill(&mut bytes)?;
        Ok(Self(bytes))
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Parses 32 hex characters. Anything else is `None`.
    pub fn from_hex(value: &str) -> Option<Self> {
        if value.len() != TOKEN_BYTES * 2 || !value.is_ascii() {
            return None;
        }
        let mut bytes = [0u8; TOKEN_BYTES];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self(bytes))
    }
}

impl std::fmt::Debug for UndoToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UndoToken(<redacted>)")
    }
}

impl Serialize for UndoToken {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

/// One open Guard Undo window, as sent to the `Kiosk`.
///
/// JSON: `{"undo_token", "record_id", "person_id", "kiosk_id", "action",
/// "issued_at", "expires_at"}`, with `action` `check_in` or `check_out`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct UndoGrant {
    #[serde(rename = "undo_token")]
    pub token: UndoToken,
    pub record_id: Uuid,
    pub person_id: Uuid,
    /// Only a session on this `Kiosk` may use the token.
    pub kiosk_id: Uuid,
    pub action: UndoAction,
    pub issued_at: DateTime<Utc>,
    /// The token works strictly before this instant.
    pub expires_at: DateTime<Utc>,
}

impl UndoGrant {
    /// Whether a request at `at` is inside the window.
    pub fn is_open_at(&self, at: DateTime<Utc>) -> bool {
        at < self.expires_at
    }
}

/// In-process store of open Guard Undo windows. Cheap to clone (one `Arc`).
/// Clones share the same tokens.
#[derive(Clone, Default)]
pub struct UndoTokenStore {
    inner: Arc<Mutex<HashMap<UndoToken, UndoGrant>>>,
}

impl std::fmt::Debug for UndoTokenStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UndoTokenStore")
            .field("open", &self.len())
            .finish()
    }
}

impl UndoTokenStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn grants(&self) -> MutexGuard<'_, HashMap<UndoToken, UndoGrant>> {
        // The map stays consistent even if a holder panicked: every critical
        // section is a single insert or remove.
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Opens an Undo window of `window` from `issued_at` and returns its
    /// grant. Also drops windows that closed before `issued_at`.
    pub fn issue(
        &self,
        record_id: Uuid,
        person_id: Uuid,
        kiosk_id: Uuid,
        action: UndoAction,
        issued_at: DateTime<Utc>,
        window: TimeDelta,
    ) -> Result<UndoGrant, UndoError> {
        let grant = UndoGrant {
            token: UndoToken::generate()?,
            record_id,
            person_id,
            kiosk_id,
            action,
            issued_at,
            expires_at: issued_at + window,
        };
        let mut grants = self.grants();
        grants.retain(|_, open| open.is_open_at(issued_at));
        grants.insert(grant.token, grant);
        Ok(grant)
    }

    /// Opens an Undo window for the session a recorded scan created or
    /// closed. `None` for a rejected scan, which wrote nothing.
    pub fn issue_for_outcome(
        &self,
        kiosk_id: Uuid,
        outcome: &ScanOutcome,
        issued_at: DateTime<Utc>,
        window: TimeDelta,
    ) -> Result<Option<UndoGrant>, UndoError> {
        let (session, action) = match outcome {
            ScanOutcome::CheckedIn { session, .. } => (session, UndoAction::CheckIn),
            ScanOutcome::CheckedOut { session } => (session, UndoAction::CheckOut),
            ScanOutcome::Cooldown { .. } | ScanOutcome::NoActiveCheckIn => return Ok(None),
        };
        self.issue(
            session.record_id,
            session.person_id,
            kiosk_id,
            action,
            issued_at,
            window,
        )
        .map(Some)
    }

    /// The open grant for `token` on `kiosk_id` at `at`, without claiming
    /// it. Use it to fail fast before re-authentication.
    pub fn check(
        &self,
        token: &str,
        kiosk_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<UndoGrant, UndoError> {
        let token = UndoToken::from_hex(token.trim()).ok_or(UndoError::Unavailable)?;
        let grants = self.grants();
        let grant = grants
            .get(&token)
            .filter(|grant| grant.kiosk_id == kiosk_id)
            .ok_or(UndoError::Unavailable)?;
        if grant.is_open_at(at) {
            Ok(*grant)
        } else {
            Err(UndoError::Expired)
        }
    }

    /// Takes the open grant for `token` on `kiosk_id` at `at` out of the
    /// store. Drop the claim to put it back, or call [`UndoClaim::consume`]
    /// once the Undo committed. An expired token is removed for good.
    pub fn claim(
        &self,
        token: &str,
        kiosk_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<UndoClaim, UndoError> {
        let token = UndoToken::from_hex(token.trim()).ok_or(UndoError::Unavailable)?;
        let mut grants = self.grants();
        match grants.get(&token) {
            Some(grant) if grant.kiosk_id == kiosk_id => {
                let grant = grants.remove(&token).expect("grant was just found");
                if grant.is_open_at(at) {
                    Ok(UndoClaim {
                        store: self.clone(),
                        grant: Some(grant),
                    })
                } else {
                    Err(UndoError::Expired)
                }
            }
            _ => Err(UndoError::Unavailable),
        }
    }

    /// Ends every open window for `record_id`, for example after an
    /// `Operator` correction made them meaningless. Returns how many ended.
    pub fn revoke_record(&self, record_id: Uuid) -> usize {
        let mut grants = self.grants();
        let before = grants.len();
        grants.retain(|_, grant| grant.record_id != record_id);
        before - grants.len()
    }

    /// Number of stored grants, including any not yet purged after expiry.
    pub fn len(&self) -> usize {
        self.grants().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn restore(&self, grant: UndoGrant) {
        self.grants().entry(grant.token).or_insert(grant);
    }
}

/// A grant taken out of the [`UndoTokenStore`] while its Undo runs.
/// Dropping it without [`UndoClaim::consume`] puts the token back, so a
/// rolled-back Undo can be retried inside the same window.
#[derive(Debug)]
pub struct UndoClaim {
    store: UndoTokenStore,
    grant: Option<UndoGrant>,
}

impl UndoClaim {
    pub fn grant(&self) -> &UndoGrant {
        self.grant
            .as_ref()
            .expect("claim holds its grant until consumed")
    }

    /// Ends the window for good. Call only after the Undo committed.
    pub fn consume(mut self) -> UndoGrant {
        self.grant
            .take()
            .expect("claim holds its grant until consumed")
    }
}

impl Drop for UndoClaim {
    fn drop(&mut self) {
        if let Some(grant) = self.grant.take() {
            self.store.restore(grant);
        }
    }
}

/// The current Guard Undo window from the `Institution Profile`.
pub async fn undo_window(pool: &PgPool) -> Result<TimeDelta, sqlx::Error> {
    let seconds: i32 =
        sqlx::query_scalar("SELECT undo_window_seconds FROM institution_profile WHERE id = 1")
            .fetch_one(pool)
            .await?;
    Ok(TimeDelta::seconds(i64::from(seconds)))
}

/// Opens the Undo window for a committed scan outcome with the configured
/// window, starting now. Call it after the scan's transaction commits and
/// send the grant to the `Kiosk`. `None` for a rejected scan.
pub async fn issue_for_outcome(
    pool: &PgPool,
    store: &UndoTokenStore,
    kiosk_id: Uuid,
    outcome: &ScanOutcome,
) -> Result<Option<UndoGrant>, UndoError> {
    if !outcome.is_recorded() {
        return Ok(None);
    }
    let window = undo_window(pool).await?;
    store.issue_for_outcome(kiosk_id, outcome, Utc::now(), window)
}

/// The 1-tap preset Undo reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UndoReasonCode {
    /// "Wrong person matched"
    WrongPersonMatched,
    /// "Accidental scan"
    AccidentalScan,
    /// "Other...", with a required note.
    Other,
}

impl UndoReasonCode {
    pub const ALL: [UndoReasonCode; 3] =
        [Self::WrongPersonMatched, Self::AccidentalScan, Self::Other];

    /// The label the `Kiosk` shows.
    pub const fn label(self) -> &'static str {
        match self {
            Self::WrongPersonMatched => "Wrong person matched",
            Self::AccidentalScan => "Accidental scan",
            Self::Other => "Other...",
        }
    }
}

/// A validated Undo reason: a preset and an optional trimmed note, which
/// `Other` requires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoReason {
    pub code: UndoReasonCode,
    pub note: Option<String>,
}

impl UndoReason {
    /// Trims `note` and treats a blank one as absent. `Other` needs a note,
    /// and a note is at most [`settings::MAX_REASON_CHARS`] characters.
    pub fn new(code: UndoReasonCode, note: Option<&str>) -> Result<Self, UndoError> {
        let note = note.map(str::trim).filter(|note| !note.is_empty());
        if let Some(note) = note
            && note.chars().count() > settings::MAX_REASON_CHARS
        {
            return Err(UndoError::InvalidReason(UNDO_NOTE_TOO_LONG_MESSAGE));
        }
        if code == UndoReasonCode::Other && note.is_none() {
            return Err(UndoError::InvalidReason(UNDO_OTHER_NEEDS_NOTE_MESSAGE));
        }
        Ok(Self {
            code,
            note: note.map(str::to_owned),
        })
    }

    /// The `Audit Log` reason: the preset label, then the note when given.
    /// `Other` becomes `Other: <note>`.
    pub fn audit_text(&self) -> String {
        match (self.code, &self.note) {
            (UndoReasonCode::Other, Some(note)) => format!("Other: {note}"),
            (code, Some(note)) => format!("{}: {note}", code.label()),
            (code, None) => code.label().to_owned(),
        }
    }
}

/// Who performs an Undo, checked by [`authorize`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoAuthority {
    pub kiosk_id: Uuid,
    pub session_id: Uuid,
    /// The `Operator` who activated the `Kiosk`.
    pub session_operator_id: Uuid,
    /// The `Operator` recorded as the `Audit Log` actor. Differs from the
    /// session's when another `Guard` re-authenticated.
    pub operator_id: Uuid,
    pub username: String,
    /// `None` when the `Kiosk` session itself authorized the Undo
    /// (`Attended` only).
    pub reauth_method: Option<ReauthMethod>,
}

/// Who performed an Undo, as returned to the `Kiosk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UndoActor {
    pub operator_id: Uuid,
    pub username: String,
    /// `password` or `pin`, or `null` when the `Attended` `Kiosk` session
    /// authorized the Undo.
    pub reauth_method: Option<ReauthMethod>,
}

/// Authorizes a Guard Undo from a `Kiosk` session.
///
/// Checks the token first, so an expired or unknown one never spends a
/// lockout attempt. Then requires `kiosk.undo` from:
///
/// - a password or PIN re-authentication when the body carries one
///   (`username` optional, defaulting to the session's `Operator`), on any
///   `Kiosk`;
/// - otherwise the `Kiosk` session itself, which only an `Attended` `Kiosk`
///   allows. An `Unattended` `Kiosk` answers HTTP 422 asking for
///   re-authentication.
///
/// [`undo`] checks the lock mode again under the `Kiosk` row lock.
pub async fn authorize(
    pool: &PgPool,
    store: &UndoTokenStore,
    session: &AuthSession,
    token: &str,
    request: &ReauthRequest,
    requested_at: DateTime<Utc>,
) -> Result<UndoAuthority, AppError> {
    let kiosk_id = control::kiosk_of(session)?;
    store.check(token, kiosk_id, requested_at)?;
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
            reauth::reauthenticate(pool, request.target(session.operator.id), credential).await?;
        reauthed.require(Permission::KioskUndo)?;
        (
            reauthed.operator_id,
            reauthed.username,
            Some(reauthed.method),
        )
    } else if kiosk.lock_mode == LockMode::Unattended {
        return Err(UndoError::ReauthRequired.into());
    } else {
        session.require(Permission::KioskUndo)?;
        (session.operator.id, session.operator.username.clone(), None)
    };

    Ok(UndoAuthority {
        kiosk_id,
        session_id: session.session_id,
        session_operator_id: session.operator.id,
        operator_id,
        username,
        reauth_method,
    })
}

/// A completed Guard Undo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Undone {
    pub action: UndoAction,
    /// The record's status after the Undo: `voided` or `open`.
    pub status: &'static str,
    /// The record after the Undo. `time_out` is always `null`.
    pub record: SessionSummary,
    pub reason: UndoReasonCode,
    /// The reason text stored in the `Audit Log`.
    pub audit_reason: String,
    /// `Audit Log` row id.
    pub audit_log_id: i64,
    /// When the Undo committed (the `Audit Log` timestamp).
    pub undone_at: DateTime<Utc>,
    pub undone_by: UndoActor,
}

/// Why an Undo was refused or failed. Refusals wrote nothing.
#[derive(Debug, thiserror::Error)]
pub enum UndoError {
    /// Unknown or already used token, or one issued to another `Kiosk`.
    #[error("undo token is not available")]
    Unavailable,
    #[error("undo window has closed")]
    Expired,
    #[error("invalid undo reason: {0}")]
    InvalidReason(&'static str),
    /// An `Unattended` `Kiosk` needs password or PIN re-authentication.
    #[error("undo needs re-authentication on an unattended kiosk")]
    ReauthRequired,
    /// The `Kiosk` session ended (for example a takeover) mid-request.
    #[error("kiosk session is no longer live")]
    SessionEnded,
    #[error("kiosk not found or inactive")]
    KioskNotFound,
    /// The check-in's session already has a check-out.
    #[error("check-in already has a check-out")]
    CheckInHasCheckOut,
    /// The record is no longer in the state the scan left it in.
    #[error("attendance record changed since the scan")]
    RecordChanged,
    /// Reverting the check-out would leave two open sessions.
    #[error("person has a newer open session")]
    NewerOpenSession,
    /// Reverting the check-out would collide with another open visit using the
    /// same `PASS_NO`.
    #[error("visitor pass is already in use on another open visit")]
    PassNoInUse,
    #[error("undo audit error: {0}")]
    Audit(#[from] AuditError),
    #[error("undo database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("undo token generation error: {0}")]
    Random(#[from] getrandom::Error),
}

impl From<UndoError> for AppError {
    fn from(err: UndoError) -> Self {
        match err {
            UndoError::Unavailable => AppError::Conflict(UNDO_UNAVAILABLE_MESSAGE),
            UndoError::Expired => AppError::Conflict(UNDO_EXPIRED_MESSAGE),
            UndoError::InvalidReason(message) => AppError::Validation(message),
            UndoError::ReauthRequired => AppError::Validation(UNDO_REAUTH_REQUIRED_MESSAGE),
            UndoError::SessionEnded => AppError::Unauthorized,
            UndoError::KioskNotFound => AppError::NotFound,
            UndoError::CheckInHasCheckOut => {
                AppError::Conflict(UNDO_CHECK_IN_HAS_CHECK_OUT_MESSAGE)
            }
            UndoError::RecordChanged => AppError::Conflict(UNDO_RECORD_CHANGED_MESSAGE),
            UndoError::NewerOpenSession => AppError::Conflict(UNDO_NEWER_OPEN_SESSION_MESSAGE),
            UndoError::PassNoInUse => AppError::Conflict(UNDO_PASS_NO_IN_USE_MESSAGE),
            UndoError::Audit(err) => AppError::Internal(err.into()),
            UndoError::Database(err) => AppError::Database(err),
            UndoError::Random(err) => AppError::Internal(anyhow::anyhow!("{err}")),
        }
    }
}

/// Runs a Guard Undo for `token` on behalf of `authority`.
///
/// Claims the token at `requested_at`, applies the Undo and its `Audit Log`
/// entry in one transaction, consumes the token after the commit, and then
/// publishes [`AttendanceChange::Undone`] on `bus`. On any error the
/// transaction rolls back and the token stays usable until it expires.
pub async fn undo(
    pool: &PgPool,
    bus: &RealtimeBus,
    store: &UndoTokenStore,
    authority: &UndoAuthority,
    token: &str,
    reason: &UndoReason,
    requested_at: DateTime<Utc>,
) -> Result<Undone, UndoError> {
    let claim = store.claim(token, authority.kiosk_id, requested_at)?;
    let grant = *claim.grant();

    let mut tx = pool.begin().await?;
    lock_live_kiosk(&mut tx, authority).await?;
    lock_person(&mut tx, grant.person_id).await?;
    let before = LockedRecord::load(&mut tx, grant.record_id)
        .await?
        .filter(|record| record.person_id == grant.person_id)
        .ok_or(UndoError::RecordChanged)?;

    let (before_state, after_state, status) = match grant.action {
        UndoAction::CheckIn => void_check_in(&mut tx, &before).await?,
        UndoAction::CheckOut => revert_check_out(&mut tx, &before).await?,
    };

    let audit_reason = reason.audit_text();
    let context = json!({
        "undo_action": grant.action,
        "undo_reason": reason.code,
        "kiosk_id": authority.kiosk_id,
        "undo_issued_at": grant.issued_at,
        "session_operator_id": authority.session_operator_id,
        "reauth_method": authority.reauth_method,
    });
    let entry = audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Operator(authority.operator_id),
            grant.action.audit_action(),
            AUDIT_ENTITY_TYPE,
            audit_reason.as_str(),
        )
        .entity_id(grant.record_id.to_string())
        .before(before_state)
        .after(control::merge(after_state, context)),
    )
    .await?;
    tx.commit().await?;
    claim.consume();

    tracing::info!(
        record_id = %grant.record_id,
        kiosk_id = %authority.kiosk_id,
        operator_id = %authority.operator_id,
        action = ?grant.action,
        "guard undo committed"
    );
    bus.publish_attendance_updated(pool, grant.record_id, AttendanceChange::Undone)
        .await;

    Ok(Undone {
        action: grant.action,
        status,
        record: SessionSummary {
            record_id: before.id,
            person_id: before.person_id,
            attendance_date: before.attendance_date,
            time_in: before.time_in,
            time_out: None,
        },
        reason: reason.code,
        audit_reason: entry.reason,
        audit_log_id: entry.id,
        undone_at: entry.occurred_at,
        undone_by: UndoActor {
            operator_id: authority.operator_id,
            username: authority.username.clone(),
            reauth_method: authority.reauth_method,
        },
    })
}

/// Locks the `Kiosk` row `FOR SHARE`, checks the session is still live, and
/// enforces re-authentication on an `Unattended` `Kiosk`.
async fn lock_live_kiosk(
    tx: &mut Transaction<'_, Postgres>,
    authority: &UndoAuthority,
) -> Result<(), UndoError> {
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT k.lock_mode,
                EXISTS (
                    SELECT 1 FROM sessions AS s
                    WHERE s.id = $2 AND s.kiosk_id = k.id
                      AND s.revoked_at IS NULL
                      AND s.idle_expires_at > now()
                      AND s.absolute_expires_at > now()) AS live
         FROM kiosks AS k
         WHERE k.id = $1 AND k.is_active
         FOR SHARE OF k",
    )
    .bind(authority.kiosk_id)
    .bind(authority.session_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (lock_mode, live) = row.ok_or(UndoError::KioskNotFound)?;
    if !live {
        return Err(UndoError::SessionEnded);
    }
    if LockMode::from_db(&lock_mode) == Some(LockMode::Unattended)
        && authority.reauth_method.is_none()
    {
        return Err(UndoError::ReauthRequired);
    }
    Ok(())
}

/// The record an Undo changes, locked `FOR UPDATE`.
#[derive(Debug, sqlx::FromRow)]
struct LockedRecord {
    id: Uuid,
    person_id: Uuid,
    attendance_date: NaiveDate,
    time_in: DateTime<Utc>,
    time_out: Option<DateTime<Utc>>,
    status: String,
    check_out_method: Option<String>,
    check_out_kiosk_id: Option<Uuid>,
    check_out_operator_id: Option<Uuid>,
}

impl LockedRecord {
    async fn load(
        tx: &mut Transaction<'_, Postgres>,
        record_id: Uuid,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as(
            "SELECT id, person_id, attendance_date, time_in, time_out, status,
                    check_out_method, check_out_kiosk_id, check_out_operator_id
             FROM attendance_records WHERE id = $1 FOR UPDATE",
        )
        .bind(record_id)
        .fetch_optional(&mut **tx)
        .await
    }

    /// The check-out fields an Undo records before and after.
    fn check_out_state(&self) -> Value {
        json!({
            "status": self.status,
            "time_out": self.time_out,
            "check_out_method": self.check_out_method,
            "check_out_kiosk_id": self.check_out_kiosk_id,
            "check_out_operator_id": self.check_out_operator_id,
        })
    }
}

/// Marks an `open` check-in `voided`, keeping the row.
async fn void_check_in(
    tx: &mut Transaction<'_, Postgres>,
    record: &LockedRecord,
) -> Result<(Value, Value, &'static str), UndoError> {
    match record.status.as_str() {
        "open" if record.time_out.is_none() => {}
        "closed" => return Err(UndoError::CheckInHasCheckOut),
        _ => return Err(UndoError::RecordChanged),
    }
    let updated = sqlx::query(
        "UPDATE attendance_records SET status = 'voided'
         WHERE id = $1 AND status = 'open' AND time_out IS NULL",
    )
    .bind(record.id)
    .execute(&mut **tx)
    .await?;
    expect_one_row(updated.rows_affected())?;
    Ok((
        json!({ "status": record.status, "time_out": record.time_out }),
        json!({ "status": "voided", "time_out": null }),
        "voided",
    ))
}

/// Reverts a `closed` check-out to `open` with empty check-out fields.
async fn revert_check_out(
    tx: &mut Transaction<'_, Postgres>,
    record: &LockedRecord,
) -> Result<(Value, Value, &'static str), UndoError> {
    if record.status != "closed" || record.time_out.is_none() {
        return Err(UndoError::RecordChanged);
    }
    // Read under the `Person` lock, so no scan can open a session between
    // this check and the update.
    let newer_open: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM attendance_records
             WHERE person_id = $1 AND status = 'open' AND id <> $2)",
    )
    .bind(record.person_id)
    .bind(record.id)
    .fetch_one(&mut **tx)
    .await?;
    if newer_open {
        return Err(UndoError::NewerOpenSession);
    }
    let updated = sqlx::query(
        "UPDATE attendance_records
         SET status = 'open', time_out = NULL, check_out_method = NULL,
             check_out_kiosk_id = NULL, check_out_operator_id = NULL
         WHERE id = $1 AND status = 'closed'",
    )
    .bind(record.id)
    .execute(&mut **tx)
    .await
    .map_err(|err| match &err {
        sqlx::Error::Database(db_err)
            if db_err.code().as_deref() == Some("23505")
                && db_err.constraint() == Some("attendance_records_open_pass_no_key") =>
        {
            UndoError::PassNoInUse
        }
        _ => UndoError::Database(err),
    })?;
    expect_one_row(updated.rows_affected())?;
    Ok((
        record.check_out_state(),
        json!({
            "status": "open",
            "time_out": null,
            "check_out_method": null,
            "check_out_kiosk_id": null,
            "check_out_operator_id": null,
        }),
        "open",
    ))
}

/// The row lock guarantees the state read above. A miss means a writer
/// skipped the locks, so fail the transaction rather than report an Undo
/// that did not happen.
fn expect_one_row(rows: u64) -> Result<(), UndoError> {
    if rows == 1 {
        Ok(())
    } else {
        Err(UndoError::RecordChanged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 10, 0, 0, second).unwrap()
    }

    fn issue(store: &UndoTokenStore, kiosk: u128, issued_at: DateTime<Utc>) -> UndoGrant {
        store
            .issue(
                Uuid::from_u128(1),
                Uuid::from_u128(2),
                Uuid::from_u128(kiosk),
                UndoAction::CheckIn,
                issued_at,
                TimeDelta::seconds(30),
            )
            .unwrap()
    }

    #[test]
    fn fr_006_undo_token_hex_round_trips_and_debug_is_redacted() {
        let token = UndoToken::generate().unwrap();
        let hex = token.to_hex();
        assert_eq!(hex.len(), 32);
        assert_eq!(UndoToken::from_hex(&hex), Some(token));
        assert_eq!(UndoToken::from_hex("zz"), None);
        assert_eq!(UndoToken::from_hex(&"g".repeat(32)), None);
        assert!(!format!("{token:?}").contains(&hex));
        assert_eq!(serde_json::to_value(token).unwrap(), json!(hex));
    }

    #[test]
    fn fr_006_undo_window_is_exclusive_of_its_end() {
        let store = UndoTokenStore::new();
        let grant = issue(&store, 9, at(0));
        let hex = grant.token.to_hex();
        let kiosk = Uuid::from_u128(9);
        assert_eq!(grant.expires_at, at(30));
        assert_eq!(store.check(&hex, kiosk, at(29)).unwrap(), grant);
        assert!(matches!(
            store.check(&hex, kiosk, at(30)),
            Err(UndoError::Expired)
        ));
        // Claiming an expired token removes it for good.
        assert!(matches!(
            store.claim(&hex, kiosk, at(31)),
            Err(UndoError::Expired)
        ));
        assert!(store.is_empty());
    }

    #[test]
    fn fr_006_undo_token_is_bound_to_its_kiosk() {
        let store = UndoTokenStore::new();
        let hex = issue(&store, 9, at(0)).token.to_hex();
        for wrong in [Uuid::from_u128(8), Uuid::nil()] {
            assert!(matches!(
                store.check(&hex, wrong, at(1)),
                Err(UndoError::Unavailable)
            ));
            assert!(matches!(
                store.claim(&hex, wrong, at(1)),
                Err(UndoError::Unavailable)
            ));
        }
        assert_eq!(store.len(), 1);
        assert!(matches!(
            store.check("not-a-token", Uuid::from_u128(9), at(1)),
            Err(UndoError::Unavailable)
        ));
    }

    #[test]
    fn fr_006_dropped_claim_restores_token_and_consumed_claim_does_not() {
        let store = UndoTokenStore::new();
        let kiosk = Uuid::from_u128(9);
        let hex = issue(&store, 9, at(0)).token.to_hex();

        let claim = store.claim(&hex, kiosk, at(1)).unwrap();
        // While claimed, nobody else can use it.
        assert!(matches!(
            store.claim(&hex, kiosk, at(1)),
            Err(UndoError::Unavailable)
        ));
        drop(claim);
        let claim = store.claim(&hex, kiosk, at(2)).unwrap();
        claim.consume();
        assert!(matches!(
            store.check(&hex, kiosk, at(3)),
            Err(UndoError::Unavailable)
        ));
        assert!(store.is_empty());
    }

    #[test]
    fn fr_006_issue_purges_closed_windows_and_revoke_record_ends_open_ones() {
        let store = UndoTokenStore::new();
        issue(&store, 9, at(0));
        issue(&store, 9, at(40));
        assert_eq!(store.len(), 1, "the first window closed at 30s");
        assert_eq!(store.revoke_record(Uuid::from_u128(1)), 1);
        assert!(store.is_empty());
    }

    #[test]
    fn fr_006_only_recorded_scans_open_an_undo_window() {
        let store = UndoTokenStore::new();
        let kiosk = Uuid::from_u128(9);
        let session = SessionSummary {
            record_id: Uuid::from_u128(1),
            person_id: Uuid::from_u128(2),
            attendance_date: NaiveDate::from_ymd_opt(2026, 3, 10).unwrap(),
            time_in: at(0),
            time_out: Some(at(5)),
        };
        let window = TimeDelta::seconds(30);
        let out = store
            .issue_for_outcome(kiosk, &ScanOutcome::CheckedOut { session }, at(5), window)
            .unwrap()
            .unwrap();
        assert_eq!(out.action, UndoAction::CheckOut);
        assert_eq!(out.record_id, session.record_id);
        assert_eq!(out.kiosk_id, kiosk);
        let rejected = ScanOutcome::Cooldown {
            last_recorded_at: at(0),
            cooldown_seconds: 60,
        };
        assert_eq!(
            store
                .issue_for_outcome(kiosk, &rejected, at(5), window)
                .unwrap(),
            None
        );
        let json = serde_json::to_value(out).unwrap();
        assert_eq!(json["action"], "check_out");
        assert_eq!(json["undo_token"], json!(out.token.to_hex()));
    }

    #[test]
    fn fr_006_preset_reasons_and_other_needs_a_note() {
        assert_eq!(
            UndoReasonCode::ALL.map(UndoReasonCode::label),
            ["Wrong person matched", "Accidental scan", "Other..."]
        );
        let wrong = UndoReason::new(UndoReasonCode::WrongPersonMatched, Some("  ")).unwrap();
        assert_eq!(wrong.note, None);
        assert_eq!(wrong.audit_text(), "Wrong person matched");
        let noted = UndoReason::new(UndoReasonCode::AccidentalScan, Some(" bag strap ")).unwrap();
        assert_eq!(noted.audit_text(), "Accidental scan: bag strap");
        let other = UndoReason::new(UndoReasonCode::Other, Some("  Twin siblings ")).unwrap();
        assert_eq!(other.audit_text(), "Other: Twin siblings");

        for blank in [None, Some(""), Some("   ")] {
            assert!(matches!(
                UndoReason::new(UndoReasonCode::Other, blank),
                Err(UndoError::InvalidReason(UNDO_OTHER_NEEDS_NOTE_MESSAGE))
            ));
        }
        let long = "x".repeat(settings::MAX_REASON_CHARS + 1);
        assert!(matches!(
            UndoReason::new(UndoReasonCode::Other, Some(&long)),
            Err(UndoError::InvalidReason(UNDO_NOTE_TOO_LONG_MESSAGE))
        ));
        assert_eq!(
            serde_json::from_value::<UndoReasonCode>(json!("wrong_person_matched")).unwrap(),
            UndoReasonCode::WrongPersonMatched
        );
        assert!(serde_json::from_value::<UndoReasonCode>(json!("Wrong person matched")).is_err());
    }

    #[test]
    fn nfr_002_undo_refusals_map_to_safe_http_errors() {
        use axum::http::StatusCode;
        let cases = [
            (UndoError::Unavailable, StatusCode::CONFLICT),
            (UndoError::Expired, StatusCode::CONFLICT),
            (UndoError::CheckInHasCheckOut, StatusCode::CONFLICT),
            (UndoError::ReauthRequired, StatusCode::UNPROCESSABLE_ENTITY),
            (UndoError::SessionEnded, StatusCode::UNAUTHORIZED),
            (UndoError::KioskNotFound, StatusCode::NOT_FOUND),
        ];
        for (err, status) in cases {
            assert_eq!(AppError::from(err).status(), status);
        }
    }
}
