//! Daily retention purge tests for opt-in `Visitor` biometrics and `Scan
//! Events` against a real PostgreSQL + `pgvector` server and real photo files
//! (NFR-005, NFR-006).

mod common;

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use common::{TestDb, vector_literal};
use facerecog::realtime::RealtimeBus;
use facerecog::scheduler::purge_visitor_biometrics::Purged;
use facerecog::scheduler::runner::lock_run;
use facerecog::scheduler::{
    PurgeScanEvents, PurgeVisitorBiometrics, RunTrigger, Scheduler, for_server, purge_scan_events,
    purge_visitor_biometrics,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tempfile::TempDir;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(10);
/// Long enough for an unblocked purge to finish on a test database.
const BLOCKED_FOR: Duration = Duration::from_millis(400);

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 3, 10, 20, 0, 0).unwrap()
}

fn days_ago(days: i64) -> DateTime<Utc> {
    now() - TimeDelta::days(days)
}

struct Fixture {
    db: TestDb,
    media: TempDir,
    kiosk_id: Uuid,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::migrated().await;
        let kiosk_id =
            sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ('Gate A') RETURNING id")
                .fetch_one(&db.pool)
                .await
                .unwrap();
        let media = tempfile::tempdir().unwrap();
        std::fs::create_dir(media.path().join("photos")).unwrap();
        Self {
            db,
            media,
            kiosk_id,
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    /// A `Person` with one embedding enrolled at `enrolled_at`. Returns their
    /// id and the relative path of their photo, which exists on disk.
    async fn enrolled(&self, person_type: &str, enrolled_at: DateTime<Utc>) -> (Uuid, String) {
        let photo = format!("photos/{}.jpg", Uuid::new_v4());
        std::fs::write(self.file(&photo), b"photo").unwrap();
        let person_id = sqlx::query_scalar(
            "INSERT INTO people (person_type, given_name, family_name, contact_info,
                                 enrollment_photo_path, created_at)
             VALUES ($1, 'Ana', 'Santos', 'user@example.com', $2, $3) RETURNING id",
        )
        .bind(person_type)
        .bind(&photo)
        .bind(enrolled_at)
        .fetch_one(self.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO consent_records (person_id, is_minor, granted_at) VALUES ($1, false, $2)",
        )
        .bind(person_id)
        .bind(enrolled_at)
        .execute(self.pool())
        .await
        .unwrap();
        self.embed(person_id, Some(&photo), enrolled_at).await;
        (person_id, photo)
    }

    async fn visitor(&self, enrolled_at: DateTime<Utc>) -> (Uuid, String) {
        self.enrolled("visitor", enrolled_at).await
    }

    async fn embed(&self, person_id: Uuid, photo: Option<&str>, created_at: DateTime<Utc>) {
        sqlx::query(
            "INSERT INTO face_embeddings (person_id, consent_record_id, embedding,
                                          model_version, source_photo_path, created_at)
             SELECT $1, id, $2::vector, 'test', $3, $4 FROM consent_records WHERE person_id = $1",
        )
        .bind(person_id)
        .bind(vector_literal(512, 0.5))
        .bind(photo)
        .bind(created_at)
        .execute(self.pool())
        .await
        .unwrap();
    }

    async fn visit(
        &self,
        person_id: Uuid,
        time_in: DateTime<Utc>,
        time_out: Option<DateTime<Utc>>,
        status: &str,
    ) {
        sqlx::query(VISIT_SQL)
            .bind(person_id)
            .bind(time_in)
            .bind(time_out)
            .bind(status)
            .execute(self.pool())
            .await
            .unwrap();
    }

    async fn scan_event(&self, occurred_at: DateTime<Utc>) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO scan_events (kiosk_id, event_type, occurred_at)
             VALUES ($1, 'unknown_face', $2) RETURNING id",
        )
        .bind(self.kiosk_id)
        .bind(occurred_at)
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    async fn old_audit_entry(&self, occurred_at: DateTime<Utc>) {
        sqlx::query(
            "INSERT INTO audit_log (occurred_at, actor_type, action, entity_type, reason)
             VALUES ($1, 'cli', 'test.old', 'person', 'Old entry')",
        )
        .bind(occurred_at)
        .execute(self.pool())
        .await
        .unwrap();
    }

    async fn set_retention(&self, visitor_days: i32, scan_event_days: i32) {
        sqlx::query(
            "UPDATE institution_profile SET visitor_biometric_retention_days = $1,
                    scan_event_retention_days = $2 WHERE id = 1",
        )
        .bind(visitor_days)
        .bind(scan_event_days)
        .execute(self.pool())
        .await
        .unwrap();
    }

    async fn set_photo_path(&self, person_id: Uuid, path: &str) {
        sqlx::query("UPDATE people SET enrollment_photo_path = $2 WHERE id = $1")
            .bind(person_id)
            .bind(path)
            .execute(self.pool())
            .await
            .unwrap();
    }

    async fn purge_visitors(&self) -> Purged {
        purge_visitor_biometrics::purge(
            self.pool(),
            self.media.path(),
            now(),
            RunTrigger::DayBoundary,
        )
        .await
        .unwrap()
    }

    async fn purge_scan_events(&self) -> u64 {
        purge_scan_events::purge(self.pool(), now(), RunTrigger::DayBoundary)
            .await
            .unwrap()
    }

    fn file(&self, path: &str) -> PathBuf {
        self.media.path().join(path)
    }

    async fn photo_path(&self, person_id: Uuid) -> Option<String> {
        sqlx::query_scalar("SELECT enrollment_photo_path FROM people WHERE id = $1")
            .bind(person_id)
            .fetch_one(self.pool())
            .await
            .unwrap()
    }

    async fn embeddings(&self, person_id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM face_embeddings WHERE person_id = $1")
            .bind(person_id)
            .fetch_one(self.pool())
            .await
            .unwrap()
    }

    async fn assert_purged(&self, (person_id, photo): &(Uuid, String)) {
        assert_eq!(self.embeddings(*person_id).await, 0);
        assert_eq!(self.photo_path(*person_id).await, None);
        assert!(!self.file(photo).exists());
    }

    async fn assert_kept(&self, (person_id, photo): &(Uuid, String)) {
        assert_eq!(self.embeddings(*person_id).await, 1);
        assert_eq!(self.photo_path(*person_id).await.as_ref(), Some(photo));
        assert!(self.file(photo).exists());
    }

    /// Every row of `table` as JSON, ordered by id.
    async fn dump(&self, table: &'static str) -> Vec<Value> {
        let sql = match table {
            "people" => "SELECT to_jsonb(t) FROM people t ORDER BY id",
            "consent_records" => "SELECT to_jsonb(t) FROM consent_records t ORDER BY id",
            "attendance_records" => "SELECT to_jsonb(t) FROM attendance_records t ORDER BY id",
            "audit_log" => "SELECT to_jsonb(t) FROM audit_log t ORDER BY id",
            _ => panic!("no dump for {table}"),
        };
        sqlx::query_scalar(sql)
            .fetch_all(self.pool())
            .await
            .unwrap()
    }
}

const VISIT_SQL: &str = "INSERT INTO attendance_records
         (person_id, attendance_date, time_in, time_out, status, check_in_method,
          check_out_method)
     VALUES ($1, ($2 AT TIME ZONE 'Asia/Manila')::date, $2, $3, $4, 'manual',
             CASE WHEN $3 IS NOT NULL THEN 'manual' END)";

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Summary {
    actor_type: String,
    actor_operator_id: Option<Uuid>,
    entity_type: String,
    entity_id: Option<String>,
    reason: String,
    before_state: Option<Value>,
    after_state: Option<Value>,
}

/// A complete expected summary, so any added field fails the test.
fn summary(entity_type: &str, trigger: RunTrigger, after: Value) -> Summary {
    Summary {
        actor_type: "system".to_owned(),
        actor_operator_id: None,
        entity_type: entity_type.to_owned(),
        entity_id: None,
        reason: trigger.audit_reason().to_owned(),
        before_state: None,
        after_state: Some(after),
    }
}

fn visitor_summary(trigger: RunTrigger, embeddings: u64, photos: u64) -> Summary {
    let after = json!({ "embeddings_deleted": embeddings, "photos_deleted": photos });
    summary("face_embedding", trigger, after)
}

fn scan_event_summary(trigger: RunTrigger, deleted: u64) -> Summary {
    let after = json!({ "scan_events_deleted": deleted });
    summary("scan_event", trigger, after)
}

/// Every summary with `action` in the `Audit Log`, oldest first.
async fn summaries(pool: &PgPool, action: &str) -> Vec<Summary> {
    sqlx::query_as(
        "SELECT actor_type, actor_operator_id, entity_type, entity_id, reason,
                before_state, after_state
         FROM audit_log WHERE action = $1 ORDER BY id",
    )
    .bind(action)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn nfr_006_visited_visitor_biometrics_expire_from_the_last_visit() {
    let f = Fixture::new().await;
    let expired = f.visitor(days_ago(60)).await;
    f.visit(expired.0, days_ago(60), Some(days_ago(60)), "closed")
        .await;
    f.visit(expired.0, days_ago(31), None, "missed_checkout")
        .await;
    f.embed(expired.0, None, days_ago(60)).await;
    let returning = f.visitor(days_ago(60)).await;
    f.visit(returning.0, days_ago(29), Some(days_ago(29)), "closed")
        .await;
    // Came in before the cutoff and left after it.
    let left_later = f.visitor(days_ago(60)).await;
    let cutoff = days_ago(30);
    let hour = TimeDelta::hours(1);
    f.visit(left_later.0, cutoff - hour, Some(cutoff + hour), "closed")
        .await;
    // A voided check-in is not a visit.
    let undone = f.visitor(days_ago(60)).await;
    f.visit(undone.0, days_ago(5), None, "voided").await;
    let mut people = f.dump("people").await;
    let consents = f.dump("consent_records").await;
    let attendance = f.dump("attendance_records").await;

    let purged = f.purge_visitors().await;

    assert_eq!(
        purged,
        Purged {
            embeddings: 3,
            photos: 2
        }
    );
    f.assert_purged(&expired).await;
    f.assert_purged(&undone).await;
    f.assert_kept(&returning).await;
    f.assert_kept(&left_later).await;
    // The profile loses only its photo path, and the history nothing.
    let after = f.dump("people").await;
    for (old, new) in people.iter_mut().zip(&after) {
        if old["id"] == json!(expired.0) || old["id"] == json!(undone.0) {
            old["enrollment_photo_path"] = Value::Null;
            old["updated_at"] = new["updated_at"].clone();
        }
    }
    assert_eq!(after, people);
    assert_eq!(f.dump("consent_records").await, consents);
    assert_eq!(f.dump("attendance_records").await, attendance);

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_unvisited_visitor_biometrics_expire_from_the_enrollment() {
    let f = Fixture::new().await;
    let expired = f.visitor(days_ago(31)).await;
    let at_the_limit = f.visitor(days_ago(30)).await;
    let recent = f.visitor(days_ago(30) + TimeDelta::seconds(1)).await;
    // Enrolled again after an old visit.
    let reenrolled = f.visitor(days_ago(2)).await;
    f.visit(reenrolled.0, days_ago(90), Some(days_ago(90)), "closed")
        .await;

    f.purge_visitors().await;

    f.assert_purged(&expired).await;
    f.assert_purged(&at_the_limit).await;
    f.assert_kept(&recent).await;
    f.assert_kept(&reenrolled).await;

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_purge_never_touches_students_or_personnel() {
    let f = Fixture::new().await;
    let student = f.enrolled("student", days_ago(400)).await;
    let personnel = f.enrolled("personnel", days_ago(400)).await;
    f.visit(student.0, days_ago(300), Some(days_ago(300)), "closed")
        .await;
    let people = f.dump("people").await;

    assert_eq!(f.purge_visitors().await, Purged::default());

    f.assert_kept(&student).await;
    f.assert_kept(&personnel).await;
    assert_eq!(f.dump("people").await, people);

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_missing_photo_file_does_not_stop_the_purge() {
    let f = Fixture::new().await;
    let missing = f.visitor(days_ago(31)).await;
    std::fs::remove_file(f.file(&missing.1)).unwrap();
    let missing_folder = f.visitor(days_ago(31)).await;
    f.set_photo_path(missing_folder.0, "gone/photo.jpg").await;
    let present = f.visitor(days_ago(31)).await;

    // The missing folder's Visitor still has the embedding's own photo.
    let purged = f.purge_visitors().await;

    assert_eq!(
        purged,
        Purged {
            embeddings: 3,
            photos: 2
        }
    );
    for visitor in [&missing, &missing_folder, &present] {
        f.assert_purged(visitor).await;
    }

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_photo_left_without_embeddings_is_purged_from_the_consent_date() {
    let f = Fixture::new().await;
    let expired = f.visitor(days_ago(31)).await;
    let recent = f.visitor(days_ago(29)).await;
    // The profile itself is old. Only the consent is recent.
    sqlx::query("UPDATE people SET created_at = $1")
        .bind(days_ago(90))
        .execute(f.pool())
        .await
        .unwrap();
    sqlx::query("DELETE FROM face_embeddings")
        .execute(f.pool())
        .await
        .unwrap();

    assert_eq!(
        f.purge_visitors().await,
        Purged {
            embeddings: 0,
            photos: 1
        }
    );
    f.assert_purged(&expired).await;
    assert_eq!(f.photo_path(recent.0).await.as_ref(), Some(&recent.1));
    assert!(f.file(&recent.1).exists());

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_photo_paths_never_delete_files_outside_the_media_directory() {
    let f = Fixture::new().await;
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("keep.txt");
    std::fs::write(&secret, b"keep").unwrap();
    let up = format!(
        "../{}/keep.txt",
        outside.path().file_name().unwrap().to_str().unwrap()
    );
    assert!(f.file(&up).exists(), "the path really leads to the file");
    let mut unsafe_paths = vec![
        up.clone(),
        format!("photos/../{up}"),
        secret.to_str().unwrap().to_owned(),
        "photos".to_owned(),
        String::new(),
    ];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), f.file("link")).unwrap();
        unsafe_paths.push("link/keep.txt".to_owned());
    }

    let mut visitors = Vec::new();
    for path in &unsafe_paths {
        let visitor = f.visitor(days_ago(31)).await;
        f.set_photo_path(visitor.0, path).await;
        visitors.push(visitor);
    }
    let good = f.visitor(days_ago(31)).await;

    let purged = f.purge_visitors().await;

    assert!(secret.exists());
    assert!(f.file("photos").is_dir());
    // Everything else is still purged. The refused path stays on the profile.
    let count = u64::try_from(unsafe_paths.len()).unwrap() + 1;
    assert_eq!(
        purged,
        Purged {
            embeddings: count,
            photos: count
        }
    );
    f.assert_purged(&good).await;
    for ((person_id, photo), path) in visitors.iter().zip(&unsafe_paths) {
        assert_eq!(f.embeddings(*person_id).await, 0);
        assert_eq!(f.photo_path(*person_id).await.as_ref(), Some(path));
        assert!(!f.file(photo).exists());
    }

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_undeletable_photo_keeps_its_path_and_is_retried() {
    let f = Fixture::new().await;
    let visitor = f.visitor(days_ago(31)).await;
    f.embed(visitor.0, None, days_ago(31)).await;

    // The media volume is not mounted, so nothing proves the photo is gone.
    let unmounted = f.file("unmounted");
    let purged =
        purge_visitor_biometrics::purge(f.pool(), &unmounted, now(), RunTrigger::DayBoundary)
            .await
            .unwrap();
    assert_eq!(
        purged,
        Purged {
            embeddings: 1,
            photos: 0
        }
    );
    f.assert_kept(&visitor).await;

    assert_eq!(
        f.purge_visitors().await,
        Purged {
            embeddings: 1,
            photos: 1
        }
    );
    f.assert_purged(&visitor).await;

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_scan_events_expire_while_attendance_and_audit_log_of_the_same_age_stay() {
    let f = Fixture::new().await;
    for days in [400, 91, 90] {
        f.scan_event(days_ago(days)).await;
    }
    let kept = f
        .scan_event(days_ago(90) + TimeDelta::milliseconds(1))
        .await;
    let visitor = f.visitor(days_ago(400)).await;
    let student = f.enrolled("student", days_ago(400)).await;
    for days in [400, 91] {
        f.visit(visitor.0, days_ago(days), Some(days_ago(days)), "closed")
            .await;
        f.visit(student.0, days_ago(days), None, "missed_checkout")
            .await;
        f.old_audit_entry(days_ago(days)).await;
    }
    let attendance = f.dump("attendance_records").await;
    let audit_log = f.dump("audit_log").await;

    assert_eq!(f.purge_scan_events().await, 3);
    f.purge_visitors().await;

    let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM scan_events")
        .fetch_all(f.pool())
        .await
        .unwrap();
    assert_eq!(left, [kept]);
    assert_eq!(f.dump("attendance_records").await, attendance);
    // Only the two run summaries were added.
    let audit_after = f.dump("audit_log").await;
    assert_eq!(audit_after[..2], audit_log[..]);
    assert_eq!(audit_after.len(), 4);

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_purges_follow_the_admin_retention_windows() {
    let f = Fixture::new().await;
    let visitor = f.visitor(days_ago(60)).await;
    f.visit(visitor.0, days_ago(31), Some(days_ago(31)), "closed")
        .await;
    f.scan_event(days_ago(91)).await;

    f.set_retention(90, 365).await;
    assert_eq!(f.purge_visitors().await, Purged::default());
    assert_eq!(f.purge_scan_events().await, 0);
    f.assert_kept(&visitor).await;

    f.set_retention(7, 30).await;
    let week_old = f.visitor(days_ago(8)).await;
    let this_week = f.visitor(days_ago(6)).await;
    f.scan_event(days_ago(31)).await;
    f.scan_event(days_ago(29)).await;
    f.purge_visitors().await;
    assert_eq!(f.purge_scan_events().await, 2);
    f.assert_purged(&visitor).await;
    f.assert_purged(&week_old).await;
    f.assert_kept(&this_week).await;

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_nfr_006_repeat_purges_change_nothing_and_summaries_hold_only_counts() {
    let f = Fixture::new().await;
    f.visitor(days_ago(31)).await;
    f.visitor(days_ago(45)).await;
    f.scan_event(days_ago(91)).await;

    f.purge_visitors().await;
    f.purge_scan_events().await;
    let people = f.dump("people").await;
    for _ in 0..2 {
        assert_eq!(f.purge_visitors().await, Purged::default());
        assert_eq!(f.purge_scan_events().await, 0);
    }

    // Equal updated_at values prove the profiles were not written again.
    assert_eq!(f.dump("people").await, people);
    let trigger = RunTrigger::DayBoundary;
    assert_eq!(
        summaries(f.pool(), purge_visitor_biometrics::AUDIT_ACTION).await,
        [2, 0, 0].map(|count| visitor_summary(trigger, count, count))
    );
    assert_eq!(
        summaries(f.pool(), purge_scan_events::AUDIT_ACTION).await,
        [1, 0, 0].map(|count| scan_event_summary(trigger, count))
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_nfr_006_failed_summary_rolls_back_and_the_next_run_completes() {
    let f = Fixture::new().await;
    let visitor = f.visitor(days_ago(31)).await;
    f.scan_event(days_ago(91)).await;
    sqlx::raw_sql("ALTER TABLE audit_log ADD CONSTRAINT refuse_all CHECK (false) NOT VALID")
        .execute(f.pool())
        .await
        .unwrap();

    let trigger = RunTrigger::Startup;
    purge_visitor_biometrics::purge(f.pool(), f.media.path(), now(), trigger)
        .await
        .unwrap_err();
    purge_scan_events::purge(f.pool(), now(), trigger)
        .await
        .unwrap_err();
    assert_eq!(f.embeddings(visitor.0).await, 1);
    assert_eq!(f.photo_path(visitor.0).await.as_ref(), Some(&visitor.1));

    sqlx::raw_sql("ALTER TABLE audit_log DROP CONSTRAINT refuse_all")
        .execute(f.pool())
        .await
        .unwrap();
    assert_eq!(f.purge_visitors().await.embeddings, 1);
    assert_eq!(f.purge_scan_events().await, 1);
    f.assert_purged(&visitor).await;

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_each_purge_waits_for_its_own_advisory_lock_only() {
    let f = Fixture::new().await;
    f.visitor(days_ago(31)).await;
    f.scan_event(days_ago(91)).await;
    let blocked = |result: Result<_, tokio::time::error::Elapsed>| result.is_err();

    let mut other_run = f.pool().begin().await.unwrap();
    lock_run(&mut other_run, purge_visitor_biometrics::PURGE_LOCK_KEY)
        .await
        .unwrap();
    let waiting = tokio::time::timeout(BLOCKED_FOR, f.purge_visitors()).await;
    assert!(blocked(waiting.map(|_| ())));
    let free = tokio::time::timeout(WAIT, f.purge_scan_events()).await;
    assert_eq!(free.unwrap(), 1);
    other_run.rollback().await.unwrap();

    let mut other_run = f.pool().begin().await.unwrap();
    lock_run(&mut other_run, purge_scan_events::PURGE_LOCK_KEY)
        .await
        .unwrap();
    let waiting = tokio::time::timeout(BLOCKED_FOR, f.purge_scan_events()).await;
    assert!(blocked(waiting.map(|_| ())));
    let free = tokio::time::timeout(WAIT, f.purge_visitors()).await;
    assert_eq!(free.unwrap().embeddings, 1);
    other_run.rollback().await.unwrap();

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_visitor_checking_in_during_the_purge_keeps_their_biometrics() {
    let f = Fixture::new().await;
    let returning = f.visitor(days_ago(60)).await;
    let expired = f.visitor(days_ago(60)).await;

    // The check-in is written but not committed when the purge starts.
    let mut check_in = f.pool().begin().await.unwrap();
    sqlx::query(VISIT_SQL)
        .bind(returning.0)
        .bind(now())
        .bind(None::<DateTime<Utc>>)
        .bind("open")
        .execute(&mut *check_in)
        .await
        .unwrap();
    let (pool, media) = (f.pool().clone(), f.media.path().to_owned());
    let mut purging = tokio::spawn(async move {
        purge_visitor_biometrics::purge(&pool, &media, now(), RunTrigger::DayBoundary)
            .await
            .unwrap()
    });
    assert!(
        tokio::time::timeout(BLOCKED_FOR, &mut purging)
            .await
            .is_err()
    );
    check_in.commit().await.unwrap();

    let purged = tokio::time::timeout(WAIT, purging).await.unwrap().unwrap();
    assert_eq!(purged.embeddings, 1);
    f.assert_kept(&returning).await;
    f.assert_purged(&expired).await;

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_nfr_006_scheduler_runs_both_purges_once_per_operational_day() {
    let f = Fixture::new().await;
    let visitor = f.visitor(days_ago(31)).await;
    f.scan_event(days_ago(91)).await;
    let mut scheduler = Scheduler::new(f.pool().clone(), RealtimeBus::new())
        .with_job(PurgeVisitorBiometrics::new(f.media.path()))
        .with_job(PurgeScanEvents);

    scheduler.run_due(now()).await.unwrap();
    scheduler
        .run_due(now() + TimeDelta::hours(1))
        .await
        .unwrap();
    f.assert_purged(&visitor).await;
    scheduler.run_due(now() + TimeDelta::days(1)).await.unwrap();

    use RunTrigger::{DayBoundary, Startup};
    assert_eq!(
        summaries(f.pool(), purge_visitor_biometrics::AUDIT_ACTION).await,
        [
            visitor_summary(Startup, 1, 1),
            visitor_summary(DayBoundary, 0, 0)
        ]
    );
    assert_eq!(
        summaries(f.pool(), purge_scan_events::AUDIT_ACTION).await,
        [
            scan_event_summary(Startup, 1),
            scan_event_summary(DayBoundary, 0)
        ]
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_006_server_scheduler_registers_both_purges() {
    let f = Fixture::new().await;
    let state = facerecog::AppState::new(f.pool().clone());

    for_server(&state).run_due(now()).await.unwrap();

    for action in [
        purge_visitor_biometrics::AUDIT_ACTION,
        purge_scan_events::AUDIT_ACTION,
    ] {
        assert_eq!(summaries(f.pool(), action).await.len(), 1, "{action}");
    }

    f.db.cleanup().await;
}
