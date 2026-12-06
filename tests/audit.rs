//! `Audit Log` service and append-only guard tests against a real
//! PostgreSQL + `pgvector` server (NFR-005).

mod common;

use common::TestDb;
use facerecog::audit::{
    self, APP_DB_ROLE, AuditActor, AuditEntry, AuditError, AuditField, SQLSTATE_APPEND_ONLY,
    SQLSTATE_INSUFFICIENT_PRIVILEGE,
};
use serde_json::json;
use sqlx::{AssertSqlSafe, PgPool, Postgres, Transaction};
use uuid::Uuid;

/// SQLSTATE of a failed statement, or `None` when it succeeded.
fn sql_state<T>(result: &Result<T, sqlx::Error>) -> Option<String> {
    match result {
        Ok(_) => None,
        Err(sqlx::Error::Database(err)) => err.code().map(|code| code.into_owned()),
        Err(other) => panic!("expected a database error, got {other}"),
    }
}

async fn insert_operator(pool: &PgPool, username: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO operators (username, display_name, role_preset, password_hash)
         VALUES ($1, 'Test Operator', 'admin', '$argon2id$placeholder') RETURNING id",
    )
    .bind(username)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn audit_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Commits one `Audit Log` entry and returns its id.
async fn seed_entry(pool: &PgPool) -> i64 {
    let mut tx = pool.begin().await.unwrap();
    let record = audit::append(
        &mut tx,
        &AuditEntry::new(AuditActor::System, "seed.created", "seed", "Seed row").entity_id("1"),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    record.id
}

/// Begins a transaction that runs as the application role.
async fn begin_as_app_role(pool: &PgPool) -> Transaction<'static, Postgres> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!("SET LOCAL ROLE {APP_DB_ROLE}")))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

const MUTATIONS: [&str; 4] = [
    "UPDATE audit_log SET reason = 'tampered'",
    "UPDATE audit_log SET reason = 'tampered' WHERE id = -1",
    "DELETE FROM audit_log",
    "TRUNCATE audit_log",
];

#[tokio::test]
async fn nfr_005_append_writes_operator_entry_inside_caller_transaction() {
    let db = TestDb::migrated().await;
    let operator_id = insert_operator(&db.pool, "audit-admin").await;
    let kiosk_id = Uuid::new_v4().to_string();

    let mut tx = db.pool.begin().await.unwrap();
    let tx_now: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let entry = AuditEntry::new(
        AuditActor::Operator(operator_id),
        "kiosk.settings_changed",
        "kiosk",
        "  Moved to the north gate  ",
    )
    .entity_id(kiosk_id.clone())
    .before(json!({ "name": "Gate A" }))
    .after(json!({ "name": "North Gate" }));
    let record = audit::append(&mut tx, &entry).await.unwrap();

    assert_eq!(record.actor, AuditActor::Operator(operator_id));
    assert_eq!(record.action, "kiosk.settings_changed");
    assert_eq!(record.entity_type, "kiosk");
    assert_eq!(record.entity_id.as_deref(), Some(kiosk_id.as_str()));
    assert_eq!(record.reason, "Moved to the north gate");
    assert_eq!(record.before_state, Some(json!({ "name": "Gate A" })));
    assert_eq!(record.after_state, Some(json!({ "name": "North Gate" })));
    assert_eq!(
        record.occurred_at, tx_now,
        "stamped with the caller's UTC transaction time"
    );

    // Staged, not yet visible to other connections.
    assert_eq!(audit_count(&db.pool).await, 0);
    tx.commit().await.unwrap();

    let stored: (String, Option<Uuid>, String, serde_json::Value) = sqlx::query_as(
        "SELECT actor_type, actor_operator_id, reason, after_state FROM audit_log WHERE id = $1",
    )
    .bind(record.id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        stored,
        (
            "operator".to_owned(),
            Some(operator_id),
            "Moved to the north gate".to_owned(),
            json!({ "name": "North Gate" }),
        )
    );

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_append_writes_system_and_cli_actors_without_operator() {
    let db = TestDb::migrated().await;

    let mut tx = db.pool.begin().await.unwrap();
    let system = audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::System,
            "attendance.day_boundary_sweep",
            "attendance_day",
            "Scheduled day-boundary sweep",
        ),
    )
    .await
    .unwrap();
    let cli = audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Cli,
            "operator.bootstrap_admin",
            "operator",
            "First admin created from the command line",
        )
        .entity_id("00000000-0000-0000-0000-000000000001")
        .after(json!({ "role_preset": "admin" })),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(system.actor, AuditActor::System);
    assert_eq!(system.entity_id, None);
    assert_eq!(system.before_state, None);
    assert_eq!(system.after_state, None);
    assert_eq!(cli.actor, AuditActor::Cli);
    assert!(cli.id > system.id);

    let stored: Vec<(String, Option<Uuid>)> =
        sqlx::query_as("SELECT actor_type, actor_operator_id FROM audit_log ORDER BY id")
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        stored,
        vec![("system".to_owned(), None), ("cli".to_owned(), None)]
    );

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_append_rejects_blank_fields_before_running_sql() {
    let db = TestDb::migrated().await;
    // An Operator id that does not exist: if SQL ran, the foreign key would fail
    // and abort the transaction instead of returning a blank-field error.
    let missing_operator = AuditActor::Operator(Uuid::new_v4());
    let valid = AuditEntry::new(missing_operator, "kiosk.locked", "kiosk", "Shift ended");

    let cases = [
        (
            AuditEntry {
                reason: String::new(),
                ..valid.clone()
            },
            AuditField::Reason,
        ),
        (
            AuditEntry {
                reason: " \t\n ".into(),
                ..valid.clone()
            },
            AuditField::Reason,
        ),
        (
            AuditEntry {
                action: "  ".into(),
                ..valid.clone()
            },
            AuditField::Action,
        ),
        (
            AuditEntry {
                entity_type: String::new(),
                ..valid.clone()
            },
            AuditField::EntityType,
        ),
        (valid.clone().entity_id("   "), AuditField::EntityId),
    ];

    let mut tx = db.pool.begin().await.unwrap();
    for (entry, field) in cases {
        let err = audit::append(&mut tx, &entry).await.unwrap_err();
        assert!(
            matches!(err, AuditError::BlankField(f) if f == field),
            "expected blank {field}, got {err:?}"
        );
    }
    // The transaction is still healthy, so no statement failed inside it.
    let one: i32 = sqlx::query_scalar("SELECT 1")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(one, 1);
    tx.commit().await.unwrap();
    assert_eq!(audit_count(&db.pool).await, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_rollback_removes_staged_audit_entries() {
    let db = TestDb::migrated().await;
    let entry = AuditEntry::new(AuditActor::System, "kiosk.locked", "kiosk", "Rolled back");

    let mut tx = db.pool.begin().await.unwrap();
    audit::append(&mut tx, &entry).await.unwrap();
    audit::append(&mut tx, &entry).await.unwrap();
    let staged: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(staged, 2);
    tx.rollback().await.unwrap();
    assert_eq!(audit_count(&db.pool).await, 0);

    // Dropping the transaction without committing also rolls back.
    {
        let mut tx = db.pool.begin().await.unwrap();
        audit::append(&mut tx, &entry).await.unwrap();
    }
    assert_eq!(audit_count(&db.pool).await, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_app_role_permissions_reject_update_delete_and_truncate() {
    let db = TestDb::migrated().await;
    let id = seed_entry(&db.pool).await;

    let is_superuser: bool = sqlx::query_scalar("SELECT rolsuper FROM pg_roles WHERE rolname = $1")
        .bind(APP_DB_ROLE)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(
        !is_superuser,
        "the application role must not be a superuser"
    );

    for sql in MUTATIONS {
        let mut tx = begin_as_app_role(&db.pool).await;
        let result = sqlx::query(sql).execute(&mut *tx).await;
        assert_eq!(
            sql_state(&result).as_deref(),
            Some(SQLSTATE_INSUFFICIENT_PRIVILEGE),
            "{sql} as {APP_DB_ROLE}"
        );
        tx.rollback().await.unwrap();
    }

    // PUBLIC holds no privileges on audit_log either.
    let public_grants: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.role_table_grants
         WHERE table_name = 'audit_log' AND grantee = 'PUBLIC'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(public_grants, 0);

    let reason: String = sqlx::query_scalar("SELECT reason FROM audit_log WHERE id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(reason, "Seed row");

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_app_role_can_append_and_read_audit_entries() {
    let db = TestDb::migrated().await;
    let operator_id = insert_operator(&db.pool, "audit-guard").await;

    let mut tx = begin_as_app_role(&db.pool).await;
    let record = audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Operator(operator_id),
            "attendance.manual_check_in",
            "attendance_record",
            "Face scan unavailable",
        )
        .entity_id("42"),
    )
    .await
    .unwrap();
    let current_user: String = sqlx::query_scalar("SELECT current_user::text")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(current_user, APP_DB_ROLE);
    tx.commit().await.unwrap();

    assert_eq!(record.actor, AuditActor::Operator(operator_id));
    assert_eq!(audit_count(&db.pool).await, 1);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_app_role_keeps_full_access_to_domain_tables() {
    let db = TestDb::migrated().await;

    let mut tx = begin_as_app_role(&db.pool).await;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO operators (username, display_name, role_preset, password_hash)
         VALUES ('app-role-check', 'App Role', 'guard', '$argon2id$placeholder')
         RETURNING id",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE operators SET display_name = 'Renamed' WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("DELETE FROM operators WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();

    let missing: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = 'public' AND c.relkind = 'r'
           AND c.relname NOT IN ('audit_log', '_sqlx_migrations')
           AND NOT has_table_privilege($1, c.oid, 'SELECT, INSERT, UPDATE, DELETE')
         ORDER BY 1",
    )
    .bind(APP_DB_ROLE)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert!(
        missing.is_empty(),
        "{APP_DB_ROLE} lacks privileges on {missing:?}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_triggers_reject_update_delete_and_truncate_by_table_owner() {
    let db = TestDb::migrated().await;
    let id = seed_entry(&db.pool).await;

    for sql in MUTATIONS {
        let result = sqlx::query(sql).execute(&db.pool).await;
        assert_eq!(
            sql_state(&result).as_deref(),
            Some(SQLSTATE_APPEND_ONLY),
            "{sql} as the table owner"
        );
    }

    let (count, reason): (i64, String) =
        sqlx::query_as("SELECT count(*), max(reason) FROM audit_log WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!((count, reason.as_str()), (1, "Seed row"));

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_audit_migration_is_idempotent_across_parallel_databases() {
    let (a, b, c, d) = tokio::join!(
        TestDb::migrated(),
        TestDb::migrated(),
        TestDb::migrated(),
        TestDb::migrated()
    );

    let (roles, can_login): (i64, bool) =
        sqlx::query_as("SELECT count(*), bool_or(rolcanlogin) FROM pg_roles WHERE rolname = $1")
            .bind(APP_DB_ROLE)
            .fetch_one(&a.pool)
            .await
            .unwrap();
    assert_eq!((roles, can_login), (1, false));

    // Every embedded migration, including the audit guard (0002), applied
    // once and succeeded in each database.
    let expected: Vec<(i64, bool)> = facerecog::db::MIGRATOR
        .iter()
        .map(|m| (m.version, true))
        .collect();
    assert!(expected.starts_with(&[(1, true), (2, true)]));
    for db in [a, b, c, d] {
        let applied: Vec<(i64, bool)> =
            sqlx::query_as("SELECT version, success FROM _sqlx_migrations ORDER BY version")
                .fetch_all(&db.pool)
                .await
                .unwrap();
        assert_eq!(applied, expected);
        db.cleanup().await;
    }
}
