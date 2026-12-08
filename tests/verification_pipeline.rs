//! `FR-17` (`T14`): single-shot verification (`facenox`, then `AuraFace`
//! and the HNSW lookup) and snapshot-free `Scan Events` with 5-second
//! deduplication (`FR-005`, `NFR-004`, `FR-2 D1`, `D3`, `D4`, `D7`),
//! against a real PostgreSQL + `pgvector` server. The models are faked so
//! each test controls the liveness probability and the embedding.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{Datelike, NaiveDate, Utc};
use common::TestDb;
use facerecog::recognition::{
    AlignedCrop112, AlignedCrop128, EMBEDDING_DIM, Embedding512, EmbeddingStoreError,
    FaceEmbedding, FaceRecognizer, LivenessScore, PersonStatus, RecognitionError,
    StoreEmbeddingOptions, VerificationError, VerificationInput, VerificationOutcome,
    VerificationThresholds, Verifier, store_embedding,
};
use facerecog::scan_events::{
    NewScanEvent, RecordOutcome, SCAN_EVENT_DEDUP_WINDOW, ScanEventError, ScanEventKind,
    ScanEventLog,
};
use facerecog::settings::kiosk_settings;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

const EMBEDDING_MODEL: &str = "auraface-v1-glintr100";
const LIVENESS_MODEL: &str = "facenox-antispoof-98.20";

// ---------------------------------------------------------------------------
// Fake models
// ---------------------------------------------------------------------------

struct FakeRecognizer {
    liveness: Result<f32, RecognitionError>,
    embedding: Result<Embedding512, RecognitionError>,
    liveness_calls: AtomicUsize,
    embedding_calls: AtomicUsize,
}

impl FakeRecognizer {
    fn new(liveness: f32, embedding: Embedding512) -> Arc<Self> {
        Arc::new(Self {
            liveness: Ok(liveness),
            embedding: Ok(embedding),
            liveness_calls: AtomicUsize::new(0),
            embedding_calls: AtomicUsize::new(0),
        })
    }

    fn failing(
        liveness: Result<f32, RecognitionError>,
        embedding: Result<Embedding512, RecognitionError>,
    ) -> Arc<Self> {
        Arc::new(Self {
            liveness,
            embedding,
            liveness_calls: AtomicUsize::new(0),
            embedding_calls: AtomicUsize::new(0),
        })
    }
}

impl FaceRecognizer for FakeRecognizer {
    fn evaluate_liveness(&self, _crop: &AlignedCrop128) -> Result<LivenessScore, RecognitionError> {
        self.liveness_calls.fetch_add(1, Ordering::SeqCst);
        LivenessScore::new(self.liveness.clone()?, LIVENESS_MODEL)
    }

    fn extract_embedding(&self, _crop: &AlignedCrop112) -> Result<FaceEmbedding, RecognitionError> {
        self.embedding_calls.fetch_add(1, Ordering::SeqCst);
        Ok(FaceEmbedding::new(self.embedding.clone()?, EMBEDDING_MODEL))
    }

    fn liveness_model_version(&self) -> &str {
        LIVENESS_MODEL
    }

    fn embedding_model_version(&self) -> &str {
        EMBEDDING_MODEL
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// Unit vector that mixes basis directions by the given weights.
fn mix(weights: &[(usize, f32)]) -> Embedding512 {
    let mut raw = vec![0.0f32; EMBEDDING_DIM];
    for &(axis, weight) in weights {
        raw[axis] += weight;
    }
    Embedding512::from_model_output(&raw).unwrap()
}

fn axis(index: usize) -> Embedding512 {
    mix(&[(index, 1.0)])
}

fn input(kiosk_id: Uuid) -> VerificationInput {
    VerificationInput {
        kiosk_id,
        liveness_crop: AlignedCrop128::from_rgb_bytes(vec![90; 128 * 128 * 3]).unwrap(),
        embedding_crop: AlignedCrop112::from_rgb_bytes(vec![90; 112 * 112 * 3]).unwrap(),
    }
}

fn verifier(pool: &PgPool, recognizer: Arc<FakeRecognizer>) -> Verifier {
    Verifier::new(recognizer, ScanEventLog::new(pool.clone()))
}

async fn kiosk(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// A consented adult `Person` with one embedding along `embedding`.
async fn enrolled_person(pool: &PgPool, embedding: Embedding512) -> Uuid {
    let born = NaiveDate::from_ymd_opt(Utc::now().year() - 31, 1, 1).unwrap();
    let person: Uuid = sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, family_name, date_of_birth)
         VALUES ('student', 'Test', 'Person', $1) RETURNING id",
    )
    .bind(born)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO consent_records (person_id, is_minor) VALUES ($1, FALSE)")
        .bind(person)
        .execute(pool)
        .await
        .unwrap();
    store_embedding(
        pool,
        person,
        &FaceEmbedding::new(embedding, EMBEDDING_MODEL),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap();
    person
}

async fn set_status(pool: &PgPool, person: Uuid, status: PersonStatus) {
    sqlx::query(
        "UPDATE people
         SET status = $2,
             archived_at = CASE WHEN $2 = 'archived' THEN now() END
         WHERE id = $1",
    )
    .bind(person)
    .bind(status.as_db_str())
    .execute(pool)
    .await
    .unwrap();
}

async fn scan_event_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM scan_events")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn attendance_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM attendance_records")
        .fetch_one(pool)
        .await
        .unwrap()
}

type Row = (Uuid, String, Option<f32>, Option<f32>, Option<String>);

async fn scan_event_row(pool: &PgPool, id: Uuid) -> Row {
    sqlx::query_as(
        "SELECT kiosk_id, event_type, anti_spoof_score, similarity_score, model_version
         FROM scan_events WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Moves every `Scan Event` back by `seconds`, as if it happened earlier.
async fn age_scan_events(pool: &PgPool, seconds: f64) {
    sqlx::query("UPDATE scan_events SET occurred_at = occurred_at - make_interval(secs => $1)")
        .bind(seconds)
        .execute(pool)
        .await
        .unwrap();
}

fn spoof_event_id(outcome: &VerificationOutcome) -> Option<Uuid> {
    match outcome {
        VerificationOutcome::SpoofDetected(spoof) => spoof.scan_event_id,
        other => panic!("expected SpoofDetected, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Outcomes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_005_nfr_004_spoof_blocks_before_embedding_with_snapshot_free_event() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    // An enrolled active face that would match if the lookup ran.
    enrolled_person(&db.pool, axis(0)).await;
    let recognizer = FakeRecognizer::new(0.25, axis(0));
    let verifier = verifier(&db.pool, recognizer.clone());

    let outcome = verifier
        .verify(input(gate), VerificationThresholds::default())
        .await
        .unwrap();

    let VerificationOutcome::SpoofDetected(spoof) = &outcome else {
        panic!("expected SpoofDetected, got {outcome:?}");
    };
    assert_eq!(spoof.score, 0.25);
    assert_eq!(spoof.liveness_model_version, LIVENESS_MODEL);
    let event_id = spoof.scan_event_id.expect("a new spoof event is recorded");
    assert_eq!(outcome.scan_event_id(), Some(event_id));
    assert_eq!(recognizer.liveness_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        recognizer.embedding_calls.load(Ordering::SeqCst),
        0,
        "AuraFace must not run on a spoof"
    );

    assert_eq!(
        scan_event_row(&db.pool, event_id).await,
        (
            gate,
            "spoof_detected".to_owned(),
            Some(0.25),
            None,
            Some(LIVENESS_MODEL.to_owned())
        )
    );
    assert_eq!(scan_event_count(&db.pool).await, 1);
    assert_eq!(attendance_count(&db.pool).await, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_004_d7_scan_events_have_no_snapshot_or_person_columns() {
    let db = TestDb::migrated().await;

    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name = 'scan_events'
         ORDER BY column_name",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        columns,
        [
            "anti_spoof_score",
            "event_type",
            "id",
            "kiosk_id",
            "model_version",
            "occurred_at",
            "similarity_score",
        ],
        "Scan Events store event type, Kiosk ID, timestamp, and scores only"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_live_active_consented_match_returns_matched_without_scan_event() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    let person = enrolled_person(&db.pool, axis(0)).await;
    enrolled_person(&db.pool, axis(1)).await;
    // Exactly at the liveness threshold passes.
    let verifier = verifier(&db.pool, FakeRecognizer::new(0.50, axis(0)));

    let outcome = verifier
        .verify(input(gate), VerificationThresholds::default())
        .await
        .unwrap();

    let VerificationOutcome::Matched(matched) = &outcome else {
        panic!("expected Matched, got {outcome:?}");
    };
    assert_eq!(matched.person_id, person);
    assert!((matched.score - 1.0).abs() < 1e-5);
    assert_eq!(matched.liveness_score, 0.50);
    assert_eq!(matched.model_version, EMBEDDING_MODEL);
    assert_eq!(matched.liveness_model_version, LIVENESS_MODEL);
    assert_eq!(outcome.scan_event_id(), None);
    assert_eq!(scan_event_count(&db.pool).await, 0);
    assert_eq!(attendance_count(&db.pool).await, 0, "T16 logs attendance");

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_sub_threshold_similarity_is_unknown_face() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    enrolled_person(&db.pool, axis(0)).await;
    // cos = 1 / sqrt(5), about 0.447, below the 0.60 default.
    let verifier = verifier(
        &db.pool,
        FakeRecognizer::new(0.9, mix(&[(0, 1.0), (1, 2.0)])),
    );

    let outcome = verifier
        .verify(input(gate), VerificationThresholds::default())
        .await
        .unwrap();

    let VerificationOutcome::UnknownFace(unknown) = &outcome else {
        panic!("expected UnknownFace, got {outcome:?}");
    };
    let best = unknown.best_score.expect("a below-threshold match exists");
    assert!((best - 1.0 / 5f64.sqrt()).abs() < 1e-4, "best score {best}");
    assert_eq!(unknown.liveness_score, 0.9);
    let event_id = unknown.scan_event_id.expect("a new unknown_face event");

    let (kiosk_id, event_type, anti_spoof, similarity, model) =
        scan_event_row(&db.pool, event_id).await;
    assert_eq!(
        (kiosk_id, event_type.as_str(), anti_spoof, model.as_deref()),
        (gate, "unknown_face", Some(0.9), Some(EMBEDDING_MODEL))
    );
    assert!((f64::from(similarity.unwrap()) - best).abs() < 1e-4);
    assert_eq!(attendance_count(&db.pool).await, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_d2_no_consented_embedding_is_unknown_face_without_score() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    let verifier = verifier(&db.pool, FakeRecognizer::new(0.9, axis(0)));

    let outcome = verifier
        .verify(input(gate), VerificationThresholds::default())
        .await
        .unwrap();

    let VerificationOutcome::UnknownFace(unknown) = &outcome else {
        panic!("expected UnknownFace, got {outcome:?}");
    };
    assert_eq!(unknown.best_score, None);
    let (_, event_type, _, similarity, _) =
        scan_event_row(&db.pool, unknown.scan_event_id.unwrap()).await;
    assert_eq!((event_type.as_str(), similarity), ("unknown_face", None));

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_d3_archived_and_inactive_matches_are_rejected_as_inactive_person() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    let archived = enrolled_person(&db.pool, axis(0)).await;
    set_status(&db.pool, archived, PersonStatus::Archived).await;
    let inactive = enrolled_person(&db.pool, axis(1)).await;
    set_status(&db.pool, inactive, PersonStatus::Inactive).await;

    for (person, face, status) in [
        (archived, axis(0), PersonStatus::Archived),
        (inactive, axis(1), PersonStatus::Inactive),
    ] {
        let outcome = verifier(&db.pool, FakeRecognizer::new(0.8, face))
            .verify(input(gate), VerificationThresholds::default())
            .await
            .unwrap();
        let VerificationOutcome::InactivePerson(rejected) = &outcome else {
            panic!("expected InactivePerson, got {outcome:?}");
        };
        assert_eq!(rejected.person_id, person);
        assert_eq!(rejected.person_status, status);
        assert!((rejected.score - 1.0).abs() < 1e-5);
        assert!(outcome.matched().is_none());
        let (kiosk_id, event_type, anti_spoof, similarity, model) =
            scan_event_row(&db.pool, rejected.scan_event_id.unwrap()).await;
        assert_eq!(
            (kiosk_id, event_type.as_str(), anti_spoof, model.as_deref()),
            (gate, "inactive_person", Some(0.8), Some(EMBEDDING_MODEL))
        );
        assert!((similarity.unwrap() - 1.0).abs() < 1e-5);
    }
    assert_eq!(scan_event_count(&db.pool).await, 2);
    assert_eq!(attendance_count(&db.pool).await, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn fr_002_fr_005_d1_admin_thresholds_from_settings_are_applied() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    enrolled_person(&db.pool, axis(0)).await;
    sqlx::query(
        "UPDATE institution_profile
         SET anti_spoof_threshold = 0.90, recognition_similarity_threshold = 0.95",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let mut conn = db.pool.acquire().await.unwrap();
    let settings = kiosk_settings::load(&mut conn).await.unwrap().settings;
    drop(conn);
    let thresholds = VerificationThresholds::from_settings(&settings);
    assert_eq!((thresholds.liveness, thresholds.similarity), (0.90, 0.95));

    // 0.85 passes the default but not the configured liveness threshold.
    let outcome = verifier(&db.pool, FakeRecognizer::new(0.85, axis(0)))
        .verify(input(gate), thresholds)
        .await
        .unwrap();
    assert!(matches!(outcome, VerificationOutcome::SpoofDetected(_)));

    // cos about 0.894 matches at 0.60 but not at the configured 0.95.
    let outcome = verifier(
        &db.pool,
        FakeRecognizer::new(0.95, mix(&[(0, 2.0), (1, 1.0)])),
    )
    .verify(input(gate), thresholds)
    .await
    .unwrap();
    assert!(matches!(outcome, VerificationOutcome::UnknownFace(_)));

    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// 5-second deduplication
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_005_d4_spoof_and_unknown_dedup_by_kiosk_and_event_type() {
    let db = TestDb::migrated().await;
    let gate_a = kiosk(&db.pool, "Gate A").await;
    let gate_b = kiosk(&db.pool, "Gate B").await;
    let log = ScanEventLog::new(db.pool.clone());
    let spoofing = Verifier::new(FakeRecognizer::new(0.1, axis(0)), log.clone());
    let unknown = Verifier::new(FakeRecognizer::new(0.9, axis(0)), log.clone());
    let thresholds = VerificationThresholds::default();

    let first = spoofing.verify(input(gate_a), thresholds).await.unwrap();
    assert!(spoof_event_id(&first).is_some());
    // Same Kiosk and type inside 5 s: suppressed, but still a spoof.
    let repeat = spoofing.verify(input(gate_a), thresholds).await.unwrap();
    assert_eq!(spoof_event_id(&repeat), None);
    // Another type on the same Kiosk has its own key.
    let other_type = unknown.verify(input(gate_a), thresholds).await.unwrap();
    assert!(other_type.scan_event_id().is_some());
    let repeat_type = unknown.verify(input(gate_a), thresholds).await.unwrap();
    assert!(matches!(repeat_type, VerificationOutcome::UnknownFace(_)));
    assert_eq!(repeat_type.scan_event_id(), None);
    // Another Kiosk has its own key.
    let other_kiosk = spoofing.verify(input(gate_b), thresholds).await.unwrap();
    assert!(spoof_event_id(&other_kiosk).is_some());
    assert_eq!(scan_event_count(&db.pool).await, 3);

    // Once the earlier events are past the window, the key records again.
    age_scan_events(&db.pool, SCAN_EVENT_DEDUP_WINDOW.as_secs_f64() + 0.5).await;
    let after = spoofing.verify(input(gate_a), thresholds).await.unwrap();
    assert!(spoof_event_id(&after).is_some());
    assert_eq!(scan_event_count(&db.pool).await, 4);

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_d4_inactive_person_dedup_by_kiosk_event_type_and_person() {
    let db = TestDb::migrated().await;
    let gate_a = kiosk(&db.pool, "Gate A").await;
    let gate_b = kiosk(&db.pool, "Gate B").await;
    let first_person = enrolled_person(&db.pool, axis(0)).await;
    let second_person = enrolled_person(&db.pool, axis(1)).await;
    set_status(&db.pool, first_person, PersonStatus::Archived).await;
    set_status(&db.pool, second_person, PersonStatus::Archived).await;
    let log = ScanEventLog::new(db.pool.clone());
    let first_face = Verifier::new(FakeRecognizer::new(0.9, axis(0)), log.clone());
    let second_face = Verifier::new(FakeRecognizer::new(0.9, axis(1)), log.clone());
    let thresholds = VerificationThresholds::default();

    let recorded = first_face.verify(input(gate_a), thresholds).await.unwrap();
    assert!(recorded.scan_event_id().is_some());
    let repeat = first_face.verify(input(gate_a), thresholds).await.unwrap();
    assert!(matches!(repeat, VerificationOutcome::InactivePerson(_)));
    assert_eq!(repeat.scan_event_id(), None, "same Kiosk and Person");
    // A different Person on the same Kiosk is not suppressed.
    let other_person = second_face.verify(input(gate_a), thresholds).await.unwrap();
    assert!(other_person.scan_event_id().is_some());
    // The same Person on another Kiosk is not suppressed.
    let other_kiosk = first_face.verify(input(gate_b), thresholds).await.unwrap();
    assert!(other_kiosk.scan_event_id().is_some());
    assert_eq!(scan_event_count(&db.pool).await, 3);

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_d4_dedup_window_expires_for_every_key() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    let person = Uuid::new_v4();
    let window = Duration::from_millis(300);
    let log = ScanEventLog::with_dedup_window(db.pool.clone(), window);
    assert_eq!(
        ScanEventLog::new(db.pool.clone()).dedup_window(),
        SCAN_EVENT_DEDUP_WINDOW
    );

    let events = [
        NewScanEvent::new(gate, ScanEventKind::SpoofDetected).with_anti_spoof_score(0.1),
        NewScanEvent::new(gate, ScanEventKind::UnknownFace).with_anti_spoof_score(0.9),
        NewScanEvent::new(gate, ScanEventKind::InactivePerson { person_id: person })
            .with_similarity_score(0.9),
    ];
    for event in &events {
        assert!(log.record(event).await.unwrap().recorded().is_some());
        assert!(log.record(event).await.unwrap().is_suppressed());
    }
    tokio::time::sleep(window + Duration::from_millis(200)).await;
    for event in &events {
        let outcome = log.record(event).await.unwrap();
        assert!(matches!(outcome, RecordOutcome::Recorded(_)), "{event:?}");
    }
    assert_eq!(scan_event_count(&db.pool).await, 6);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fr_005_d4_concurrent_burst_records_one_event_per_key() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    let log = ScanEventLog::new(db.pool.clone());
    let spoofing = Verifier::new(FakeRecognizer::new(0.1, axis(0)), log.clone());
    let person = Uuid::new_v4();

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let spoofing = spoofing.clone();
        tasks.push(tokio::spawn(async move {
            spoofing
                .verify(input(gate), VerificationThresholds::default())
                .await
                .unwrap()
                .scan_event_id()
        }));
        let log = log.clone();
        tasks.push(tokio::spawn(async move {
            log.record(&NewScanEvent::new(
                gate,
                ScanEventKind::InactivePerson { person_id: person },
            ))
            .await
            .unwrap()
            .scan_event_id()
        }));
    }
    let mut recorded = 0;
    for task in tasks {
        if task.await.unwrap().is_some() {
            recorded += 1;
        }
    }

    assert_eq!(recorded, 2, "one spoof_detected and one inactive_person");
    let per_type: Vec<(String, i64)> = sqlx::query_as(
        "SELECT event_type, count(*) FROM scan_events GROUP BY event_type ORDER BY event_type",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        per_type,
        [
            ("inactive_person".to_owned(), 1),
            ("spoof_detected".to_owned(), 1)
        ]
    );

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fr_005_d4_parallel_writers_on_separate_connections_cannot_duplicate() {
    let db = TestDb::migrated().await;
    // Enough warm connections that every writer runs its own transaction.
    let wide = PgPoolOptions::new()
        .max_connections(16)
        .min_connections(16)
        .connect_with(db.pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let log = ScanEventLog::new(wide.clone());

    for round in 0..4 {
        let gate = kiosk(&db.pool, &format!("Gate {round}")).await;
        let mut tasks = Vec::new();
        for _ in 0..16 {
            let log = log.clone();
            tasks.push(tokio::spawn(async move {
                log.record(&NewScanEvent::new(gate, ScanEventKind::UnknownFace))
                    .await
                    .unwrap()
                    .scan_event_id()
            }));
        }
        let mut recorded = 0;
        for task in tasks {
            recorded += usize::from(task.await.unwrap().is_some());
        }
        assert_eq!(recorded, 1, "round {round}");
    }
    assert_eq!(scan_event_count(&db.pool).await, 4);

    wide.close().await;
    db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Errors roll back cleanly
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_005_inference_errors_write_no_scan_event() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    let runtime = || RecognitionError::Runtime("simulated failure".into());

    let liveness_fails = FakeRecognizer::failing(Err(runtime()), Ok(axis(0)));
    let err = verifier(&db.pool, liveness_fails.clone())
        .verify(input(gate), VerificationThresholds::default())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        VerificationError::Inference(RecognitionError::Runtime(_))
    ));
    assert_eq!(liveness_fails.embedding_calls.load(Ordering::SeqCst), 0);

    let embedding_fails = FakeRecognizer::failing(Ok(0.9), Err(runtime()));
    let err = verifier(&db.pool, embedding_fails)
        .verify(input(gate), VerificationThresholds::default())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        VerificationError::Inference(RecognitionError::Runtime(_))
    ));

    assert_eq!(scan_event_count(&db.pool).await, 0);
    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_scan_event_write_error_rolls_back_and_frees_the_dedup_key() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    let archived = enrolled_person(&db.pool, axis(0)).await;
    set_status(&db.pool, archived, PersonStatus::Archived).await;
    // Fail after the row is inserted, so only a rollback can remove it.
    sqlx::raw_sql(
        "CREATE FUNCTION test_fail_scan_event() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'simulated scan_events failure'; END $$;
         CREATE TRIGGER test_fail_scan_event AFTER INSERT ON scan_events
             FOR EACH ROW EXECUTE FUNCTION test_fail_scan_event();",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let log = ScanEventLog::new(db.pool.clone());
    let inactive = Verifier::new(FakeRecognizer::new(0.9, axis(0)), log.clone());
    let spoofing = Verifier::new(FakeRecognizer::new(0.1, axis(0)), log.clone());
    let thresholds = VerificationThresholds::default();

    for verifier in [&inactive, &spoofing] {
        let err = verifier.verify(input(gate), thresholds).await.unwrap_err();
        assert!(
            matches!(
                err,
                VerificationError::ScanEvent(ScanEventError::Database(_))
            ),
            "{err:?}"
        );
    }
    assert_eq!(scan_event_count(&db.pool).await, 0);

    // The failed writes did not claim their keys: a retry inside the
    // window records.
    sqlx::raw_sql("DROP TRIGGER test_fail_scan_event ON scan_events")
        .execute(&db.pool)
        .await
        .unwrap();
    for verifier in [&inactive, &spoofing] {
        let outcome = verifier.verify(input(gate), thresholds).await.unwrap();
        assert!(outcome.scan_event_id().is_some(), "{outcome:?}");
    }
    assert_eq!(scan_event_count(&db.pool).await, 2);

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_lookup_and_unknown_kiosk_errors_write_no_scan_event() {
    let db = TestDb::migrated().await;
    let missing_kiosk = Uuid::new_v4();
    let outcome = verifier(&db.pool, FakeRecognizer::new(0.1, axis(0)))
        .verify(input(missing_kiosk), VerificationThresholds::default())
        .await
        .unwrap_err();
    assert!(
        matches!(outcome, VerificationError::ScanEvent(ScanEventError::KioskNotFound(id)) if id == missing_kiosk)
    );
    assert_eq!(scan_event_count(&db.pool).await, 0);

    let gate = kiosk(&db.pool, "Gate A").await;
    let closed = verifier(&db.pool, FakeRecognizer::new(0.9, axis(0)));
    db.pool.close().await;
    let err = closed
        .verify(input(gate), VerificationThresholds::default())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            VerificationError::Lookup(EmbeddingStoreError::Database(_))
        ),
        "{err:?}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn fr_005_invalid_thresholds_are_rejected_before_inference() {
    let db = TestDb::migrated().await;
    let gate = kiosk(&db.pool, "Gate A").await;
    let recognizer = FakeRecognizer::new(0.9, axis(0));
    let err = verifier(&db.pool, recognizer.clone())
        .verify(
            input(gate),
            VerificationThresholds {
                liveness: 1.5,
                similarity: 0.6,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, VerificationError::InvalidThresholds(_)));
    assert_eq!(recognizer.liveness_calls.load(Ordering::SeqCst), 0);
    assert_eq!(scan_event_count(&db.pool).await, 0);

    db.cleanup().await;
}
