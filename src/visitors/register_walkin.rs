//! New walk-in `Visitor` registration and first check-in, with opt-in
//! biometrics (FR-006, FR-011, FR-012, FR-4 D1, D2).
//!
//! `POST /api/kiosks/current/visitors/register`:
//!
//! ```json
//! {
//!   "given_name": "Cara", "middle_name": null, "family_name": "Reyes",
//!   "name_suffix": null, "contact_number": "09171234567",
//!   "is_minor": false, "sex": "female | male, optional",
//!   "visit_purpose": "Enrollment inquiry", "visit_host": "Registrar office",
//!   "pass_no": "V-014",
//!   "biometrics": null,
//!   "username": "optional", "password": "or pin, when Unattended", "pin": "6 digits"
//! }
//! ```
//!
//! See [`super`] for the response and refusals, and [`enroll_biometrics`] for
//! `biometrics`. The `Person`, the `PASS_NO`, the `Attendance Record`, the
//! `Audit Log` entries, and any `Consent Record` and embeddings commit
//! together or not at all.

use std::fmt;

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::enroll_biometrics::{
    self, BiometricOptIn, BiometricOptInInput, Enrollment, VisitorError,
};
use super::{
    CONTACT_LOCK_NAMESPACE, ContactNumber, INVALID_CONTACT_MESSAGE, Visit, VisitInput,
    VisitorCheckIn, VisitorEntry, VisitorEntryError, VisitorRecord, commit, contact_key_sql,
    lock_text, record_visit_in, required_text,
};
use crate::app::AppState;
use crate::attendance::lock_person;
use crate::attendance::manual_checkin::GuardAuthority;
use crate::auth::{AuthSession, ReauthRequest};
use crate::error::AppError;
use crate::kiosks::control::RailAction;

/// Path of the walk-in registration endpoint.
pub const REGISTER_PATH: &str = "/api/kiosks/current/visitors/register";
/// `audit_log.action` for a walk-in registration.
pub const AUDIT_ACTION: &str = "visitor.register_walkin";

/// Longest accepted name part, in characters.
pub const MAX_NAME_CHARS: usize = 100;
pub const INVALID_NAME_MESSAGE: &str =
    "Enter the given and family name, at most 100 characters each.";

/// `people.sex`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sex {
    Male,
    Female,
}

impl Sex {
    const fn as_db_str(self) -> &'static str {
        match self {
            Self::Male => "male",
            Self::Female => "female",
        }
    }
}

/// `Visitor` fields of a request or a queued offline entry, not yet checked.
/// It has no `Debug`, because it is personal data.
#[derive(Clone, Deserialize)]
pub struct NewVisitorInput {
    pub given_name: String,
    #[serde(default)]
    pub middle_name: Option<String>,
    pub family_name: String,
    #[serde(default)]
    pub name_suffix: Option<String>,
    pub contact_number: String,
    /// The `Guard`'s adult/minor check.
    pub is_minor: bool,
    #[serde(default)]
    pub sex: Option<Sex>,
}

/// A checked new `Visitor`. `Debug` hides who it is.
#[derive(Clone, PartialEq, Eq)]
pub struct NewVisitor {
    given_name: String,
    middle_name: Option<String>,
    family_name: String,
    name_suffix: Option<String>,
    contact: ContactNumber,
    is_minor: bool,
    sex: Option<Sex>,
}

impl NewVisitor {
    /// Checks the input and collapses repeated spaces in names.
    pub fn new(input: &NewVisitorInput) -> Result<Self, AppError> {
        let name = |value: &str| {
            required_text(value, MAX_NAME_CHARS, INVALID_NAME_MESSAGE)
                .map(|name| name.split_whitespace().collect::<Vec<_>>().join(" "))
        };
        let optional_name = |value: &Option<String>| {
            value
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .map(name)
                .transpose()
        };
        Ok(Self {
            given_name: name(&input.given_name)?,
            middle_name: optional_name(&input.middle_name)?,
            family_name: name(&input.family_name)?,
            name_suffix: optional_name(&input.name_suffix)?,
            contact: ContactNumber::parse(&input.contact_number)
                .ok_or(AppError::Validation(INVALID_CONTACT_MESSAGE))?,
            is_minor: input.is_minor,
            sex: input.sex,
        })
    }
}

impl fmt::Debug for NewVisitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NewVisitor(<redacted>)")
    }
}

/// Creates `visitor` and checks them in inside the caller's transaction, with
/// their pass and `Audit Log` entry. Roll back on an error.
///
/// An active `Visitor` with the same contact number, given name, family name,
/// and suffix is [`VisitorEntryError::AlreadyRegistered`]. Relatives who share
/// a number still register.
pub async fn register_walkin_in(
    tx: &mut Transaction<'_, Postgres>,
    visitor: &NewVisitor,
    entry: &VisitorEntry<'_>,
) -> Result<VisitorRecord, VisitorEntryError> {
    // Two Kiosks registering the same Visitor at once run one after another.
    lock_text(tx, CONTACT_LOCK_NAMESPACE, visitor.contact.key()).await?;
    let existing: Option<Uuid> = sqlx::query_scalar(concat!(
        "SELECT p.id FROM people AS p
         WHERE p.person_type = 'visitor' AND p.status = 'active' AND ",
        contact_key_sql!(),
        " = $1
           AND lower(p.given_name) = lower($2) AND lower(p.family_name) = lower($3)
           AND lower(COALESCE(p.name_suffix, '')) = lower(COALESCE($4, ''))
         ORDER BY p.created_at DESC
         LIMIT 1"
    ))
    .bind(visitor.contact.key())
    .bind(&visitor.given_name)
    .bind(&visitor.family_name)
    .bind(&visitor.name_suffix)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(person_id) = existing {
        return Err(VisitorEntryError::AlreadyRegistered { person_id });
    }

    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, middle_name, family_name, name_suffix,
                             contact_info, is_minor, sex)
         VALUES ('visitor', $1, $2, $3, $4, $5, $6, $7)
         RETURNING id",
    )
    .bind(&visitor.given_name)
    .bind(&visitor.middle_name)
    .bind(&visitor.family_name)
    .bind(&visitor.name_suffix)
    .bind(visitor.contact.as_str())
    .bind(visitor.is_minor)
    .bind(visitor.sex.map(Sex::as_db_str))
    .fetch_one(&mut **tx)
    .await?;
    lock_person(tx, person_id).await?;
    record_visit_in(tx, person_id, true, None, entry).await
}

/// Registration body. See the module docs for the JSON shape.
#[derive(Clone, Deserialize)]
pub struct RegisterRequest {
    #[serde(flatten)]
    pub visitor: NewVisitorInput,
    #[serde(flatten)]
    pub visit: VisitInput,
    /// Set only when the `Visitor` opted in.
    #[serde(default)]
    pub biometrics: Option<BiometricOptInInput>,
    #[serde(flatten)]
    pub reauth: ReauthRequest,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        REGISTER_PATH,
        post(register_handler).layer(enroll_biometrics::body_limit()),
    )
}

async fn register_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<RegisterRequest>,
) -> Result<VisitorCheckIn, VisitorError> {
    let visitor = NewVisitor::new(&body.visitor)?;
    let visit = Visit::new(&body.visit)?;
    let opt_in = body.biometrics.map(BiometricOptIn::new).transpose()?;
    let authority = GuardAuthority::authorize(
        &state.pool,
        &session,
        RailAction::VisitorRegister,
        &body.reauth,
    )
    .await?;
    // Face inference finishes before the transaction takes any lock.
    let enrollment = match opt_in {
        Some(BiometricOptIn { consent, photos }) => {
            let grant = consent.grant_new(&state.pool, visitor.is_minor).await?;
            let embeddings = enroll_biometrics::encode_photos(&state, photos).await?;
            Some(Enrollment { grant, embeddings })
        }
        None => None,
    };
    let mut tx = state.pool.begin().await?;
    let mode = authority.lock_kiosk(&mut tx).await?;
    let entry = VisitorEntry::live(&authority, mode, &visit);
    // Returning without a commit drops the transaction, which rolls it back.
    let record = match register_walkin_in(&mut tx, &visitor, &entry).await {
        Ok(record) => record,
        Err(err) => return Ok(VisitorCheckIn::refused(err)?),
    };
    let enrolled = match &enrollment {
        Some(enrollment) => Some(enrollment.store_in(&mut tx, &record, &entry).await?),
        None => None,
    };
    Ok(commit(&state, tx, &authority, &visit, record, enrolled).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fr_012_registration_checks_names_and_hides_them_from_debug() {
        let input: NewVisitorInput = serde_json::from_value(json!({
            "given_name": " Cara  Mae ", "family_name": "Reyes", "middle_name": " ",
            "contact_number": "09171234567", "is_minor": true,
        }))
        .unwrap();
        let visitor = NewVisitor::new(&input).unwrap();
        assert_eq!(visitor.given_name, "Cara Mae");
        assert_eq!(visitor.middle_name, None);
        assert_eq!(visitor.sex, None);
        assert!(!format!("{visitor:?}").contains("Cara"));

        for family_name in ["", "  ", &"x".repeat(MAX_NAME_CHARS + 1)] {
            let input = NewVisitorInput {
                family_name: family_name.to_owned(),
                ..input.clone()
            };
            assert!(matches!(
                NewVisitor::new(&input),
                Err(AppError::Validation(INVALID_NAME_MESSAGE))
            ));
        }
    }
}
