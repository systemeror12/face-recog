//! `Guard` lookup for `Manual Check-In` (FR-009, NFR-002, NFR-003, FR-3 D1,
//! D2, D5).
//!
//! `POST /api/kiosks/current/manual-check-in/lookup`, from the `Kiosk`
//! browser's own session. It is a `POST` so the query, which may be an `LRN`,
//! never lands in a URL or request log.
//!
//! Request body ([`LookupRequest`]):
//!
//! ```json
//! {
//!   "query": "2026-00142 | PASS_NO:V-014 | Ana Santos",
//!   "username": "optional, defaults to the Kiosk session's Operator",
//!   "password": "password or pin, required on an Unattended Kiosk",
//!   "pin": "6 digits"
//! }
//! ```
//!
//! `query` is either a typed QR string, `<TYPE>:<VALUE>` with `LRN`,
//! `STUDENT_NO`, `EMPLOYEE_NO`, or `PASS_NO` as the type, or plain text. Plain
//! text is matched against every `Person Identifier` first, then against
//! names. Identifiers must match in full, ignoring case. Every word of a name
//! query must appear in the `Person`'s full name.
//!
//! A `PASS_NO` is a reusable physical pass, so it finds whoever has it on an
//! open visit. Only when nobody does, it finds the `Person` it was last
//! assigned to.
//!
//! HTTP 200 returns a [`LookupResult`], tagged by `status`:
//!
//! - `found`: `matches` holds the active people ([`ManualMatch`]), at most
//!   [`MAX_MATCHES`] with `truncated` set when there are more.
//!   `inactive_matches` counts archived and inactive people left out.
//! - `inactive`: only archived or inactive people matched. `message` is
//!   [`NOT_ENROLLED_MESSAGE`]. Nobody is named.
//! - `not_found`: nobody matched. The `Guard` retries or registers a walk-in
//!   `Visitor`.
//!
//! Each result carries `searched_type`, the type of a typed query or `null`.
//!
//! ```json
//! {
//!   "status": "found",
//!   "searched_type": "STUDENT_NO",
//!   "matches": [{
//!     "person_id": "...", "full_name": "Ana Santos",
//!     "person_type": "student", "academic_level": "jhs", "personnel_subtype": null,
//!     "identifiers": [{ "type": "STUDENT_NO", "value": "2026-00142" }],
//!     "has_active_consent": false,
//!     "recent_duplicate": {
//!       "last_recorded_at": "...", "last_action": "check_in", "cooldown_seconds": 60
//!     }
//!   }],
//!   "truncated": false,
//!   "inactive_matches": 0
//! }
//! ```
//!
//! An `LRN` is a search input only. No result carries an `LRN`, date of birth,
//! sex, or contact information, or says that an `LRN` matched.
//!
//! Errors: 422 `validation` for a blank, oversized, or unprintable query, or
//! missing re-authentication on an `Unattended` `Kiosk`. Session, permission,
//! and re-authentication errors match [`super::undo_http`], with
//! `kiosk.manual_check_in` as the permission.

use std::collections::HashMap;
use std::fmt;

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use sqlx::types::Json as SqlJson;
use uuid::Uuid;

use super::manual_checkin::GuardAuthority;
use super::{NOT_ENROLLED_MESSAGE, UndoAction, modes};
use crate::app::AppState;
use crate::auth::{AuthSession, ReauthRequest};
use crate::consent::BIOMETRIC_PROCESSING_SCOPE;
use crate::error::AppError;
use crate::kiosks::control::RailAction;

/// Path of the `Manual Check-In` lookup endpoint.
pub const LOOKUP_PATH: &str = "/api/kiosks/current/manual-check-in/lookup";
/// Most people one lookup returns.
pub const MAX_MATCHES: usize = 20;
/// Longest accepted query, in characters.
pub const MAX_QUERY_CHARS: usize = 200;
/// Shortest name query, in characters, so one letter never lists the roster.
const MIN_NAME_CHARS: usize = 2;

/// Message for a lookup that matched nobody.
pub const NOT_FOUND_MESSAGE: &str =
    "No matching Person found. Try again or register a walk-in Visitor.";
/// Message for a query with nothing to search.
pub const BLANK_QUERY_MESSAGE: &str = "Enter an ID, name, or QR code.";
/// Message for a query longer than [`MAX_QUERY_CHARS`].
pub const QUERY_TOO_LONG_MESSAGE: &str = "The lookup must be at most 200 characters.";
/// Message for a query with control characters.
pub const UNPRINTABLE_QUERY_MESSAGE: &str = "The lookup contains unreadable characters.";

/// `Person Identifier` types (`person_identifiers.identifier_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IdentifierType {
    /// Sensitive Personal Information: a search input only, never returned.
    Lrn,
    StudentNo,
    EmployeeNo,
    PassNo,
}

impl IdentifierType {
    pub const ALL: [Self; 4] = [Self::Lrn, Self::StudentNo, Self::EmployeeNo, Self::PassNo];

    /// The stored value, also the `<TYPE>` of a typed QR string.
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Lrn => "LRN",
            Self::StudentNo => "STUDENT_NO",
            Self::EmployeeNo => "EMPLOYEE_NO",
            Self::PassNo => "PASS_NO",
        }
    }
}

/// A parsed lookup. `Debug` hides the text, which may be an `LRN` or a name.
#[derive(Clone, PartialEq, Eq)]
pub enum LookupQuery {
    /// `<TYPE>:<VALUE>`.
    Typed {
        identifier_type: IdentifierType,
        value: String,
    },
    /// Anything else: any identifier, or a name.
    Text(String),
}

impl LookupQuery {
    /// Parses what the `Guard` typed or scanned. The QR type is matched
    /// ignoring case. Text with an unknown type before the colon is plain
    /// text.
    pub fn parse(input: &str) -> Result<Self, AppError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(AppError::Validation(BLANK_QUERY_MESSAGE));
        }
        if input.chars().count() > MAX_QUERY_CHARS {
            return Err(AppError::Validation(QUERY_TOO_LONG_MESSAGE));
        }
        if input.chars().any(char::is_control) {
            return Err(AppError::Validation(UNPRINTABLE_QUERY_MESSAGE));
        }
        if let Some((prefix, value)) = input.split_once(':')
            && let Some(identifier_type) = IdentifierType::ALL
                .into_iter()
                .find(|kind| kind.as_db_str().eq_ignore_ascii_case(prefix.trim()))
        {
            let value = value.trim();
            if value.is_empty() {
                return Err(AppError::Validation(BLANK_QUERY_MESSAGE));
            }
            return Ok(Self::Typed {
                identifier_type,
                value: value.to_owned(),
            });
        }
        Ok(Self::Text(input.to_owned()))
    }

    /// The type of a typed query.
    pub fn identifier_type(&self) -> Option<IdentifierType> {
        match self {
            Self::Typed {
                identifier_type, ..
            } => Some(*identifier_type),
            Self::Text(_) => None,
        }
    }
}

impl fmt::Debug for LookupQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.identifier_type() {
            Some(kind) => write!(f, "LookupQuery({}:<redacted>)", kind.as_db_str()),
            None => f.write_str("LookupQuery(<redacted>)"),
        }
    }
}

/// A `Person Identifier` safe to show on a `Kiosk`. Never an `LRN`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisibleIdentifier {
    #[serde(rename = "type")]
    pub identifier_type: IdentifierType,
    pub value: String,
}

/// The `Person` was already logged inside the per-person cooldown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RecentDuplicate {
    pub last_recorded_at: DateTime<Utc>,
    /// What was last recorded: `check_in` or `check_out`. In `Auto` mode a
    /// confirmed duplicate records the opposite.
    pub last_action: UndoAction,
    pub cooldown_seconds: i32,
}

/// One active `Person` a `Guard` can check in (NFR-003).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManualMatch {
    pub person_id: Uuid,
    pub full_name: String,
    /// `student`, `personnel`, or `visitor`.
    pub person_type: String,
    pub academic_level: Option<String>,
    pub personnel_subtype: Option<String>,
    /// Non-`LRN` identifiers, to tell people with the same name apart.
    pub identifiers: Vec<VisibleIdentifier>,
    /// `false` pre-selects `"Biometric opt-out"` (FR-3 D5).
    pub has_active_consent: bool,
    /// Set when recording now needs `confirm_duplicate`.
    pub recent_duplicate: Option<RecentDuplicate>,
}

/// Result of a lookup. See the module docs for the JSON shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LookupResult {
    Found {
        searched_type: Option<IdentifierType>,
        matches: Vec<ManualMatch>,
        truncated: bool,
        inactive_matches: i64,
    },
    /// Only archived or inactive people matched.
    Inactive {
        searched_type: Option<IdentifierType>,
        message: &'static str,
    },
    /// Nobody matched: retry, or register a walk-in `Visitor`.
    NotFound {
        searched_type: Option<IdentifierType>,
        message: &'static str,
    },
}

/// `SELECT` list for [`PersonRow`], aliased `p`. Binds `$1` to the consent
/// scope and `$2` to the row limit. Active people sort first, so the limit
/// never hides one behind an archived match. An identifier equal to the
/// `Person`'s own `LRN` is dropped, whatever its type.
macro_rules! person_select {
    ($condition:literal) => {
        concat!(
            "SELECT p.id, p.status, p.person_type, p.academic_level, p.personnel_subtype,
                    concat_ws(' ', p.given_name, p.middle_name, p.family_name, p.name_suffix)
                        AS full_name,
                    COALESCE((
                        SELECT jsonb_agg(
                            jsonb_build_object('type', i.identifier_type,
                                               'value', i.identifier_value)
                            ORDER BY i.identifier_type, i.identifier_value)
                        FROM person_identifiers AS i
                        WHERE i.person_id = p.id AND i.identifier_type <> 'LRN'
                          AND NOT EXISTS (
                              SELECT 1 FROM person_identifiers AS l
                              WHERE l.person_id = p.id AND l.identifier_type = 'LRN'
                                AND l.identifier_value = i.identifier_value)
                    ), '[]'::jsonb) AS identifiers,
                    EXISTS (
                        SELECT 1 FROM consent_records AS c
                        WHERE c.person_id = p.id AND c.consent_scope = $1
                          AND c.withdrawn_at IS NULL) AS has_active_consent,
                    count(*) FILTER (WHERE p.status <> 'active') OVER () AS inactive_matches
             FROM people AS p
             WHERE ",
            $condition,
            " ORDER BY (p.status = 'active') DESC, lower(p.family_name), lower(p.given_name), p.id
             LIMIT $2"
        )
    };
}

const BY_IDENTIFIER_SQL: &str = person_select!(
    "(EXISTS (
         SELECT 1 FROM person_identifiers AS i
         WHERE i.person_id = p.id
           AND ($3::text IS NULL OR i.identifier_type = $3)
           AND lower(i.identifier_value) = lower($4)
           AND (i.identifier_type <> 'PASS_NO' OR NOT EXISTS (
               SELECT 1 FROM attendance_records AS o
               WHERE o.status = 'open' AND lower(o.pass_no) = lower($4))))
      OR (COALESCE($3, 'PASS_NO') = 'PASS_NO' AND EXISTS (
          SELECT 1 FROM attendance_records AS o
          WHERE o.person_id = p.id AND o.status = 'open'
            AND lower(o.pass_no) = lower($4))))"
);

const BY_NAME_SQL: &str = person_select!(
    "NOT EXISTS (
         SELECT 1 FROM unnest($3::text[]) AS word
         WHERE position(lower(word) IN lower(
             concat_ws(' ', p.given_name, p.middle_name, p.family_name, p.name_suffix))) = 0)"
);

#[derive(sqlx::FromRow)]
struct PersonRow {
    id: Uuid,
    status: String,
    person_type: String,
    academic_level: Option<String>,
    personnel_subtype: Option<String>,
    full_name: String,
    identifiers: SqlJson<Vec<VisibleIdentifier>>,
    has_active_consent: bool,
    inactive_matches: i64,
}

/// One more than [`MAX_MATCHES`], to tell whether there are more.
const ROW_LIMIT: i64 = MAX_MATCHES as i64 + 1;

async fn by_identifier(
    conn: &mut PgConnection,
    identifier_type: Option<IdentifierType>,
    value: &str,
) -> Result<Vec<PersonRow>, sqlx::Error> {
    sqlx::query_as(BY_IDENTIFIER_SQL)
        .bind(BIOMETRIC_PROCESSING_SCOPE)
        .bind(ROW_LIMIT)
        .bind(identifier_type.map(IdentifierType::as_db_str))
        .bind(value)
        .fetch_all(&mut *conn)
        .await
}

async fn by_name(conn: &mut PgConnection, text: &str) -> Result<Vec<PersonRow>, sqlx::Error> {
    let words = name_words(text);
    if words.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(BY_NAME_SQL)
        .bind(BIOMETRIC_PROCESSING_SCOPE)
        .bind(ROW_LIMIT)
        .bind(words)
        .fetch_all(&mut *conn)
        .await
}

/// Words of a name query, so `Santos, Ana` finds Ana Santos. Empty when the
/// query is too short to search.
pub(crate) fn name_words(text: &str) -> Vec<String> {
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect();
    let chars: usize = words.iter().map(|word| word.chars().count()).sum();
    if chars < MIN_NAME_CHARS {
        Vec::new()
    } else {
        words
    }
}

/// Finds the people matching `query`, judging recent duplicates at `at`.
///
/// Takes a connection, so an offline replay (FR-010) can resolve a queued
/// identifier inside its own transaction. It does no authorization.
pub async fn search(
    conn: &mut PgConnection,
    query: &LookupQuery,
    at: DateTime<Utc>,
) -> Result<LookupResult, sqlx::Error> {
    let rows = match query {
        LookupQuery::Typed {
            identifier_type,
            value,
        } => by_identifier(conn, Some(*identifier_type), value).await?,
        LookupQuery::Text(text) => {
            let rows = by_identifier(conn, None, text).await?;
            if rows.is_empty() {
                by_name(conn, text).await?
            } else {
                rows
            }
        }
    };

    let searched_type = query.identifier_type();
    let Some(inactive_matches) = rows.first().map(|row| row.inactive_matches) else {
        return Ok(LookupResult::NotFound {
            searched_type,
            message: NOT_FOUND_MESSAGE,
        });
    };
    let mut active: Vec<PersonRow> = rows
        .into_iter()
        .filter(|row| row.status == "active")
        .collect();
    if active.is_empty() {
        return Ok(LookupResult::Inactive {
            searched_type,
            message: NOT_ENROLLED_MESSAGE,
        });
    }
    let truncated = active.len() > MAX_MATCHES;
    active.truncate(MAX_MATCHES);

    let ids: Vec<Uuid> = active.iter().map(|row| row.id).collect();
    let mut duplicates = recent_duplicates(conn, &ids, at).await?;
    Ok(LookupResult::Found {
        searched_type,
        matches: active
            .into_iter()
            .map(|row| ManualMatch {
                person_id: row.id,
                full_name: row.full_name,
                person_type: row.person_type,
                academic_level: row.academic_level,
                personnel_subtype: row.personnel_subtype,
                identifiers: row.identifiers.0,
                has_active_consent: row.has_active_consent,
                recent_duplicate: duplicates.remove(&row.id),
            })
            .collect(),
        truncated,
        inactive_matches,
    })
}

/// The people in `person_ids` already logged inside the per-person cooldown
/// at `at`. Records voided by Guard Undo do not count.
pub async fn recent_duplicates(
    conn: &mut PgConnection,
    person_ids: &[Uuid],
    at: DateTime<Utc>,
) -> Result<HashMap<Uuid, RecentDuplicate>, sqlx::Error> {
    let rows: Vec<(Uuid, DateTime<Utc>, bool, i32)> = sqlx::query_as(
        "SELECT DISTINCT ON (a.person_id)
                a.person_id, greatest(a.time_in, a.time_out), a.time_out IS NOT NULL,
                ip.scan_cooldown_seconds
         FROM attendance_records AS a
         JOIN institution_profile AS ip ON ip.id = 1
         WHERE a.person_id = ANY($1) AND a.status <> 'voided'
         ORDER BY a.person_id, greatest(a.time_in, a.time_out) DESC, a.created_at DESC",
    )
    .bind(person_ids)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|(_, last, _, cooldown)| modes::within_cooldown(Some(*last), at, *cooldown))
        .map(
            |(person_id, last_recorded_at, checked_out, cooldown_seconds)| {
                let last_action = if checked_out {
                    UndoAction::CheckOut
                } else {
                    UndoAction::CheckIn
                };
                (
                    person_id,
                    RecentDuplicate {
                        last_recorded_at,
                        last_action,
                        cooldown_seconds,
                    },
                )
            },
        )
        .collect())
}

/// Lookup body. `Debug` hides the query.
#[derive(Clone, Deserialize)]
pub struct LookupRequest {
    pub query: String,
    #[serde(flatten)]
    pub reauth: ReauthRequest,
}

impl fmt::Debug for LookupRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LookupRequest")
            .field("query", &"<redacted>")
            .field("reauth", &self.reauth)
            .finish()
    }
}

/// Routes mounted under the application router.
pub fn routes() -> Router<AppState> {
    Router::new().route(LOOKUP_PATH, post(lookup_handler))
}

async fn lookup_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<LookupRequest>,
) -> Result<Json<LookupResult>, AppError> {
    let query = LookupQuery::parse(&body.query)?;
    GuardAuthority::authorize(
        &state.pool,
        &session,
        RailAction::ManualCheckIn,
        &body.reauth,
    )
    .await?;
    let mut conn = state.pool.acquire().await?;
    Ok(Json(search(&mut conn, &query, Utc::now()).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(identifier_type: IdentifierType, value: &str) -> LookupQuery {
        LookupQuery::Typed {
            identifier_type,
            value: value.to_owned(),
        }
    }

    #[test]
    fn fr_009_lookup_query_parses_typed_qr_strings() {
        for (input, expected) in [
            (
                "STUDENT_NO:2026-00142",
                typed(IdentifierType::StudentNo, "2026-00142"),
            ),
            (
                " pass_no : V-014\r\n",
                typed(IdentifierType::PassNo, "V-014"),
            ),
            ("EMPLOYEE_NO:E:7", typed(IdentifierType::EmployeeNo, "E:7")),
            (
                "LRN:000000000001",
                typed(IdentifierType::Lrn, "000000000001"),
            ),
            ("2026-00142", LookupQuery::Text("2026-00142".into())),
            ("ROOM:12", LookupQuery::Text("ROOM:12".into())),
            ("Ana Santos", LookupQuery::Text("Ana Santos".into())),
        ] {
            assert_eq!(LookupQuery::parse(input).unwrap(), expected, "{input:?}");
        }
    }

    #[test]
    fn fr_009_lookup_query_rejects_blank_long_and_unprintable_text() {
        let long = "x".repeat(MAX_QUERY_CHARS + 1);
        for (input, message) in [
            ("  ", BLANK_QUERY_MESSAGE),
            ("PASS_NO: ", BLANK_QUERY_MESSAGE),
            (long.as_str(), QUERY_TOO_LONG_MESSAGE),
            ("V-0\u{0}14", UNPRINTABLE_QUERY_MESSAGE),
        ] {
            match LookupQuery::parse(input) {
                Err(AppError::Validation(actual)) => assert_eq!(actual, message),
                other => panic!("expected a validation error, got {other:?}"),
            }
        }
    }

    #[test]
    fn fr_009_name_words_need_at_least_two_characters() {
        assert_eq!(name_words("Santos,  Ana"), ["Santos", "Ana"]);
        assert!(name_words("a").is_empty());
        assert!(name_words(" , ").is_empty());
    }

    #[test]
    fn nfr_003_lookup_debug_never_shows_the_query() {
        let request: LookupRequest =
            serde_json::from_str(r#"{"query": "LRN:000000000001", "pin": "480317"}"#).unwrap();
        let debug = format!("{request:?}");
        assert!(!debug.contains("000000000001") && !debug.contains("480317"));
        let query = LookupQuery::parse(&request.query).unwrap();
        assert_eq!(format!("{query:?}"), "LookupQuery(LRN:<redacted>)");
        assert!(!format!("{:?}", LookupQuery::Text("Ana".into())).contains("Ana"));
    }
}
