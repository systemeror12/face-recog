//! Consent-gated `pgvector` face embedding store (`FR-005`, `NFR-003`,
//! ADR 0002, `FR-2 D2`, `D3`, `D6`).
//!
//! - [`store_embedding_in`] and [`store_embedding`] add one `vector(512)`
//!   embedding for a `Person`, tagged with its `model_version`. They refuse
//!   unless the `Person` has an active `Consent Record` that authorizes
//!   biometric processing (Guardian Consent for a minor), and they cap each
//!   `Person` at [`MAX_EMBEDDINGS_PER_PERSON`].
//! - [`top_matches`] and [`best_match`] run the HNSW cosine search and return
//!   the single highest-scoring embedding per `Person`, with the `Person`'s
//!   [`PersonStatus`] so the caller can reject archived or inactive matches
//!   after lookup (`FR-2 D3`).
//! - Withdrawal deletes embeddings in [`crate::consent::withdraw`].
//!
//! Vectors are bound in `pgvector` text form (`'[0.1,0.2,...]'::vector`).
//! Rust prints each `f32` in its shortest round-trip form, so the stored
//! values match the [`Embedding512`] exactly. This avoids a second `sqlx`
//! version, which the `pgvector` crate would pull in.

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::recognizer::{Embedding512, FaceEmbedding};
use crate::consent::{self, ConsentRefusal, SCHOOL_TODAY_SQL};

/// Most embeddings one `Person` may hold, across all model versions
/// (`FR-2 D6`).
pub const MAX_EMBEDDINGS_PER_PERSON: usize = 5;

/// Most `Persons` one [`top_matches`] call may return.
pub const MAX_TOP_MATCHES: usize = 100;

/// HNSW candidate list size the server uses by default. Each search raises
/// it to at least the number of candidates it needs.
const MIN_EF_SEARCH: usize = 40;

/// Lifecycle status of a `Person` (`people.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PersonStatus {
    Active,
    Inactive,
    Archived,
}

impl PersonStatus {
    /// Value stored in `people.status`.
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Inactive => "inactive",
            Self::Archived => "archived",
        }
    }

    /// Parses a stored `people.status` value.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Self::Active),
            "inactive" => Some(Self::Inactive),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }

    /// Whether a match on this `Person` may record attendance.
    pub fn is_active(self) -> bool {
        self == Self::Active
    }
}

/// Optional fields for a new embedding.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreEmbeddingOptions {
    /// Relative path of the enrollment photo the embedding came from.
    pub source_photo_path: Option<String>,
    /// When the embedding stops matching and becomes due for purge, for
    /// opt-in `Visitor` biometrics (`NFR-006`).
    pub expires_at: Option<DateTime<Utc>>,
}

/// A stored embedding row, without its vector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEmbedding {
    pub id: Uuid,
    pub person_id: Uuid,
    /// The `Consent Record` that authorized it.
    pub consent_record_id: Uuid,
    pub model_version: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// How many embeddings the `Person` holds now, this one included.
    pub person_embedding_count: usize,
}

/// The best-scoring embedding of one `Person` for a query.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingMatch {
    pub person_id: Uuid,
    /// Lifecycle status of the `Person`. Archived and inactive `Persons`
    /// still match (`FR-2 D3`). The caller rejects them after lookup.
    pub person_status: PersonStatus,
    pub embedding_id: Uuid,
    pub consent_record_id: Uuid,
    /// Cosine similarity, `1 - (embedding <=> query)`, clamped to
    /// `-1.0..=1.0`. Compare it with the `Institution Profile`
    /// recognition similarity threshold.
    pub similarity: f64,
}

/// Errors from the embedding store.
#[derive(Debug, thiserror::Error)]
pub enum EmbeddingStoreError {
    #[error("person {0} not found")]
    PersonNotFound(Uuid),
    /// No active `biometric_processing` `Consent Record` (`NFR-003`).
    #[error("person {0} has no active consent record")]
    NoActiveConsent(Uuid),
    /// The `Person` is under 18, or was a minor at consent time, and the
    /// `Consent Record` has no Guardian Consent (`NFR-003`).
    #[error("person {0} is a minor without guardian consent")]
    GuardianConsentRequired(Uuid),
    /// The `Person` has no date of birth, so the minor rule cannot be
    /// checked, and the `Consent Record` has no Guardian Consent.
    #[error("person {0} has no date of birth and no guardian consent")]
    DateOfBirthUnknown(Uuid),
    /// The `Person` already holds [`MAX_EMBEDDINGS_PER_PERSON`] embeddings.
    #[error("person {person_id} already has the maximum of {max} face embeddings")]
    EmbeddingCapReached { person_id: Uuid, max: usize },
    #[error("embedding model version must not be blank")]
    BlankModelVersion,
    #[error("match limit must be between 1 and {MAX_TOP_MATCHES}, got {0}")]
    InvalidLimit(usize),
    #[error("people row has an unknown status {0:?}")]
    UnknownPersonStatus(String),
    #[error("embedding store database error: {0}")]
    Database(#[from] sqlx::Error),
}

/// Stores one embedding for `person_id` in its own transaction. See
/// [`store_embedding_in`].
pub async fn store_embedding(
    pool: &PgPool,
    person_id: Uuid,
    embedding: &FaceEmbedding,
    options: &StoreEmbeddingOptions,
) -> Result<StoredEmbedding, EmbeddingStoreError> {
    let mut tx = pool.begin().await?;
    let stored = store_embedding_in(&mut tx, person_id, embedding, options).await?;
    tx.commit().await?;
    Ok(stored)
}

/// Stores one embedding for `person_id` inside the caller's transaction,
/// for flows that must commit it together with other rows (for example
/// Walk-in `Visitor` registration, `FR-012`).
///
/// It locks the `people` row `FOR UPDATE` first, so concurrent stores and
/// consent withdrawals for the same `Person` run one at a time and the cap
/// cannot be exceeded. Then it checks, in order:
///
/// 1. The `Person` exists ([`EmbeddingStoreError::PersonNotFound`]).
/// 2. An active `Consent Record` exists
///    ([`EmbeddingStoreError::NoActiveConsent`]).
/// 3. That record authorizes biometric processing for the `Person`'s age on
///    the school-local date ([`EmbeddingStoreError::GuardianConsentRequired`],
///    [`EmbeddingStoreError::DateOfBirthUnknown`]). See
///    [`consent::ActiveConsent::authorizes_biometrics`].
/// 4. The `Person` holds fewer than [`MAX_EMBEDDINGS_PER_PERSON`]
///    embeddings ([`EmbeddingStoreError::EmbeddingCapReached`]).
///
/// The new row is tied to the active `Consent Record`. A refusal changes
/// nothing, and the caller should roll back on any error.
pub async fn store_embedding_in(
    tx: &mut Transaction<'_, Postgres>,
    person_id: Uuid,
    embedding: &FaceEmbedding,
    options: &StoreEmbeddingOptions,
) -> Result<StoredEmbedding, EmbeddingStoreError> {
    let model_version = embedding.model_version.trim();
    if model_version.is_empty() {
        return Err(EmbeddingStoreError::BlankModelVersion);
    }

    let person: Option<(Option<NaiveDate>, NaiveDate)> = sqlx::query_as(sqlx::AssertSqlSafe(
        format!("SELECT date_of_birth, {SCHOOL_TODAY_SQL} FROM people WHERE id = $1 FOR UPDATE"),
    ))
    .bind(person_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (date_of_birth, today) = person.ok_or(EmbeddingStoreError::PersonNotFound(person_id))?;

    let consent = consent::find_active(tx, person_id, true)
        .await?
        .ok_or(EmbeddingStoreError::NoActiveConsent(person_id))?;
    consent
        .authorizes_biometrics(date_of_birth, today)
        .map_err(|refusal| match refusal {
            ConsentRefusal::GuardianConsentRequired => {
                EmbeddingStoreError::GuardianConsentRequired(person_id)
            }
            ConsentRefusal::DateOfBirthUnknown => {
                EmbeddingStoreError::DateOfBirthUnknown(person_id)
            }
        })?;

    let existing: i64 =
        sqlx::query_scalar("SELECT count(*) FROM face_embeddings WHERE person_id = $1")
            .bind(person_id)
            .fetch_one(&mut **tx)
            .await?;
    let existing = usize::try_from(existing).unwrap_or(usize::MAX);
    if existing >= MAX_EMBEDDINGS_PER_PERSON {
        return Err(EmbeddingStoreError::EmbeddingCapReached {
            person_id,
            max: MAX_EMBEDDINGS_PER_PERSON,
        });
    }

    let (id, created_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO face_embeddings
             (person_id, consent_record_id, embedding, model_version,
              source_photo_path, expires_at)
         VALUES ($1, $2, $3::vector, $4, $5, $6)
         RETURNING id, created_at",
    )
    .bind(person_id)
    .bind(consent.id)
    .bind(vector_text(&embedding.vector))
    .bind(model_version)
    .bind(options.source_photo_path.as_deref())
    .bind(options.expires_at)
    .fetch_one(&mut **tx)
    .await?;

    Ok(StoredEmbedding {
        id,
        person_id,
        consent_record_id: consent.id,
        model_version: model_version.to_owned(),
        expires_at: options.expires_at,
        created_at,
        person_embedding_count: existing + 1,
    })
}

/// How many embeddings `person_id` holds, across all model versions.
pub async fn embedding_count(pool: &PgPool, person_id: Uuid) -> Result<usize, sqlx::Error> {
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM face_embeddings WHERE person_id = $1")
            .bind(person_id)
            .fetch_one(pool)
            .await?;
    Ok(usize::try_from(count).unwrap_or(usize::MAX))
}

/// The single best match for `query`, or `None` when no consented
/// embedding with the same model version exists. See [`top_matches`].
pub async fn best_match(
    pool: &PgPool,
    query: &FaceEmbedding,
) -> Result<Option<EmbeddingMatch>, EmbeddingStoreError> {
    Ok(top_matches(pool, query, 1).await?.into_iter().next())
}

/// Up to `limit` `Persons` whose embeddings are closest to `query` by
/// cosine distance, best first, with one entry per `Person` (their highest
/// scoring embedding, `FR-2 D6`).
///
/// Only embeddings with `query.model_version`, not expired, and tied to an
/// active `Consent Record` are considered. `Person` status is not filtered,
/// so archived consented `Persons` still match (`FR-2 D3`).
///
/// The inner search orders by `embedding <=> query` so PostgreSQL can use
/// the `face_embeddings_embedding_hnsw_idx` HNSW index. It fetches
/// `limit * MAX_EMBEDDINGS_PER_PERSON` candidates, enough to cover `limit`
/// distinct `Persons`, with `hnsw.ef_search` raised to match and
/// `hnsw.iterative_scan = relaxed_order` so the `model_version` and expiry
/// filters cannot starve the result. Results are re-sorted exactly after
/// the index scan. HNSW is approximate, so on very large sets a true
/// nearest neighbor can occasionally be missed.
pub async fn top_matches(
    pool: &PgPool,
    query: &FaceEmbedding,
    limit: usize,
) -> Result<Vec<EmbeddingMatch>, EmbeddingStoreError> {
    let candidates = candidate_count(limit)?;
    let mut tx = pool.begin().await?;
    configure_hnsw_search(&mut tx, candidates).await?;
    let rows: Vec<MatchRow> = sqlx::query_as(TOP_MATCHES_SQL)
        .bind(vector_text(&query.vector))
        .bind(query.model_version.trim())
        .bind(candidates as i64)
        .bind(limit as i64)
        .bind(consent::BIOMETRIC_PROCESSING_SCOPE)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    rows.into_iter().map(MatchRow::into_match).collect()
}

/// The PostgreSQL plan of the [`top_matches`] query, one line per entry,
/// under the same search settings. Lets the `FR-29` benchmark and tests
/// confirm the HNSW index is used. Runs `EXPLAIN` without `ANALYZE`.
pub async fn explain_top_matches(
    pool: &PgPool,
    query: &FaceEmbedding,
    limit: usize,
) -> Result<Vec<String>, EmbeddingStoreError> {
    let candidates = candidate_count(limit)?;
    let mut tx = pool.begin().await?;
    configure_hnsw_search(&mut tx, candidates).await?;
    let lines: Vec<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("EXPLAIN {TOP_MATCHES_SQL}")))
            .bind(vector_text(&query.vector))
            .bind(query.model_version.trim())
            .bind(candidates as i64)
            .bind(limit as i64)
            .bind(consent::BIOMETRIC_PROCESSING_SCOPE)
            .fetch_all(&mut *tx)
            .await?;
    tx.rollback().await?;
    Ok(lines)
}

/// Candidates the index scan must return to cover `limit` `Persons`.
fn candidate_count(limit: usize) -> Result<usize, EmbeddingStoreError> {
    if limit == 0 || limit > MAX_TOP_MATCHES {
        return Err(EmbeddingStoreError::InvalidLimit(limit));
    }
    Ok(limit * MAX_EMBEDDINGS_PER_PERSON)
}

/// Sets transaction-local HNSW search settings.
async fn configure_hnsw_search(
    tx: &mut Transaction<'_, Postgres>,
    candidates: usize,
) -> Result<(), sqlx::Error> {
    let ef_search = candidates.max(MIN_EF_SEARCH).to_string();
    sqlx::query(
        "SELECT set_config('hnsw.ef_search', $1, true),
                set_config('hnsw.iterative_scan', 'relaxed_order', true)",
    )
    .bind(ef_search)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Parameters: `$1` query vector text, `$2` model version, `$3` candidate
/// count, `$4` result limit, `$5` consent scope.
///
/// The `MATERIALIZED` candidate scan touches only `face_embeddings`, so its
/// `ORDER BY embedding <=> $1 LIMIT $3` stays an HNSW index scan. Consent
/// and `Person` joins run on the small candidate set afterwards.
const TOP_MATCHES_SQL: &str = "WITH candidates AS MATERIALIZED (
         SELECT fe.id, fe.person_id, fe.consent_record_id,
                fe.embedding <=> $1::vector AS distance
         FROM face_embeddings fe
         WHERE fe.model_version = $2
           AND (fe.expires_at IS NULL OR fe.expires_at > now())
         ORDER BY fe.embedding <=> $1::vector
         LIMIT $3
     ),
     best_per_person AS (
         SELECT DISTINCT ON (c.person_id)
                c.person_id, p.status AS person_status, c.id AS embedding_id,
                c.consent_record_id, c.distance
         FROM candidates c
         JOIN consent_records cr
           ON cr.id = c.consent_record_id AND cr.person_id = c.person_id
         JOIN people p ON p.id = c.person_id
         WHERE cr.withdrawn_at IS NULL AND cr.consent_scope = $5
         ORDER BY c.person_id, c.distance, c.id
     )
     SELECT person_id, person_status, embedding_id, consent_record_id, distance
     FROM best_per_person
     ORDER BY distance, person_id
     LIMIT $4";

#[derive(sqlx::FromRow)]
struct MatchRow {
    person_id: Uuid,
    person_status: String,
    embedding_id: Uuid,
    consent_record_id: Uuid,
    distance: f64,
}

impl MatchRow {
    fn into_match(self) -> Result<EmbeddingMatch, EmbeddingStoreError> {
        let person_status = PersonStatus::from_db(&self.person_status)
            .ok_or(EmbeddingStoreError::UnknownPersonStatus(self.person_status))?;
        Ok(EmbeddingMatch {
            person_id: self.person_id,
            person_status,
            embedding_id: self.embedding_id,
            consent_record_id: self.consent_record_id,
            similarity: similarity_from_distance(self.distance),
        })
    }
}

/// Cosine similarity from a `pgvector` cosine distance, clamped to
/// `-1.0..=1.0`. A non-finite distance scores as `-1.0`.
fn similarity_from_distance(distance: f64) -> f64 {
    let similarity = 1.0 - distance;
    if similarity.is_finite() {
        similarity.clamp(-1.0, 1.0)
    } else {
        -1.0
    }
}

/// `pgvector` text form of `vector`, for a `$n::vector` parameter.
fn vector_text(vector: &Embedding512) -> String {
    let mut text = String::with_capacity(vector.as_slice().len() * 12 + 2);
    text.push('[');
    for (i, value) in vector.as_slice().iter().enumerate() {
        if i > 0 {
            text.push(',');
        }
        text.push_str(&value.to_string());
    }
    text.push(']');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recognition::EMBEDDING_DIM;

    #[test]
    fn fr_005_vector_text_round_trips_every_f32() {
        let raw: Vec<f32> = (0..EMBEDDING_DIM)
            .map(|i| ((i as f32) * 0.37).sin() + 1e-7)
            .collect();
        let vector = Embedding512::from_model_output(&raw).unwrap();
        let text = vector_text(&vector);
        assert!(text.starts_with('[') && text.ends_with(']'));
        let parsed: Vec<f32> = text[1..text.len() - 1]
            .split(',')
            .map(|part| part.parse().unwrap())
            .collect();
        assert_eq!(parsed.as_slice(), vector.as_slice());
    }

    #[test]
    fn fr_005_similarity_from_distance_is_clamped() {
        assert_eq!(similarity_from_distance(0.0), 1.0);
        assert_eq!(similarity_from_distance(-1e-7), 1.0);
        assert_eq!(similarity_from_distance(2.5), -1.0);
        assert_eq!(similarity_from_distance(f64::NAN), -1.0);
        assert!((similarity_from_distance(0.25) - 0.75).abs() < 1e-12);
    }

    #[test]
    fn fr_005_candidate_count_covers_limit_people() {
        assert_eq!(candidate_count(1).unwrap(), MAX_EMBEDDINGS_PER_PERSON);
        assert_eq!(
            candidate_count(MAX_TOP_MATCHES).unwrap(),
            MAX_TOP_MATCHES * MAX_EMBEDDINGS_PER_PERSON
        );
        assert!(matches!(
            candidate_count(0),
            Err(EmbeddingStoreError::InvalidLimit(0))
        ));
        assert!(candidate_count(MAX_TOP_MATCHES + 1).is_err());
    }

    #[test]
    fn fr_005_person_status_round_trips() {
        for status in [
            PersonStatus::Active,
            PersonStatus::Inactive,
            PersonStatus::Archived,
        ] {
            assert_eq!(PersonStatus::from_db(status.as_db_str()), Some(status));
        }
        assert_eq!(PersonStatus::from_db("deleted"), None);
        assert!(PersonStatus::Active.is_active());
        assert!(!PersonStatus::Archived.is_active());
    }
}
