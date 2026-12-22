//! Opt-in `Visitor` biometrics: consent, photo quality, and face embeddings
//! (FR-011, FR-012, NFR-003, NFR-005, ADR 0002, ADR 0003, FR-4 D2, D3, D4).
//!
//! There is no separate endpoint. Registration
//! ([`super::register_walkin`]) and returning check-in
//! ([`super::checkin_existing`]) take an optional `biometrics` object, so the
//! consent, the embeddings, and the check-in commit together or not at all.
//! Leave it out, or send `null`, when the `Visitor` declines:
//!
//! ```json
//! {
//!   "consent": true,
//!   "date_of_birth": "2010-05-17",
//!   "guardian_name": "Lito Reyes",
//!   "guardian_relationship": "Father",
//!   "photos": ["<base64 JPEG or PNG>", "data:image/jpeg;base64,..."]
//! }
//! ```
//!
//! - `consent` must be `true`. It is the `Visitor`'s explicit opt-in, or the
//!   guardian's for a minor.
//! - `date_of_birth` is required for adults too, because the server computes
//!   the age from it. It is optional only when the `Visitor` already has one
//!   on file, and then it must match.
//! - `guardian_name` and `guardian_relationship` are required when the
//!   `Visitor` is under 18 on the school-local date, or when the `Guard`
//!   answered "minor" at registration and the date of birth says otherwise.
//!   They are not stored for an adult.
//! - `photos` holds 1 to [`MAX_PHOTOS`] photos, front-facing first, each at
//!   most [`MAX_PHOTO_BYTES`] once decoded.
//!
//! The success body adds `biometrics` ([`EnrolledBiometrics`]).
//!
//! # Refusals
//!
//! Every refusal writes nothing and has the usual `error` and `message`
//! ([`BiometricRefusal`]):
//!
//! - 422 `consent_required`, `photo_count_invalid`,
//!   `date_of_birth_required`, `date_of_birth_invalid`,
//!   `date_of_birth_mismatch`, `guardian_consent_required`.
//! - 422 `photo_retake_required`. The body adds `photos`, one entry per photo
//!   to retake: `{"index": 0, "code": "no_face", "message": "..."}`. `index`
//!   is the position in the request, and `code` is a [`PhotoIssue`].
//! - 409 `biometrics_already_active`: the `Visitor` has active embeddings.
//!   Check them in without `biometrics`.
//! - 503 `biometrics_unavailable`: the face models are not loaded.
//!
//! # Photos
//!
//! Photos are decoded, checked, and encoded in memory only. They are never
//! written to disk or the database, so `people.enrollment_photo_path` and
//! `face_embeddings.source_photo_path` stay `NULL` and a refusal has no file
//! to clean up.
//!
//! # Retention
//!
//! `face_embeddings.expires_at` stays `NULL`. The retention window counts from
//! the later of the last visit and the enrollment (FR-5 D3), so a date fixed
//! here would cut off a `Visitor` who keeps coming back.

use std::sync::Arc;

use axum::Json;
use axum::extract::DefaultBodyLimit;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{VisitorEntry, VisitorRecord, active_embeddings_sql, required_text};
use crate::app::AppState;
use crate::audit::{self, AuditActor, AuditEntry};
use crate::consent::withdraw::CONSENT_RECORD_ENTITY;
use crate::consent::{
    self, ADULT_AGE, BIOMETRIC_PROCESSING_SCOPE, ConsentError, age_on, withdraw_consent_in,
};
use crate::error::AppError;
use crate::kiosks::control;
use crate::kiosks::scan_ws::MAX_FRAME_BYTES;
use crate::recognition::{
    AlignedCrop112, DetectionError, FaceDetector, FaceEmbedding, FaceRecognizer,
    StoreEmbeddingOptions, align_detection_112, decode_image_bytes, store_embedding_in,
};

/// `audit_log.action` for a stored `Visitor` opt-in.
pub const AUDIT_ACTION: &str = "visitor.enroll_biometrics";
/// `consent_records.withdrawal_reason` of a `Consent Record` that outlived
/// its embeddings and was replaced by a new one.
pub const SUPERSEDED_REASON: &str = "Replaced by a new Consent Record at re-enrollment";

/// Most photos one opt-in may hold (FR-4 D3).
pub const MAX_PHOTOS: usize = 3;
/// Largest decoded photo, the same as one `Kiosk` scan frame.
pub const MAX_PHOTO_BYTES: usize = MAX_FRAME_BYTES;
/// Lowest accepted face confidence. `YuNet` runs with the same default cutoff,
/// so in production a fainter face is usually reported as `no_face`.
pub const MIN_FACE_SCORE: f32 = 0.9;
/// Smallest accepted face box side, in photo pixels. It is the `AuraFace`
/// input size, so a smaller face would be enlarged before encoding.
pub const MIN_FACE_SIDE_PX: f32 = crate::recognition::AURAFACE_INPUT_SIZE as f32;
/// Longest accepted guardian name, in characters.
pub const MAX_GUARDIAN_NAME_CHARS: usize = 200;
/// Longest accepted guardian relationship, in characters.
pub const MAX_GUARDIAN_RELATIONSHIP_CHARS: usize = 100;
/// A date of birth further back than this many years is a typo.
const MAX_AGE_YEARS: u32 = 120;

pub const INVALID_GUARDIAN_NAME_MESSAGE: &str =
    "Enter the guardian's full name, at most 200 characters.";
pub const INVALID_GUARDIAN_RELATIONSHIP_MESSAGE: &str =
    "Enter the guardian's relationship to the Visitor, at most 100 characters.";

/// Room for [`MAX_PHOTOS`] base64 photos and the other fields. `axum` allows
/// only 2 MB by default.
pub(super) fn body_limit() -> DefaultBodyLimit {
    DefaultBodyLimit::max(MAX_PHOTOS * max_base64_len(MAX_PHOTO_BYTES) + 64 * 1024)
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/// Why one photo must be retaken. Serialized as the photo's `code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PhotoIssue {
    /// Not base64, not a readable JPEG or PNG, or too large.
    InvalidImage,
    NoFace,
    MultipleFaces,
    /// Below [`MIN_FACE_SCORE`], or the landmarks do not fit a face.
    LowConfidence,
    /// Smaller than [`MIN_FACE_SIDE_PX`].
    FaceTooSmall,
}

impl PhotoIssue {
    /// The inline retake prompt.
    pub const fn message(self) -> &'static str {
        match self {
            Self::InvalidImage => "This photo could not be read or is over 2 MB. Retake it.",
            Self::NoFace => "No clear face found. Face the camera in good light and retake.",
            Self::MultipleFaces => "More than one face found. Retake with only the Visitor.",
            Self::LowConfidence => "The face is not clear enough. Improve the light and retake.",
            Self::FaceTooSmall => "The face is too small. Move closer and retake.",
        }
    }
}

/// One photo to retake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhotoRetake {
    /// Position in the request's `photos`, from 0.
    pub index: usize,
    pub issue: PhotoIssue,
}

/// Why an opt-in was refused. Nothing was written. See the module docs for
/// the HTTP status and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BiometricRefusal {
    ConsentRequired,
    PhotoCount,
    DateOfBirthRequired,
    /// In the future, or more than 120 years ago.
    DateOfBirthInvalid,
    /// Not the date of birth already on file.
    DateOfBirthMismatch,
    /// A minor without a guardian name and relationship (NFR-003).
    GuardianConsentRequired,
    /// Never empty.
    PhotosRejected(Vec<PhotoRetake>),
    AlreadyActive,
    /// The face models are not loaded.
    Unavailable,
}

impl BiometricRefusal {
    const fn parts(&self) -> (StatusCode, &'static str, &'static str) {
        const INVALID: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
        match self {
            Self::ConsentRequired => (
                INVALID,
                "consent_required",
                "Record the Visitor's explicit consent, or continue without biometrics.",
            ),
            Self::PhotoCount => (INVALID, "photo_count_invalid", "Take 1 to 3 photos."),
            Self::DateOfBirthRequired => (
                INVALID,
                "date_of_birth_required",
                "Enter the date of birth, or continue without biometrics.",
            ),
            Self::DateOfBirthInvalid => (
                INVALID,
                "date_of_birth_invalid",
                "Check the date of birth. It is in the future or too long ago.",
            ),
            Self::DateOfBirthMismatch => (
                INVALID,
                "date_of_birth_mismatch",
                "This date of birth does not match the one on file. Check it, or continue \
                 without biometrics.",
            ),
            Self::GuardianConsentRequired => (
                INVALID,
                "guardian_consent_required",
                "A minor needs Guardian Consent. Enter the guardian's full name and \
                 relationship, or continue without biometrics.",
            ),
            Self::PhotosRejected(_) => (
                INVALID,
                "photo_retake_required",
                "Retake the marked photos, or continue without biometrics.",
            ),
            Self::AlreadyActive => (
                StatusCode::CONFLICT,
                "biometrics_already_active",
                "This Visitor already has active biometrics. Check them in without new photos.",
            ),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "biometrics_unavailable",
                "Face enrollment is unavailable. Continue without biometrics.",
            ),
        }
    }
}

impl IntoResponse for BiometricRefusal {
    fn into_response(self) -> Response {
        let (status, error, message) = self.parts();
        let mut body = json!({ "error": error, "message": message });
        if let Self::PhotosRejected(retakes) = &self {
            body["photos"] = retakes
                .iter()
                .map(|retake| {
                    json!({
                        "index": retake.index,
                        "code": retake.issue,
                        "message": retake.issue.message(),
                    })
                })
                .collect();
        }
        (status, Json(body)).into_response()
    }
}

/// Why a registration or returning check-in request failed.
#[derive(Debug)]
pub enum VisitorError {
    Biometrics(BiometricRefusal),
    App(AppError),
}

impl From<BiometricRefusal> for VisitorError {
    fn from(refusal: BiometricRefusal) -> Self {
        Self::Biometrics(refusal)
    }
}

impl<E: Into<AppError>> From<E> for VisitorError {
    fn from(err: E) -> Self {
        Self::App(err.into())
    }
}

impl IntoResponse for VisitorError {
    fn into_response(self) -> Response {
        match self {
            Self::Biometrics(refusal) => refusal.into_response(),
            Self::App(err) => err.into_response(),
        }
    }
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// `biometrics` of a request, not yet checked. It has no `Debug`, because it
/// is personal data.
#[derive(Clone, Deserialize)]
pub struct BiometricOptInInput {
    /// A missing answer is not consent.
    #[serde(default)]
    pub consent: bool,
    #[serde(default)]
    pub date_of_birth: Option<NaiveDate>,
    #[serde(default)]
    pub guardian_name: Option<String>,
    #[serde(default)]
    pub guardian_relationship: Option<String>,
    /// Base64 JPEG or PNG, with or without a `data:` URL prefix.
    #[serde(default)]
    pub photos: Vec<String>,
}

/// An explicit opt-in. Its age and photos are not checked yet.
pub struct BiometricOptIn {
    pub consent: ConsentAnswers,
    pub photos: Vec<String>,
}

impl BiometricOptIn {
    /// Checks everything that needs neither the database nor the models.
    pub fn new(input: BiometricOptInInput) -> Result<Self, VisitorError> {
        if !input.consent {
            return Err(BiometricRefusal::ConsentRequired.into());
        }
        if !(1..=MAX_PHOTOS).contains(&input.photos.len()) {
            return Err(BiometricRefusal::PhotoCount.into());
        }
        let optional = |value: &Option<String>, max, message| {
            value
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .map(|value| required_text(value, max, message))
                .transpose()
        };
        let name = optional(
            &input.guardian_name,
            MAX_GUARDIAN_NAME_CHARS,
            INVALID_GUARDIAN_NAME_MESSAGE,
        )?;
        let relationship = optional(
            &input.guardian_relationship,
            MAX_GUARDIAN_RELATIONSHIP_CHARS,
            INVALID_GUARDIAN_RELATIONSHIP_MESSAGE,
        )?;
        Ok(Self {
            consent: ConsentAnswers {
                date_of_birth: input.date_of_birth,
                guardian: name
                    .zip(relationship)
                    .map(|(name, relationship)| Guardian { name, relationship }),
            },
            photos: input.photos,
        })
    }
}

/// A guardian who consented for a minor.
#[derive(Clone, PartialEq, Eq)]
struct Guardian {
    name: String,
    relationship: String,
}

/// The consent part of an opt-in.
pub struct ConsentAnswers {
    date_of_birth: Option<NaiveDate>,
    /// Set only when both the name and the relationship were given.
    guardian: Option<Guardian>,
}

/// What is known about a `Visitor` besides this request.
struct OnFile {
    date_of_birth: Option<NaiveDate>,
    /// The `Guard`'s adult/minor check, and the day it was answered.
    flagged_minor: bool,
    flagged_on: NaiveDate,
}

impl ConsentAnswers {
    /// The consent to store for a `Visitor` being registered now.
    /// `flagged_minor` is the `Guard`'s adult/minor check.
    pub async fn grant_new(
        self,
        pool: &PgPool,
        flagged_minor: bool,
    ) -> Result<ConsentGrant, VisitorError> {
        let today = consent::school_today(&mut *pool.acquire().await?).await?;
        let on_file = OnFile {
            date_of_birth: None,
            flagged_minor,
            flagged_on: today,
        };
        Ok(self.grant(today, &on_file)?)
    }

    /// The consent to store for an active returning `Visitor`, or `None` when
    /// `person_id` is not one. Refuses when they have active embeddings. In a
    /// transaction, this locks the `people` row.
    pub async fn grant_returning(
        &self,
        conn: &mut PgConnection,
        person_id: Uuid,
    ) -> Result<Option<ConsentGrant>, VisitorError> {
        // Lock first, in its own statement, so the next one sees what a
        // concurrent enrollment or withdrawal committed.
        let locked: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM people
             WHERE id = $1 AND person_type = 'visitor' AND status = 'active'
             FOR UPDATE",
        )
        .bind(person_id)
        .fetch_optional(&mut *conn)
        .await?;
        if locked.is_none() {
            return Ok(None);
        }
        let (date_of_birth, flagged_minor, created_at, has_active_embeddings): (
            Option<NaiveDate>,
            Option<bool>,
            DateTime<Utc>,
            bool,
        ) = sqlx::query_as(concat!(
            "SELECT p.date_of_birth, p.is_minor, p.created_at, ",
            active_embeddings_sql!("$2"),
            " FROM people AS p WHERE p.id = $1"
        ))
        .bind(person_id)
        .bind(BIOMETRIC_PROCESSING_SCOPE)
        .fetch_one(&mut *conn)
        .await?;
        if has_active_embeddings {
            return Err(BiometricRefusal::AlreadyActive.into());
        }
        let today = consent::school_today(conn).await?;
        let on_file = OnFile {
            date_of_birth,
            flagged_minor: flagged_minor.unwrap_or(false),
            flagged_on: created_at.date_naive(),
        };
        Ok(Some(self.grant(today, &on_file)?))
    }

    /// Applies the age and Guardian Consent rule (NFR-003, FR-4 D2).
    fn grant(&self, today: NaiveDate, on_file: &OnFile) -> Result<ConsentGrant, BiometricRefusal> {
        let date_of_birth = match (self.date_of_birth, on_file.date_of_birth) {
            (Some(given), Some(stored)) if given != stored => {
                return Err(BiometricRefusal::DateOfBirthMismatch);
            }
            (given, stored) => stored
                .or(given)
                .ok_or(BiometricRefusal::DateOfBirthRequired)?,
        };
        if date_of_birth > today || age_on(date_of_birth, today) > MAX_AGE_YEARS {
            return Err(BiometricRefusal::DateOfBirthInvalid);
        }
        // A date of birth that makes the Guard's "minor" answer wrong on the
        // day it was given may be a typo, so it does not lift the guardian
        // rule. One that the Visitor has simply grown past does.
        let contradicts_guard =
            on_file.flagged_minor && age_on(date_of_birth, on_file.flagged_on) >= ADULT_AGE;
        let is_minor = age_on(date_of_birth, today) < ADULT_AGE || contradicts_guard;
        let guardian = self.guardian.clone().filter(|_| is_minor);
        if is_minor && guardian.is_none() {
            return Err(BiometricRefusal::GuardianConsentRequired);
        }
        Ok(ConsentGrant {
            date_of_birth,
            is_minor,
            guardian,
        })
    }
}

/// Consent that may be stored: an explicit opt-in with a known age, and
/// Guardian Consent for a minor.
pub struct ConsentGrant {
    date_of_birth: NaiveDate,
    is_minor: bool,
    /// Always set for a minor, never for an adult.
    guardian: Option<Guardian>,
}

// ---------------------------------------------------------------------------
// Photos
// ---------------------------------------------------------------------------

/// Checks every photo and, when all pass, encodes them with the embedding
/// model. The work runs on a blocking thread and stays in memory.
pub async fn encode_photos(
    state: &AppState,
    photos: Vec<String>,
) -> Result<Vec<FaceEmbedding>, VisitorError> {
    let engine = state
        .biometrics
        .as_ref()
        .ok_or(BiometricRefusal::Unavailable)?;
    let detector = Arc::clone(&engine.detector);
    let recognizer = Arc::clone(engine.verifier.recognizer());
    tokio::task::spawn_blocking(move || {
        encode_blocking(detector.as_ref(), recognizer.as_ref(), &photos)
    })
    .await
    .map_err(|err| AppError::Internal(err.into()))?
}

fn encode_blocking(
    detector: &dyn FaceDetector,
    recognizer: &dyn FaceRecognizer,
    photos: &[String],
) -> Result<Vec<FaceEmbedding>, VisitorError> {
    let mut crops = Vec::with_capacity(photos.len());
    let mut retakes = Vec::new();
    for (index, photo) in photos.iter().enumerate() {
        match check_photo(detector, photo).map_err(|err| AppError::Internal(err.into()))? {
            Ok(crop) => crops.push(crop),
            Err(issue) => retakes.push(PhotoRetake { index, issue }),
        }
    }
    if !retakes.is_empty() {
        return Err(BiometricRefusal::PhotosRejected(retakes).into());
    }
    let embeddings = crops
        .iter()
        .map(|crop| recognizer.extract_embedding(crop))
        .collect::<Result<_, _>>()
        .map_err(|err| AppError::Internal(err.into()))?;
    Ok(embeddings)
}

/// Decodes one photo and runs the quality checks (FR-4 D3): exactly one face,
/// [`MIN_FACE_SCORE`], and [`MIN_FACE_SIDE_PX`].
fn check_photo(
    detector: &dyn FaceDetector,
    photo: &str,
) -> Result<Result<AlignedCrop112, PhotoIssue>, DetectionError> {
    let Some(frame) =
        decode_base64(photo, MAX_PHOTO_BYTES).and_then(|bytes| decode_image_bytes(&bytes).ok())
    else {
        return Ok(Err(PhotoIssue::InvalidImage));
    };
    let detections = detector.detect(&frame)?;
    let face = match detections.faces() {
        [] => return Ok(Err(PhotoIssue::NoFace)),
        [face] => face,
        _ => return Ok(Err(PhotoIssue::MultipleFaces)),
    };
    if face.score < MIN_FACE_SCORE {
        return Ok(Err(PhotoIssue::LowConfidence));
    }
    if face.bbox.width.min(face.bbox.height) < MIN_FACE_SIDE_PX {
        return Ok(Err(PhotoIssue::FaceTooSmall));
    }
    Ok(align_detection_112(&frame, face).map_err(|_| PhotoIssue::LowConfidence))
}

/// Characters that `bytes` take in padded base64.
const fn max_base64_len(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

/// Decodes padded standard base64 (RFC 4648), after an optional `data:` URL
/// prefix. `None` when it is malformed or longer than `max_bytes`.
fn decode_base64(text: &str, max_bytes: usize) -> Option<Vec<u8>> {
    let text = match text.strip_prefix("data:") {
        Some(url) => url.split_once(";base64,")?.1,
        None => text,
    };
    if text.len() > max_base64_len(max_bytes) || !text.len().is_multiple_of(4) {
        return None;
    }
    let digits = text.trim_end_matches('=');
    if text.len() - digits.len() > 2 {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    for group in digits.as_bytes().chunks(4) {
        let mut bits = 0u32;
        for digit in group {
            let value = match digit {
                b'A'..=b'Z' => digit - b'A',
                b'a'..=b'z' => digit - b'a' + 26,
                b'0'..=b'9' => digit - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            bits = bits << 6 | u32::from(value);
        }
        bits <<= 6 * (4 - group.len());
        // 4 digits hold 3 bytes, and a padded group of 3 or 2 holds 2 or 1.
        bytes.extend_from_slice(&bits.to_be_bytes()[1..group.len()]);
    }
    (bytes.len() <= max_bytes).then_some(bytes)
}

// ---------------------------------------------------------------------------
// Transaction step
// ---------------------------------------------------------------------------

/// Checked consent and the embeddings it covers, ready to store.
pub struct Enrollment {
    pub grant: ConsentGrant,
    pub embeddings: Vec<FaceEmbedding>,
}

/// A stored opt-in, as returned to the `Kiosk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnrolledBiometrics {
    pub consent_record_id: Uuid,
    /// Whether a guardian consented for a minor.
    pub guardian_consent: bool,
    /// One per photo.
    pub embedding_count: usize,
}

impl Enrollment {
    /// Stores the date of birth, the `Consent Record`, the embeddings, and an
    /// `Audit Log` entry for the `Visitor` that `record` just checked in,
    /// inside the same transaction. Roll back on an error.
    ///
    /// A `Consent Record` still active without usable embeddings, such as
    /// after the retention purge, is withdrawn first, because the new opt-in
    /// replaces it. That also deletes any expired embeddings.
    pub async fn store_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        record: &VisitorRecord,
        entry: &VisitorEntry<'_>,
    ) -> Result<EnrolledBiometrics, VisitorError> {
        let person_id = record.person_id;
        let actor = AuditActor::Operator(entry.operator_id);
        match withdraw_consent_in(tx, person_id, actor, SUPERSEDED_REASON).await {
            Ok(_) | Err(ConsentError::NoActiveConsent(_)) => {}
            Err(err) => return Err(AppError::Internal(err.into()).into()),
        }
        sqlx::query("UPDATE people SET date_of_birth = $2, is_minor = $3 WHERE id = $1")
            .bind(person_id)
            .bind(self.grant.date_of_birth)
            .bind(self.grant.is_minor)
            .execute(&mut **tx)
            .await?;
        let guardian = self.grant.guardian.as_ref();
        let (consent_record_id, granted_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
            "INSERT INTO consent_records
                 (person_id, consent_scope, is_minor, guardian_name, guardian_relationship,
                  guardian_consented_at, recorded_by_operator_id)
             VALUES ($1, $2, $3, $4, $5, CASE WHEN $3 THEN now() END, $6)
             RETURNING id, granted_at",
        )
        .bind(person_id)
        .bind(BIOMETRIC_PROCESSING_SCOPE)
        .bind(self.grant.is_minor)
        .bind(guardian.map(|guardian| &guardian.name))
        .bind(guardian.map(|guardian| &guardian.relationship))
        .bind(entry.operator_id)
        .fetch_one(&mut **tx)
        .await?;
        for embedding in &self.embeddings {
            store_embedding_in(tx, person_id, embedding, &StoreEmbeddingOptions::default())
                .await
                .map_err(|err| AppError::Internal(err.into()))?;
        }

        let embedding_count = self.embeddings.len();
        // The date of birth and the guardian stay out of the append-only log.
        let after = json!({
            "person_id": person_id,
            "granted_at": granted_at,
            "is_minor": self.grant.is_minor,
            "guardian_consent": guardian.is_some(),
            "embedding_count": embedding_count,
            "model_version": self.embeddings.first().map(|e| &e.model_version),
            "kiosk_id": entry.kiosk_id,
        });
        audit::append(
            tx,
            &AuditEntry::new(
                actor,
                AUDIT_ACTION,
                CONSENT_RECORD_ENTITY,
                "Visitor biometric opt-in",
            )
            .entity_id(consent_record_id.to_string())
            .before(json!({
                "person_id": person_id,
                "granted_at": null,
                "embedding_count": 0,
            }))
            .after(control::merge(after, entry.audit_context.clone())),
        )
        .await
        .map_err(|err| AppError::Internal(err.into()))?;
        Ok(EnrolledBiometrics {
            consent_record_id,
            guardian_consent: guardian.is_some(),
            embedding_count,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn answers(date_of_birth: Option<NaiveDate>, guardian: bool) -> ConsentAnswers {
        ConsentAnswers {
            date_of_birth,
            guardian: guardian.then(|| Guardian {
                name: "Lito Reyes".into(),
                relationship: "Father".into(),
            }),
        }
    }

    const ADULT: OnFile = OnFile {
        date_of_birth: None,
        flagged_minor: false,
        flagged_on: NaiveDate::MIN,
    };

    #[test]
    fn fr_011_nfr_003_guardian_is_required_up_to_the_eighteenth_birthday() {
        let dob = Some(date(2008, 12, 20));
        let refused = answers(dob, false).grant(date(2026, 12, 19), &ADULT);
        assert_eq!(
            refused.err(),
            Some(BiometricRefusal::GuardianConsentRequired)
        );
        let minor = answers(dob, true).grant(date(2026, 12, 19), &ADULT);
        let minor = minor.ok().unwrap();
        assert!(minor.is_minor && minor.guardian.is_some());

        // On the birthday the Visitor consents, and a guardian is not stored.
        let adult = answers(dob, true).grant(date(2026, 12, 20), &ADULT);
        let adult = adult.ok().unwrap();
        assert!(!adult.is_minor && adult.guardian.is_none());
    }

    #[test]
    fn fr_011_nfr_003_date_of_birth_cannot_quietly_overrule_the_guards_minor_check() {
        let today = date(2026, 12, 20);
        let flagged = |flagged_on| OnFile {
            flagged_minor: true,
            flagged_on,
            ..ADULT
        };
        // Already an adult on the day the Guard answered "minor".
        let refused = answers(Some(date(1990, 1, 1)), false).grant(today, &flagged(today));
        assert_eq!(
            refused.err(),
            Some(BiometricRefusal::GuardianConsentRequired)
        );
        // A minor then, and 18 since.
        let grown = answers(Some(date(2008, 6, 1)), false).grant(today, &flagged(date(2026, 1, 5)));
        assert!(!grown.ok().unwrap().is_minor);
    }

    #[test]
    fn fr_011_nfr_003_date_of_birth_must_be_known_plausible_and_match_the_file() {
        let today = date(2026, 12, 20);
        let on_file = OnFile {
            date_of_birth: Some(date(1990, 5, 17)),
            ..ADULT
        };
        for (given, file, refusal) in [
            (None, &ADULT, BiometricRefusal::DateOfBirthRequired),
            (
                Some(date(2026, 12, 21)),
                &ADULT,
                BiometricRefusal::DateOfBirthInvalid,
            ),
            (
                Some(date(1890, 1, 1)),
                &ADULT,
                BiometricRefusal::DateOfBirthInvalid,
            ),
            (
                Some(date(1990, 5, 18)),
                &on_file,
                BiometricRefusal::DateOfBirthMismatch,
            ),
        ] {
            assert_eq!(
                answers(given, true).grant(today, file).err(),
                Some(refusal),
                "{given:?}"
            );
        }
        assert!(answers(None, false).grant(today, &on_file).is_ok());
    }

    #[test]
    fn fr_011_photos_decode_as_strict_base64() {
        for (text, bytes) in [
            ("", &b""[..]),
            ("Zg==", b"f"),
            ("Zm8=", b"fo"),
            ("Zm9vYmFy", b"foobar"),
            ("+/+/", &[0xfb, 0xff, 0xbf]),
            ("data:image/jpeg;base64,Zm9v", b"foo"),
        ] {
            assert_eq!(decode_base64(text, 6).as_deref(), Some(bytes), "{text}");
        }
        for text in ["Zg", "Z===", "Zm9v\n", "Zm 9", "-_-_", "data:,x", "=Zg="] {
            assert_eq!(decode_base64(text, 6), None, "{text:?}");
        }
        assert_eq!(decode_base64("Zm9vYmFy", 5), None);
    }
}
