//! `FR-14` (`T13`): consent-gated `pgvector` embedding store, the
//! 5-embedding cap, HNSW top-1-per-`Person` lookup, and immediate embedding
//! deletion on consent withdrawal (`FR-005`, `NFR-003`, `NFR-005`,
//! ADR 0002), against a real PostgreSQL + `pgvector` server.

mod common;

use chrono::{Datelike, Duration, NaiveDate, Utc};
use common::TestDb;
use facerecog::audit::AuditActor;
use facerecog::consent::{self, ConsentError};
use facerecog::recognition::{
    EMBEDDING_DIM, Embedding512, EmbeddingStoreError, FaceEmbedding, MAX_EMBEDDINGS_PER_PERSON,
    PersonStatus, StoreEmbeddingOptions, best_match, embedding_count, explain_top_matches,
    store_embedding, store_embedding_in, top_matches,
};
use sqlx::PgPool;
use uuid::Uuid;

const MODEL: &str = "auraface-v1-glintr100";

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

async fn insert_person(pool: &PgPool, date_of_birth: Option<NaiveDate>) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, family_name, date_of_birth)
         VALUES ('student', 'Test', 'Person', $1) RETURNING id",
    )
    .bind(date_of_birth)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 1 January of the year that makes the `Person` `years` or `years + 1`
/// years old today, whatever the school time zone.
fn born_years_ago(years: i32) -> NaiveDate {
    NaiveDate::from_ymd_opt(Utc::now().year() - years - 1, 1, 1).unwrap()
}

async fn adult(pool: &PgPool) -> Uuid {
    insert_person(pool, Some(born_years_ago(30))).await
}

async fn grant_consent(pool: &PgPool, person_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO consent_records (person_id, is_minor) VALUES ($1, FALSE) RETURNING id",
    )
    .bind(person_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn grant_guardian_consent(pool: &PgPool, person_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO consent_records
             (person_id, is_minor, guardian_name, guardian_relationship, guardian_consented_at)
         VALUES ($1, TRUE, 'Test Guardian', 'parent', now()) RETURNING id",
    )
    .bind(person_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn consented_adult(pool: &PgPool) -> Uuid {
    let person = adult(pool).await;
    grant_consent(pool, person).await;
    person
}

/// Unit vector that mixes basis directions by the given weights.
fn mix(weights: &[(usize, f32)]) -> Embedding512 {
    let mut raw = vec![0.0f32; EMBEDDING_DIM];
    for &(axis, weight) in weights {
        raw[axis] += weight;
    }
    Embedding512::from_model_output(&raw).unwrap()
}

fn face(weights: &[(usize, f32)]) -> FaceEmbedding {
    FaceEmbedding::new(mix(weights), MODEL)
}

async fn store(pool: &PgPool, person: Uuid, embedding: &FaceEmbedding) {
    store_embedding(pool, person, embedding, &StoreEmbeddingOptions::default())
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------
// Storage gate and cap
// ---------------------------------------------------------------------------

#[tokio::test]
async fn nfr_003_fr_005_store_ties_embedding_to_active_consent_with_model_version() {
    let db = TestDb::migrated().await;
    let person = adult(&db.pool).await;
    let consent_id = grant_consent(&db.pool, person).await;

    let stored = store_embedding(
        &db.pool,
        person,
        &face(&[(0, 1.0)]),
        &StoreEmbeddingOptions {
            source_photo_path: Some("enrollment/example.jpg".into()),
            expires_at: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(stored.person_id, person);
    assert_eq!(stored.consent_record_id, consent_id);
    assert_eq!(stored.model_version, MODEL);
    assert_eq!(stored.person_embedding_count, 1);

    let (consent_ref, model, dims): (Uuid, String, i32) = sqlx::query_as(
        "SELECT consent_record_id, model_version, vector_dims(embedding)
         FROM face_embeddings WHERE id = $1",
    )
    .bind(stored.id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        (consent_ref, model.as_str(), dims),
        (consent_id, MODEL, 512)
    );

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_fr_005_store_caps_embeddings_at_five_per_person() {
    let db = TestDb::migrated().await;
    let person = consented_adult(&db.pool).await;

    for i in 0..MAX_EMBEDDINGS_PER_PERSON {
        let stored = store_embedding(
            &db.pool,
            person,
            &face(&[(i, 1.0)]),
            &StoreEmbeddingOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(stored.person_embedding_count, i + 1);
    }

    let err = store_embedding(
        &db.pool,
        person,
        &face(&[(9, 1.0)]),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, EmbeddingStoreError::EmbeddingCapReached { person_id, max: 5 } if person_id == person),
        "{err:?}"
    );
    assert_eq!(embedding_count(&db.pool, person).await.unwrap(), 5);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_fr_005_concurrent_stores_never_exceed_the_cap() {
    let db = TestDb::migrated().await;
    let person = consented_adult(&db.pool).await;
    for i in 0..MAX_EMBEDDINGS_PER_PERSON - 1 {
        store(&db.pool, person, &face(&[(i, 1.0)])).await;
    }

    // Transaction A stores the fifth embedding and stays open.
    let mut tx_a = db.pool.begin().await.unwrap();
    store_embedding_in(
        &mut tx_a,
        person,
        &face(&[(10, 1.0)]),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap();

    // A concurrent store for the same Person must wait for A, not count
    // A's uncommitted row as missing and insert a sixth.
    let pool = db.pool.clone();
    let mut racer = tokio::spawn(async move {
        store_embedding(
            &pool,
            person,
            &face(&[(11, 1.0)]),
            &StoreEmbeddingOptions::default(),
        )
        .await
    });
    let early = tokio::time::timeout(std::time::Duration::from_millis(500), &mut racer).await;
    assert!(
        early.is_err(),
        "the racing store must block on the Person lock"
    );

    tx_a.commit().await.unwrap();
    let err = racer.await.unwrap().unwrap_err();
    assert!(
        matches!(err, EmbeddingStoreError::EmbeddingCapReached { .. }),
        "{err:?}"
    );
    assert_eq!(embedding_count(&db.pool, person).await.unwrap(), 5);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_store_refuses_without_an_active_consent_record() {
    let db = TestDb::migrated().await;
    let person = adult(&db.pool).await;

    let err = store_embedding(
        &db.pool,
        person,
        &face(&[(0, 1.0)]),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, EmbeddingStoreError::NoActiveConsent(id) if id == person));

    let missing = Uuid::new_v4();
    let err = store_embedding(
        &db.pool,
        missing,
        &face(&[(0, 1.0)]),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, EmbeddingStoreError::PersonNotFound(id) if id == missing));
    assert_eq!(embedding_count(&db.pool, person).await.unwrap(), 0);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_store_refuses_minor_without_guardian_consent() {
    let db = TestDb::migrated().await;
    let minor = insert_person(&db.pool, Some(born_years_ago(12))).await;
    // Consent wrongly recorded as an adult's, with no guardian.
    grant_consent(&db.pool, minor).await;

    let err = store_embedding(
        &db.pool,
        minor,
        &face(&[(0, 1.0)]),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, EmbeddingStoreError::GuardianConsentRequired(id) if id == minor),
        "{err:?}"
    );
    assert_eq!(embedding_count(&db.pool, minor).await.unwrap(), 0);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_store_accepts_minor_with_guardian_consent() {
    let db = TestDb::migrated().await;
    let minor = insert_person(&db.pool, Some(born_years_ago(12))).await;
    grant_guardian_consent(&db.pool, minor).await;

    store(&db.pool, minor, &face(&[(0, 1.0)])).await;
    assert_eq!(embedding_count(&db.pool, minor).await.unwrap(), 1);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_store_fails_closed_when_date_of_birth_is_unknown() {
    let db = TestDb::migrated().await;
    let unknown_age = insert_person(&db.pool, None).await;
    grant_consent(&db.pool, unknown_age).await;

    let err = store_embedding(
        &db.pool,
        unknown_age,
        &face(&[(0, 1.0)]),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, EmbeddingStoreError::DateOfBirthUnknown(id) if id == unknown_age));

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_store_in_rolls_back_with_the_callers_transaction() {
    let db = TestDb::migrated().await;
    let person = consented_adult(&db.pool).await;

    let mut tx = db.pool.begin().await.unwrap();
    store_embedding_in(
        &mut tx,
        person,
        &face(&[(0, 1.0)]),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();

    assert_eq!(embedding_count(&db.pool, person).await.unwrap(), 0);

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Consent withdrawal
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_005_nfr_003_withdrawal_deletes_all_embeddings_immediately() {
    let db = TestDb::migrated().await;
    let person = adult(&db.pool).await;
    let consent_id = grant_consent(&db.pool, person).await;
    for i in 0..3 {
        store(&db.pool, person, &face(&[(i, 1.0)])).await;
    }
    let bystander = consented_adult(&db.pool).await;
    store(&db.pool, bystander, &face(&[(100, 1.0)])).await;
    assert_eq!(
        best_match(&db.pool, &face(&[(0, 1.0)]))
            .await
            .unwrap()
            .unwrap()
            .person_id,
        person
    );

    let withdrawal = consent::withdraw_consent(
        &db.pool,
        person,
        AuditActor::System,
        "  Withdrawn by parent request  ",
    )
    .await
    .unwrap();

    assert_eq!(withdrawal.consent_record_id, consent_id);
    assert_eq!(withdrawal.embeddings_deleted, 3);
    assert_eq!(embedding_count(&db.pool, person).await.unwrap(), 0);
    assert_eq!(embedding_count(&db.pool, bystander).await.unwrap(), 1);

    let (withdrawn_at, reason): (Option<chrono::DateTime<Utc>>, Option<String>) =
        sqlx::query_as("SELECT withdrawn_at, withdrawal_reason FROM consent_records WHERE id = $1")
            .bind(consent_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(withdrawn_at, Some(withdrawal.withdrawn_at));
    assert_eq!(reason.as_deref(), Some("Withdrawn by parent request"));

    // The withdrawn Person no longer matches at all (FR-2 D2).
    let after = top_matches(&db.pool, &face(&[(0, 1.0)]), 10).await.unwrap();
    assert!(after.iter().all(|m| m.person_id != person));

    // New embeddings are refused until consent is granted again.
    let err = store_embedding(
        &db.pool,
        person,
        &face(&[(0, 1.0)]),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, EmbeddingStoreError::NoActiveConsent(_)));

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_fr_005_withdrawal_appends_an_audit_log_entry() {
    let db = TestDb::migrated().await;
    let operator: Uuid = sqlx::query_scalar(
        "INSERT INTO operators (username, display_name, role_preset, password_hash)
         VALUES ('registrar', 'Test Operator', 'registrar', 'x') RETURNING id",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let person = consented_adult(&db.pool).await;
    store(&db.pool, person, &face(&[(0, 1.0)])).await;
    store(&db.pool, person, &face(&[(1, 1.0)])).await;

    let withdrawal = consent::withdraw_consent(
        &db.pool,
        person,
        AuditActor::Operator(operator),
        "Consent withdrawn",
    )
    .await
    .unwrap();

    let (action, entity_type, entity_id, actor, reason, after): (
        String,
        String,
        Option<String>,
        Option<Uuid>,
        String,
        serde_json::Value,
    ) = sqlx::query_as(
        "SELECT action, entity_type, entity_id, actor_operator_id, reason, after_state
         FROM audit_log WHERE id = $1",
    )
    .bind(withdrawal.audit_log_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(action, "consent.withdraw");
    assert_eq!(entity_type, "consent_record");
    assert_eq!(entity_id, Some(withdrawal.consent_record_id.to_string()));
    assert_eq!(actor, Some(operator));
    assert_eq!(reason, "Consent withdrawn");
    assert_eq!(after["embeddings_deleted"], 2);
    assert_eq!(after["embedding_count"], 0);

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_nfr_003_withdrawal_rolls_back_as_one_unit() {
    let db = TestDb::migrated().await;
    let person = consented_adult(&db.pool).await;
    store(&db.pool, person, &face(&[(0, 1.0)])).await;

    let mut tx = db.pool.begin().await.unwrap();
    consent::withdraw_consent_in(&mut tx, person, AuditActor::System, "Rolled back")
        .await
        .unwrap();
    tx.rollback().await.unwrap();

    assert_eq!(embedding_count(&db.pool, person).await.unwrap(), 1);
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM consent_records WHERE person_id = $1 AND withdrawn_at IS NULL",
    )
    .bind(person)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(active, 1);
    let audits: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'consent.withdraw'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(audits, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_withdrawal_refuses_blank_reason_and_missing_consent() {
    let db = TestDb::migrated().await;
    let person = consented_adult(&db.pool).await;
    store(&db.pool, person, &face(&[(0, 1.0)])).await;

    let err = consent::withdraw_consent(&db.pool, person, AuditActor::System, "  ")
        .await
        .unwrap_err();
    assert!(matches!(err, ConsentError::BlankReason));
    assert_eq!(embedding_count(&db.pool, person).await.unwrap(), 1);

    consent::withdraw_consent(&db.pool, person, AuditActor::System, "First")
        .await
        .unwrap();
    let err = consent::withdraw_consent(&db.pool, person, AuditActor::System, "Second")
        .await
        .unwrap_err();
    assert!(matches!(err, ConsentError::NoActiveConsent(id) if id == person));

    let missing = Uuid::new_v4();
    let err = consent::withdraw_consent(&db.pool, missing, AuditActor::System, "Missing")
        .await
        .unwrap_err();
    assert!(matches!(err, ConsentError::PersonNotFound(id) if id == missing));

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// HNSW cosine lookup
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_005_lookup_returns_best_embedding_per_person_ranked_by_similarity() {
    let db = TestDb::migrated().await;
    let near = consented_adult(&db.pool).await;
    let far = consented_adult(&db.pool).await;

    // `near` holds five embeddings. Only the closest one should count.
    store(&db.pool, near, &face(&[(0, 1.0), (1, 1.0)])).await;
    store(&db.pool, near, &face(&[(0, 1.0), (2, 1.0)])).await;
    store(&db.pool, near, &face(&[(0, 1.0)])).await;
    store(&db.pool, near, &face(&[(3, 1.0)])).await;
    store(&db.pool, near, &face(&[(4, 1.0)])).await;
    store(&db.pool, far, &face(&[(0, 1.0), (5, 3.0)])).await;
    store(&db.pool, far, &face(&[(6, 1.0)])).await;

    let query = face(&[(0, 1.0)]);
    let matches = top_matches(&db.pool, &query, 10).await.unwrap();

    assert_eq!(matches.len(), 2, "one entry per Person: {matches:?}");
    assert_eq!(matches[0].person_id, near);
    assert!((matches[0].similarity - 1.0).abs() < 1e-5);
    assert_eq!(matches[0].person_status, PersonStatus::Active);
    assert_eq!(matches[1].person_id, far);
    let expected_far = 1.0 / 10f64.sqrt();
    assert!((matches[1].similarity - expected_far).abs() < 1e-5);
    assert!(matches[0].similarity > matches[1].similarity);

    let best = best_match(&db.pool, &query).await.unwrap().unwrap();
    assert_eq!(best, matches[0]);

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_lookup_filters_model_version_and_expiry_but_keeps_archived_people() {
    let db = TestDb::migrated().await;
    let archived = consented_adult(&db.pool).await;
    store(&db.pool, archived, &face(&[(0, 1.0), (1, 0.2)])).await;
    sqlx::query("UPDATE people SET status = 'archived', archived_at = now() WHERE id = $1")
        .bind(archived)
        .execute(&db.pool)
        .await
        .unwrap();

    let other_model = consented_adult(&db.pool).await;
    store(
        &db.pool,
        other_model,
        &FaceEmbedding::new(mix(&[(0, 1.0)]), "some-other-model"),
    )
    .await;

    let expired = consented_adult(&db.pool).await;
    store_embedding(
        &db.pool,
        expired,
        &face(&[(0, 1.0)]),
        &StoreEmbeddingOptions {
            source_photo_path: None,
            expires_at: Some(Utc::now() + Duration::milliseconds(300)),
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    let matches = top_matches(&db.pool, &face(&[(0, 1.0)]), 10).await.unwrap();
    assert_eq!(matches.len(), 1, "{matches:?}");
    assert_eq!(matches[0].person_id, archived);
    assert_eq!(matches[0].person_status, PersonStatus::Archived);

    let none = best_match(
        &db.pool,
        &FaceEmbedding::new(mix(&[(0, 1.0)]), "unknown-model"),
    )
    .await
    .unwrap();
    assert!(none.is_none());

    let err = top_matches(&db.pool, &face(&[(0, 1.0)]), 0)
        .await
        .unwrap_err();
    assert!(matches!(err, EmbeddingStoreError::InvalidLimit(0)));

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_nfr_008_lookup_uses_the_hnsw_index_and_ranks_top_1() {
    let db = TestDb::migrated().await;

    // 600 consented adults with 2 random embeddings each, inserted in bulk.
    sqlx::query(
        "WITH new_people AS (
             INSERT INTO people (person_type, given_name, family_name, date_of_birth)
             SELECT 'student', 'Bulk', 'Person', DATE '1990-01-01'
             FROM generate_series(1, 600)
             RETURNING id
         ),
         new_consents AS (
             INSERT INTO consent_records (person_id, is_minor)
             SELECT id, FALSE FROM new_people
             RETURNING id, person_id
         )
         INSERT INTO face_embeddings (person_id, consent_record_id, embedding, model_version)
         SELECT c.person_id, c.id,
                ARRAY(SELECT random() - 0.5 + 0 * n FROM generate_series(1, 512))::vector(512),
                $1
         FROM new_consents c, generate_series(1, 2) AS n",
    )
    .bind(MODEL)
    .execute(&db.pool)
    .await
    .unwrap();

    let target = consented_adult(&db.pool).await;
    let target_face = face(&[(7, 1.0), (8, 0.5), (9, -0.25)]);
    store(&db.pool, target, &target_face).await;
    sqlx::query("ANALYZE face_embeddings")
        .execute(&db.pool)
        .await
        .unwrap();

    let plan = explain_top_matches(&db.pool, &target_face, 1)
        .await
        .unwrap()
        .join("\n");
    assert!(
        plan.contains("face_embeddings_embedding_hnsw_idx"),
        "lookup must use the HNSW index:\n{plan}"
    );

    let best = best_match(&db.pool, &target_face).await.unwrap().unwrap();
    assert_eq!(best.person_id, target);
    assert!(best.similarity > 0.999, "{best:?}");

    let top = top_matches(&db.pool, &target_face, 5).await.unwrap();
    assert_eq!(top.len(), 5);
    assert_eq!(top[0].person_id, target);
    assert!(top.windows(2).all(|w| w[0].similarity >= w[1].similarity));
    let mut people: Vec<Uuid> = top.iter().map(|m| m.person_id).collect();
    people.sort();
    people.dedup();
    assert_eq!(people.len(), 5, "one entry per Person");

    db.cleanup().await;
}
