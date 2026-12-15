//! Search for returning walk-in `Visitors` before creating one (FR-012,
//! NFR-002, FR-4 D4).
//!
//! `POST /api/kiosks/current/visitors/search` with `{"query": "..."}` and the
//! optional re-authentication fields `username`, `password`, and `pin`.
//!
//! A query that is a full contact number finds `Visitors` with that number,
//! however it was written. Anything else is a name, and every word must
//! appear in the `Visitor`'s full name. Only active `Visitors` are returned.
//!
//! ```json
//! {
//!   "matches": [{
//!     "person_id": "...", "full_name": "Cara Reyes", "contact_last_four": "4567",
//!     "is_minor": false, "has_active_biometrics": false, "checked_in_since": null
//!   }],
//!   "truncated": false
//! }
//! ```
//!
//! No match is an empty list. No result carries an `LRN`, date of birth, sex,
//! or full contact number.

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{ContactNumber, contact_key_sql, required_text};
use crate::app::AppState;
use crate::attendance::manual_checkin::GuardAuthority;
use crate::attendance::manual_lookup::{MAX_MATCHES, MAX_QUERY_CHARS, name_words};
use crate::auth::{AuthSession, ReauthRequest};
use crate::consent::BIOMETRIC_PROCESSING_SCOPE;
use crate::error::AppError;
use crate::kiosks::control::RailAction;

/// Path of the `Visitor` search endpoint.
pub const SEARCH_PATH: &str = "/api/kiosks/current/visitors/search";

pub const INVALID_QUERY_MESSAGE: &str = "Enter a name or contact number, at most 200 characters.";

/// One active returning `Visitor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VisitorMatch {
    pub person_id: Uuid,
    pub full_name: String,
    /// Tells two `Visitors` with the same name apart. `None` when the stored
    /// contact information is not a number.
    pub contact_last_four: Option<String>,
    /// The adult/minor check from walk-in registration, if there was one.
    pub is_minor: Option<bool>,
    /// Whether a face scan can match them now. `false` prompts for opt-in
    /// biometrics (FR-4 D4).
    pub has_active_biometrics: bool,
    /// Set when they still have an open visit. Checking in again marks it as
    /// a missed checkout.
    pub checked_in_since: Option<DateTime<Utc>>,
}

/// Result of a [`search`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VisitorMatches {
    /// At most [`MAX_MATCHES`], by name.
    pub matches: Vec<VisitorMatch>,
    pub truncated: bool,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    full_name: String,
    contact_info: Option<String>,
    is_minor: Option<bool>,
    has_active_biometrics: bool,
    checked_in_since: Option<DateTime<Utc>>,
}

/// Finds the active `Visitors` matching `query`. It does no authorization.
pub async fn search(conn: &mut PgConnection, query: &str) -> Result<VisitorMatches, sqlx::Error> {
    let contact = ContactNumber::parse(query);
    let words = match contact {
        Some(_) => Vec::new(),
        None => name_words(query),
    };
    if contact.is_none() && words.is_empty() {
        return Ok(VisitorMatches {
            matches: Vec::new(),
            truncated: false,
        });
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT p.id, n.full_name, p.contact_info, p.is_minor,
                EXISTS (
                    SELECT 1 FROM face_embeddings AS fe
                    JOIN consent_records AS c ON c.id = fe.consent_record_id
                    WHERE fe.person_id = p.id AND c.withdrawn_at IS NULL
                      AND c.consent_scope = $1
                      AND (fe.expires_at IS NULL OR fe.expires_at > now())
                ) AS has_active_biometrics,
                (SELECT a.time_in FROM attendance_records AS a
                 WHERE a.person_id = p.id AND a.status = 'open') AS checked_in_since
         FROM people AS p
         CROSS JOIN LATERAL (
             SELECT concat_ws(' ', p.given_name, p.middle_name, p.family_name, p.name_suffix)
                 AS full_name) AS n
         WHERE p.person_type = 'visitor' AND p.status = 'active'
           AND CASE WHEN $2::text IS NOT NULL THEN ",
        contact_key_sql!(),
        " = $2
               ELSE NOT EXISTS (
                   SELECT 1 FROM unnest($3::text[]) AS word
                   WHERE position(lower(word) IN lower(n.full_name)) = 0) END
         ORDER BY lower(p.family_name), lower(p.given_name), p.id
         LIMIT $4"
    ))
    .bind(BIOMETRIC_PROCESSING_SCOPE)
    .bind(contact.as_ref().map(ContactNumber::key))
    .bind(words)
    .bind(MAX_MATCHES as i64 + 1)
    .fetch_all(&mut *conn)
    .await?;
    Ok(VisitorMatches {
        truncated: rows.len() > MAX_MATCHES,
        matches: rows
            .into_iter()
            .take(MAX_MATCHES)
            .map(|row| VisitorMatch {
                person_id: row.id,
                full_name: row.full_name,
                contact_last_four: row
                    .contact_info
                    .as_deref()
                    .and_then(ContactNumber::parse)
                    .map(|number| number.last_four().to_owned()),
                is_minor: row.is_minor,
                has_active_biometrics: row.has_active_biometrics,
                checked_in_since: row.checked_in_since,
            })
            .collect(),
    })
}

/// Search body. It has no `Debug`, because the query is personal data.
#[derive(Clone, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    #[serde(flatten)]
    pub reauth: ReauthRequest,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(SEARCH_PATH, post(search_handler))
}

async fn search_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<SearchRequest>,
) -> Result<Json<VisitorMatches>, AppError> {
    let query = required_text(&body.query, MAX_QUERY_CHARS, INVALID_QUERY_MESSAGE)?;
    GuardAuthority::authorize(
        &state.pool,
        &session,
        RailAction::VisitorRegister,
        &body.reauth,
    )
    .await?;
    let mut conn = state.pool.acquire().await?;
    Ok(Json(search(&mut conn, &query).await?))
}
