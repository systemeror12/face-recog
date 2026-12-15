//! Offline Sync Exceptions list (FR-010, NFR-002, NFR-003, FR-3 D4).
//!
//! `GET /api/sync-exceptions` lists what the caller may resolve:
//!
//! - A `Kiosk` session with `kiosk.manual_check_in` sees its own `Kiosk`
//!   only. Asking for another one is HTTP 403. Reading needs no
//!   re-authentication, also on an `Unattended` `Kiosk`.
//! - An `Admin` in a dashboard session sees every `Kiosk`. Any other
//!   dashboard session is HTTP 403.
//!
//! Query parameters, both optional:
//!
//! - `status`: `pending` (default), `resolved`, `dismissed`, or `all`.
//! - `kiosk_id`
//!
//! HTTP 200 returns an [`ExceptionList`]. Pending exceptions come first in the
//! order they were captured, which is the order to resolve them in. Settled
//! ones follow, latest first:
//!
//! ```json
//! {
//!   "exceptions": [{
//!     "id": "...", "kiosk_id": "...", "kiosk_name": "Gate A",
//!     "client_entry_id": "...",
//!     "entry_kind": "manual_check_in | manual_check_out | walk_in_visitor",
//!     "status": "pending | resolved | dismissed",
//!     "queued_at": "Kiosk clock at capture", "received_at": "server clock at replay",
//!     "queued_by": { "operator_id": "...", "display_name": "..." },
//!     "failure_code": "person_not_found", "failure_message": "...",
//!     "entry": {
//!       "kind": "manual_check_in", "mode": "auto",
//!       "identifier_type": "STUDENT_NO", "identifier_value": "2026-0O142",
//!       "reason": "offline_capture", "note": null
//!     },
//!     "resolution": null
//!   }],
//!   "pending_count": 1,
//!   "truncated": false
//! }
//! ```
//!
//! A walk-in `entry` has `kind` `walk_in_visitor`, `mode`, `given_name`,
//! `middle_name`, `family_name`, `name_suffix`, `contact_last_four`,
//! `is_minor`, `visit_purpose`, `visit_host`, and `pass_no`. `entry` is `null`
//! when the stored payload cannot be read. Such an exception can only be
//! dismissed.
//!
//! No response holds an `LRN`, a date of birth, a sex, or a full contact
//! number. An `LRN` typed as another number is refused when it is queued, but
//! only if the server knows it, so any other 12-digit number shows its last
//! four digits only ([`mask_lrn_like`], [`mask_identifier`]).

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{FailureCode, LRN_DIGITS, QueuedPayload};
use crate::app::AppState;
use crate::attendance::manual_checkin::ManualReasonCode;
use crate::attendance::manual_lookup::IdentifierType;
use crate::auth::{AuthSession, Permission, RolePreset, SessionKind};
use crate::error::AppError;
use crate::kiosks::KioskMode;
use crate::visitors::ContactNumber;

/// Path of the Offline Sync Exceptions list.
pub const LIST_PATH: &str = "/api/sync-exceptions";
/// Most exceptions one response holds.
pub const MAX_LISTED: usize = 200;
/// Message for an unknown `status` filter.
pub const INVALID_STATUS_MESSAGE: &str =
    "The status filter must be pending, resolved, dismissed, or all.";

/// Which exceptions a session may see and resolve (NFR-002, FR-3 D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// An `Admin` in a dashboard session.
    Campus,
    /// The `Kiosk` of a `Kiosk` session, whoever activated it.
    Kiosk(Uuid),
}

impl Scope {
    /// HTTP 403 for a dashboard session of anyone but an `Admin`. It does not
    /// check a `Kiosk` session's permissions, because another `Guard` may
    /// re-authenticate for a resolution.
    pub fn of(session: &AuthSession) -> Result<Self, AppError> {
        match session.kind {
            SessionKind::Kiosk(kiosk_id) => Ok(Self::Kiosk(kiosk_id)),
            SessionKind::Dashboard if session.operator.role_preset == RolePreset::Admin => {
                Ok(Self::Campus)
            }
            SessionKind::Dashboard => Err(AppError::Forbidden),
        }
    }

    /// HTTP 403 unless `kiosk_id` is in scope.
    pub fn require(self, kiosk_id: Uuid) -> Result<(), AppError> {
        match self {
            Self::Campus => Ok(()),
            Self::Kiosk(own) if own == kiosk_id => Ok(()),
            Self::Kiosk(_) => Err(AppError::Forbidden),
        }
    }
}

/// Replaces every run of exactly 12 digits, the length of an `LRN`, with a
/// mask that keeps the last four.
pub fn mask_lrn_like(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        let (before, digits) = rest.split_at(start);
        let end = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        let (run, after) = digits.split_at(end);
        masked.push_str(before);
        if run.len() == LRN_DIGITS {
            masked.push_str("********");
            masked.push_str(&run[LRN_DIGITS - 4..]);
        } else {
            masked.push_str(run);
        }
        rest = after;
    }
    masked.push_str(rest);
    masked
}

/// [`mask_lrn_like`] for an identifier, which is also masked when its 12
/// digits are split up, as in `0000-0000-0142`.
pub fn mask_identifier(value: &str) -> String {
    let digits: String = value.chars().filter(char::is_ascii_digit).collect();
    if digits.len() == LRN_DIGITS && !value.contains(char::is_alphabetic) {
        mask_lrn_like(&digits)
    } else {
        mask_lrn_like(value)
    }
}

/// The queued entry as a `Guard` or `Admin` may see it (NFR-003).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntryView {
    ManualCheckIn {
        mode: KioskMode,
        identifier_type: Option<IdentifierType>,
        identifier_value: String,
        reason: ManualReasonCode,
        note: Option<String>,
    },
    WalkInVisitor {
        mode: KioskMode,
        given_name: String,
        middle_name: Option<String>,
        family_name: String,
        name_suffix: Option<String>,
        /// `None` when the queued contact number is not valid.
        contact_last_four: Option<String>,
        is_minor: bool,
        visit_purpose: String,
        visit_host: String,
        pass_no: String,
    },
}

impl From<QueuedPayload> for EntryView {
    fn from(payload: QueuedPayload) -> Self {
        let mask = |text: String| mask_lrn_like(&text);
        match payload {
            QueuedPayload::ManualCheckIn(manual) => Self::ManualCheckIn {
                mode: manual.mode,
                identifier_type: manual.identifier_type,
                identifier_value: mask_identifier(&manual.identifier_value),
                reason: manual.reason,
                note: manual.note.map(mask),
            },
            QueuedPayload::WalkInVisitor(visitor) => Self::WalkInVisitor {
                mode: visitor.mode,
                given_name: mask(visitor.given_name),
                middle_name: visitor.middle_name.map(mask),
                family_name: mask(visitor.family_name),
                name_suffix: visitor.name_suffix.map(mask),
                contact_last_four: ContactNumber::parse(&visitor.contact_number).map(|number| {
                    let digits = number.as_str();
                    digits[digits.len() - 4..].to_owned()
                }),
                is_minor: visitor.is_minor,
                visit_purpose: mask(visitor.visit_purpose),
                visit_host: mask(visitor.visit_host),
                pass_no: mask_identifier(&visitor.pass_no),
            },
        }
    }
}

/// An `Operator` named in an exception.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OperatorRef {
    pub operator_id: Uuid,
    pub display_name: String,
}

/// How an exception was settled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolutionView {
    pub resolved_at: DateTime<Utc>,
    pub resolved_by: OperatorRef,
    /// The dismissal reason, or the optional note of the other two actions.
    pub note: Option<String>,
    /// `None` when dismissed.
    pub attendance_record_id: Option<Uuid>,
}

/// One Offline Sync Exception. See the module docs for the JSON shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExceptionView {
    pub id: Uuid,
    pub kiosk_id: Uuid,
    pub kiosk_name: String,
    pub client_entry_id: Uuid,
    pub entry_kind: String,
    /// `pending`, `resolved`, or `dismissed`.
    pub status: String,
    pub queued_at: DateTime<Utc>,
    pub received_at: DateTime<Utc>,
    /// Who captured the entry, as the `Kiosk` browser claimed.
    pub queued_by: Option<OperatorRef>,
    pub failure_code: String,
    pub failure_message: String,
    pub entry: Option<EntryView>,
    pub resolution: Option<ResolutionView>,
}

#[derive(sqlx::FromRow)]
struct ExceptionRow {
    id: Uuid,
    kiosk_id: Uuid,
    kiosk_name: String,
    client_entry_id: Uuid,
    entry_kind: String,
    status: String,
    queued_at: DateTime<Utc>,
    received_at: DateTime<Utc>,
    queued_by_operator_id: Option<Uuid>,
    queued_by_name: Option<String>,
    payload: Value,
    failure_code: String,
    failure_detail: Option<String>,
    resolved_at: Option<DateTime<Utc>>,
    resolved_by_operator_id: Option<Uuid>,
    resolved_by_name: Option<String>,
    resolution_note: Option<String>,
    resolved_attendance_record_id: Option<Uuid>,
}

impl From<ExceptionRow> for ExceptionView {
    fn from(row: ExceptionRow) -> Self {
        let operator = |id: Option<Uuid>, name: Option<String>| {
            Some(OperatorRef {
                operator_id: id?,
                display_name: name?,
            })
        };
        let failure_message = row
            .failure_detail
            .or_else(|| {
                FailureCode::from_db(&row.failure_code).map(|code| code.message().to_owned())
            })
            .unwrap_or_default();
        let resolved_by = operator(row.resolved_by_operator_id, row.resolved_by_name);
        Self {
            id: row.id,
            kiosk_id: row.kiosk_id,
            kiosk_name: row.kiosk_name,
            client_entry_id: row.client_entry_id,
            entry_kind: row.entry_kind,
            status: row.status,
            queued_at: row.queued_at,
            received_at: row.received_at,
            queued_by: operator(row.queued_by_operator_id, row.queued_by_name),
            failure_code: row.failure_code,
            failure_message,
            entry: serde_json::from_value::<QueuedPayload>(row.payload)
                .ok()
                .map(EntryView::from),
            resolution: row
                .resolved_at
                .zip(resolved_by)
                .map(|(at, by)| ResolutionView {
                    resolved_at: at,
                    resolved_by: by,
                    note: row.resolution_note,
                    attendance_record_id: row.resolved_attendance_record_id,
                }),
        }
    }
}

/// Binds an optional exception id, `Kiosk` id, and status, then the limit.
const SELECT_SQL: &str = "
    SELECT e.id, e.kiosk_id, k.name AS kiosk_name, e.client_entry_id, e.entry_kind, e.status,
           e.queued_at, e.received_at, e.queued_by_operator_id,
           q.display_name AS queued_by_name, e.payload, e.failure_code, e.failure_detail,
           e.resolved_at, e.resolved_by_operator_id, r.display_name AS resolved_by_name,
           e.resolution_note, e.resolved_attendance_record_id
    FROM offline_sync_exceptions AS e
    JOIN kiosks AS k ON k.id = e.kiosk_id
    LEFT JOIN operators AS q ON q.id = e.queued_by_operator_id
    LEFT JOIN operators AS r ON r.id = e.resolved_by_operator_id
    WHERE ($1::uuid IS NULL OR e.id = $1)
      AND ($2::uuid IS NULL OR e.kiosk_id = $2)
      AND ($3::text IS NULL OR e.status = $3)
    ORDER BY e.resolved_at DESC NULLS FIRST, e.queued_at, e.client_entry_id
    LIMIT $4";

impl ExceptionView {
    /// Loads one exception, or `None` if it does not exist. It does no
    /// authorization.
    pub async fn load(conn: &mut PgConnection, id: Uuid) -> Result<Option<Self>, sqlx::Error> {
        let row: Option<ExceptionRow> = sqlx::query_as(SELECT_SQL)
            .bind(id)
            .bind(None::<Uuid>)
            .bind(None::<&str>)
            .bind(1_i64)
            .fetch_optional(conn)
            .await?;
        Ok(row.map(Self::from))
    }
}

/// Query string of the list.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub kiosk_id: Option<Uuid>,
}

impl ListQuery {
    /// The status to filter by, or `None` for all.
    fn status(&self) -> Result<Option<&str>, AppError> {
        match self.status.as_deref() {
            None => Ok(Some("pending")),
            Some("all") => Ok(None),
            Some(status @ ("pending" | "resolved" | "dismissed")) => Ok(Some(status)),
            Some(_) => Err(AppError::Validation(INVALID_STATUS_MESSAGE)),
        }
    }
}

/// Response of `GET /api/sync-exceptions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExceptionList {
    /// At most [`MAX_LISTED`].
    pub exceptions: Vec<ExceptionView>,
    /// Every pending exception of the listed `Kiosk`, or of the campus,
    /// whatever the `status` filter.
    pub pending_count: i64,
    /// More than [`MAX_LISTED`] exceptions match.
    pub truncated: bool,
}

/// Lists the exceptions `session` may see.
pub async fn list(
    conn: &mut PgConnection,
    session: &AuthSession,
    query: &ListQuery,
) -> Result<ExceptionList, AppError> {
    let scope = Scope::of(session)?;
    let kiosk_id = match scope {
        Scope::Campus => query.kiosk_id,
        Scope::Kiosk(own) => {
            session.require(Permission::KioskManualCheckIn)?;
            scope.require(query.kiosk_id.unwrap_or(own))?;
            Some(own)
        }
    };
    let status = query.status()?;
    let mut rows: Vec<ExceptionRow> = sqlx::query_as(SELECT_SQL)
        .bind(None::<Uuid>)
        .bind(kiosk_id)
        .bind(status)
        .bind(MAX_LISTED as i64 + 1)
        .fetch_all(&mut *conn)
        .await?;
    let truncated = rows.len() > MAX_LISTED;
    rows.truncate(MAX_LISTED);
    let pending_count = sqlx::query_scalar(
        "SELECT count(*) FROM offline_sync_exceptions
         WHERE status = 'pending' AND ($1::uuid IS NULL OR kiosk_id = $1)",
    )
    .bind(kiosk_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(ExceptionList {
        exceptions: rows.into_iter().map(ExceptionView::from).collect(),
        pending_count,
        truncated,
    })
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(LIST_PATH, get(list_handler))
}

async fn list_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Query(query): Query<ListQuery>,
) -> Result<Json<ExceptionList>, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(Json(list(&mut conn, &session, &query).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nfr_003_twelve_digit_numbers_show_only_their_last_four_digits() {
        for (text, expected) in [
            ("000000000142", "********0142"),
            ("ID 000000000142, maybe", "ID ********0142, maybe"),
            ("2026-00142", "2026-00142"),
            ("0000000001423", "0000000001423"),
            ("Niño 000000000142", "Niño ********0142"),
            ("", ""),
        ] {
            assert_eq!(mask_lrn_like(text), expected);
            assert_eq!(mask_identifier(text), expected);
        }
        for value in ["0000-0000-0142", "0000 0000 0142"] {
            assert_eq!(mask_identifier(value), "********0142");
        }
        // Letters make it some other number.
        assert_eq!(mask_identifier("AB-2026-00000142"), "AB-2026-00000142");
    }

    #[test]
    fn nfr_003_walk_in_view_hides_the_contact_number_and_sex() {
        let visitor = |contact: &str| {
            let payload: QueuedPayload = serde_json::from_value(json!({
                "kind": "walk_in_visitor", "mode": "auto", "given_name": "Cara",
                "family_name": "Reyes", "contact_number": contact, "is_minor": false,
                "sex": "female", "visit_purpose": "Inquiry", "visit_host": "Registrar",
                "pass_no": "V-014",
            }))
            .unwrap();
            serde_json::to_value(EntryView::from(payload)).unwrap()
        };
        let view = visitor("0917 123 4567");
        assert_eq!(view["contact_last_four"], "4567");
        assert_eq!(view.get("sex"), None);
        assert_eq!(view.get("contact_number"), None);
        // A number too short to be valid would be shown whole.
        assert_eq!(visitor("12")["contact_last_four"], Value::Null);
    }

    #[test]
    fn fr_010_status_filter_defaults_to_pending() {
        let status = |value: Option<&str>| ListQuery {
            status: value.map(str::to_owned),
            kiosk_id: None,
        };
        assert_eq!(status(None).status().unwrap(), Some("pending"));
        assert_eq!(status(Some("all")).status().unwrap(), None);
        assert_eq!(status(Some("resolved")).status().unwrap(), Some("resolved"));
        assert!(status(Some("open")).status().is_err());
    }
}
