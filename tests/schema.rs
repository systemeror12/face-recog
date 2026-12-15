//! Schema tests for `migrations/0001_initial_schema.sql` against a real
//! PostgreSQL + `pgvector` server.

mod common;

use common::{TestDb, vector_literal};
use sqlx::PgPool;
use uuid::Uuid;

const CHECK_VIOLATION: &str = "23514";
const UNIQUE_VIOLATION: &str = "23505";
const FOREIGN_KEY_VIOLATION: &str = "23503";
const DATA_EXCEPTION: &str = "22000";

/// SQLSTATE of a failed statement, or `None` when it succeeded.
fn sql_state<T>(result: &Result<T, sqlx::Error>) -> Option<String> {
    match result {
        Ok(_) => None,
        Err(sqlx::Error::Database(err)) => err.code().map(|code| code.into_owned()),
        Err(other) => panic!("expected a database error, got {other}"),
    }
}

const EXPECTED_TABLES: [&str; 13] = [
    "attendance_records",
    "audit_log",
    "consent_records",
    "face_embeddings",
    "institution_profile",
    "kiosks",
    "offline_replay_receipts",
    "offline_sync_exceptions",
    "operators",
    "people",
    "person_identifiers",
    "scan_events",
    "sessions",
];

async fn public_tables(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE'
           AND table_name <> '_sqlx_migrations'
         ORDER BY table_name",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn column_type(pool: &PgPool, table: &str, column: &str) -> String {
    sqlx::query_scalar(
        "SELECT format_type(a.atttypid, a.atttypmod)
         FROM pg_attribute a
         WHERE a.attrelid = $1::regclass AND a.attname = $2 AND NOT a.attisdropped",
    )
    .bind(table)
    .bind(column)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_person(pool: &PgPool, person_type: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, family_name)
         VALUES ($1, 'Test', 'Person') RETURNING id",
    )
    .bind(person_type)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_adult_consent(pool: &PgPool, person_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO consent_records (person_id, is_minor) VALUES ($1, FALSE) RETURNING id",
    )
    .bind(person_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_kiosk(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn insert_operator(pool: &PgPool, username: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO operators (username, display_name, role_preset, password_hash)
         VALUES ($1, 'Test Operator', 'guard', '$argon2id$placeholder') RETURNING id",
    )
    .bind(username)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn nfr_007_migrations_apply_cleanly_on_postgres_pgvector() {
    let db = TestDb::migrated().await;

    let applied: Vec<(i64, bool)> =
        sqlx::query_as("SELECT version, success FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert!(
        applied.contains(&(1, true)),
        "expected initial schema migration to apply: {applied:?}"
    );
    assert!(
        applied.iter().all(|&(_, success)| success),
        "every applied migration must succeed: {applied:?}"
    );

    let vector_version: String =
        sqlx::query_scalar("SELECT extversion FROM pg_extension WHERE extname = 'vector'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(
        vector_version.starts_with("0.8."),
        "pgvector {vector_version}"
    );

    assert_eq!(public_tables(&db.pool).await, EXPECTED_TABLES);

    // Re-running on an up-to-date database is a no-op.
    facerecog::db::migrate(&db.pool).await.unwrap();

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_009_schema_has_no_legacy_seeku_tables() {
    let db = TestDb::migrated().await;
    for table in public_tables(&db.pool).await {
        assert!(!table.starts_with("tbl_"), "legacy-style table {table}");
    }
    db.cleanup().await;
}

#[test]
fn nfr_009_dependency_graph_has_no_sql_server_drivers() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.lock"))
        .expect("Cargo.lock is committed");
    for forbidden in ["tiberius", "odbc", "mssql"] {
        assert!(
            !lock.contains(&format!("name = \"{forbidden}")),
            "unexpected dependency {forbidden}"
        );
    }
}

#[tokio::test]
async fn nfr_003_face_embeddings_store_vector_512_with_hnsw_cosine_index() {
    let db = TestDb::migrated().await;

    assert_eq!(
        column_type(&db.pool, "face_embeddings", "embedding").await,
        "vector(512)"
    );

    let index_def: String = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes WHERE indexname = 'face_embeddings_embedding_hnsw_idx'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(index_def.contains("USING hnsw"), "{index_def}");
    assert!(index_def.contains("vector_cosine_ops"), "{index_def}");

    let person = insert_person(&db.pool, "student").await;
    let consent = insert_adult_consent(&db.pool, person).await;
    sqlx::query(
        "INSERT INTO face_embeddings (person_id, consent_record_id, embedding, model_version)
         VALUES ($1, $2, $3::vector, 'auraface-glintr100')",
    )
    .bind(person)
    .bind(consent)
    .bind(vector_literal(512, 0.1))
    .execute(&db.pool)
    .await
    .unwrap();

    let nearest: Uuid = sqlx::query_scalar(
        "SELECT person_id FROM face_embeddings
         WHERE model_version = 'auraface-glintr100'
         ORDER BY embedding <=> $1::vector LIMIT 1",
    )
    .bind(vector_literal(512, 0.2))
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(nearest, person);

    let wrong_dims = sqlx::query(
        "INSERT INTO face_embeddings (person_id, consent_record_id, embedding, model_version)
         VALUES ($1, $2, $3::vector, 'auraface-glintr100')",
    )
    .bind(person)
    .bind(consent)
    .bind(vector_literal(128, 0.1))
    .execute(&db.pool)
    .await;
    assert_eq!(
        sql_state(&wrong_dims).as_deref(),
        Some(DATA_EXCEPTION),
        "128-d embedding must be rejected"
    );

    let missing_model_version = sqlx::query(
        "INSERT INTO face_embeddings (person_id, consent_record_id, embedding, model_version)
         VALUES ($1, $2, $3::vector, ' ')",
    )
    .bind(person)
    .bind(consent)
    .bind(vector_literal(512, 0.1))
    .execute(&db.pool)
    .await;
    assert_eq!(
        sql_state(&missing_model_version).as_deref(),
        Some(CHECK_VIOLATION),
        "blank model_version must be rejected"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_face_embedding_requires_consent_record_of_same_person() {
    let db = TestDb::migrated().await;
    let owner = insert_person(&db.pool, "visitor").await;
    let other = insert_person(&db.pool, "visitor").await;
    let other_consent = insert_adult_consent(&db.pool, other).await;

    let result = sqlx::query(
        "INSERT INTO face_embeddings (person_id, consent_record_id, embedding, model_version)
         VALUES ($1, $2, $3::vector, 'auraface-glintr100')",
    )
    .bind(owner)
    .bind(other_consent)
    .bind(vector_literal(512, 0.1))
    .execute(&db.pool)
    .await;
    assert_eq!(
        sql_state(&result).as_deref(),
        Some(FOREIGN_KEY_VIOLATION),
        "embedding must not borrow another Person's consent"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_minor_consent_requires_guardian_consent() {
    let db = TestDb::migrated().await;
    let person = insert_person(&db.pool, "student").await;

    let without_guardian =
        sqlx::query("INSERT INTO consent_records (person_id, is_minor) VALUES ($1, TRUE)")
            .bind(person)
            .execute(&db.pool)
            .await;
    assert_eq!(
        sql_state(&without_guardian).as_deref(),
        Some(CHECK_VIOLATION)
    );

    sqlx::query(
        "INSERT INTO consent_records (person_id, is_minor, guardian_name, guardian_consented_at)
         VALUES ($1, TRUE, 'Guardian Example', now())",
    )
    .bind(person)
    .execute(&db.pool)
    .await
    .unwrap();

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_004_scan_events_have_no_image_or_person_columns() {
    let db = TestDb::migrated().await;

    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT column_name::text, data_type::text FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name = 'scan_events'
         ORDER BY ordinal_position",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    let names: Vec<&str> = columns.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "id",
            "kiosk_id",
            "event_type",
            "occurred_at",
            "anti_spoof_score",
            "similarity_score",
            "model_version",
        ]
    );
    for (name, data_type) in &columns {
        assert_ne!(data_type, "bytea", "{name} would hold binary image data");
        for banned in ["image", "snapshot", "frame", "photo", "person"] {
            assert!(
                !name.contains(banned),
                "{name} is not allowed on scan_events"
            );
        }
    }

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_audit_log_requires_reason_and_operator_actor() {
    let db = TestDb::migrated().await;
    let operator = insert_operator(&db.pool, "audit-guard").await;

    let insert = |actor_type: &'static str, actor: Option<Uuid>, reason: &'static str| {
        sqlx::query(
            "INSERT INTO audit_log (actor_operator_id, actor_type, action, entity_type, entity_id,
                                    reason, before_state, after_state)
             VALUES ($1, $2, 'settings.update', 'institution_profile', '1', $3,
                     '{\"scan_cooldown_seconds\": 60}', '{\"scan_cooldown_seconds\": 90}')",
        )
        .bind(actor)
        .bind(actor_type)
        .bind(reason)
        .execute(&db.pool)
    };

    let blank_reason = insert("operator", Some(operator), "   ").await;
    assert_eq!(sql_state(&blank_reason).as_deref(), Some(CHECK_VIOLATION));
    let missing_actor = insert("operator", None, "Shift change").await;
    assert_eq!(sql_state(&missing_actor).as_deref(), Some(CHECK_VIOLATION));
    insert("operator", Some(operator), "Shift change")
        .await
        .unwrap();
    insert("system", None, "Day-boundary sweep").await.unwrap();

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_001_operator_usernames_are_unique_case_insensitively_with_lockout_defaults() {
    let db = TestDb::migrated().await;
    let id = insert_operator(&db.pool, "Guard.One").await;
    let duplicate = sqlx::query(
        "INSERT INTO operators (username, display_name, role_preset, password_hash)
         VALUES ('guard.one', 'Duplicate', 'guard', '$argon2id$placeholder')",
    )
    .execute(&db.pool)
    .await;
    assert_eq!(sql_state(&duplicate).as_deref(), Some(UNIQUE_VIOLATION));

    let (attempts, tier, locked, active, pin): (i32, i16, Option<String>, bool, Option<String>) =
        sqlx::query_as(
            "SELECT failed_login_attempts, lockout_tier, locked_until::text, is_active, pin_hash
             FROM operators WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        (attempts, tier, locked, active, pin),
        (0, 0, None, true, None)
    );

    let bad_role = sqlx::query(
        "INSERT INTO operators (username, display_name, role_preset, password_hash)
         VALUES ('root', 'Root', 'superuser', '$argon2id$placeholder')",
    )
    .execute(&db.pool)
    .await;
    assert_eq!(
        sql_state(&bad_role).as_deref(),
        Some(CHECK_VIOLATION),
        "role_preset is limited to admin, registrar, guard"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn fr_001_one_live_session_per_kiosk() {
    let db = TestDb::migrated().await;
    let operator = insert_operator(&db.pool, "kiosk-guard").await;
    let kiosk = insert_kiosk(&db.pool, "Front Gate").await;

    let open_session = |token: u8| {
        sqlx::query(
            "INSERT INTO sessions (token_hash, operator_id, session_kind, kiosk_id,
                                   idle_expires_at, absolute_expires_at)
             VALUES ($1, $2, 'kiosk', $3, now() + interval '16 hours', now() + interval '16 hours')",
        )
        .bind(vec![token; 32])
        .bind(operator)
        .bind(kiosk)
        .execute(&db.pool)
    };

    open_session(1).await.unwrap();
    let second = open_session(2).await;
    assert_eq!(
        sql_state(&second).as_deref(),
        Some(UNIQUE_VIOLATION),
        "takeover must revoke the prior session first"
    );
    sqlx::query("UPDATE sessions SET revoked_at = now() WHERE kiosk_id = $1")
        .bind(kiosk)
        .execute(&db.pool)
        .await
        .unwrap();
    open_session(2).await.unwrap();

    db.cleanup().await;
}

#[tokio::test]
async fn fr_007_one_open_attendance_record_per_person() {
    let db = TestDb::migrated().await;
    let person = insert_person(&db.pool, "personnel").await;

    let open = || {
        sqlx::query(
            "INSERT INTO attendance_records (person_id, attendance_date, time_in, check_in_method)
             VALUES ($1, current_date, now(), 'face')",
        )
        .bind(person)
        .execute(&db.pool)
    };

    open().await.unwrap();
    let second_open = open().await;
    assert_eq!(sql_state(&second_open).as_deref(), Some(UNIQUE_VIOLATION));

    // A missed checkout keeps time_out NULL and frees the Person to open again.
    sqlx::query("UPDATE attendance_records SET status = 'missed_checkout' WHERE person_id = $1")
        .bind(person)
        .execute(&db.pool)
        .await
        .unwrap();
    open().await.unwrap();

    let closed_without_time_out =
        sqlx::query("UPDATE attendance_records SET status = 'closed' WHERE status = 'open'")
            .execute(&db.pool)
            .await;
    assert_eq!(
        sql_state(&closed_without_time_out).as_deref(),
        Some(CHECK_VIOLATION)
    );

    db.cleanup().await;
}

#[tokio::test]
async fn fr_012_contact_info_is_text() {
    let db = TestDb::migrated().await;
    assert_eq!(
        column_type(&db.pool, "people", "contact_info").await,
        "text"
    );

    let stored: String = sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, family_name, contact_info)
         VALUES ('visitor', 'Walk', 'In', '09171234567') RETURNING contact_info",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(stored, "09171234567");

    db.cleanup().await;
}

#[tokio::test]
async fn fr_002_institution_profile_is_a_seeded_singleton_with_defaults() {
    let db = TestDb::migrated().await;

    let (rollover, cooldown, undo, photo): (String, i32, i32, bool) = sqlx::query_as(
        "SELECT day_rollover_time::text, scan_cooldown_seconds, undo_window_seconds,
                kiosk_photo_display
         FROM institution_profile WHERE id = 1",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        (rollover.as_str(), cooldown, undo, photo),
        ("04:00:00", 60, 30, true)
    );

    let second_row = sqlx::query("INSERT INTO institution_profile (id) VALUES (2)")
        .execute(&db.pool)
        .await;
    assert_eq!(sql_state(&second_row).as_deref(), Some(CHECK_VIOLATION));

    db.cleanup().await;
}
