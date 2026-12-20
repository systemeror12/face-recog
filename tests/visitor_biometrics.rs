//! Opt-in `Visitor` biometrics at registration and returning check-in,
//! against a real PostgreSQL + `pgvector` server (FR-011, FR-012, NFR-003,
//! NFR-005, FR-4 D2 to D4). Every name and number is made up.
//!
//! The models are faked. A test photo is a one-color PNG: its red value picks
//! what the fake detector "sees", and its green value is the face's identity,
//! which the fake recognizer turns into an embedding along that axis.

mod common;

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::http::{Method, StatusCode};
use chrono::{Datelike, NaiveDate, Utc};
use common::TestDb;
use common::operators::{
    audit_rows, create_kiosk, insert_operator, kiosk_session_cookie, lockout_state, request, send,
    store_pin,
};
use facerecog::kiosks::scan_ws::{ScanPipeline, ScanResultKind};
use facerecog::recognition::{
    AlignedCrop112, AlignedCrop128, BiometricEngine, BoundingBox, DetectionError, EMBEDDING_DIM,
    Embedding512, FaceDetection, FaceDetections, FaceDetector, FaceEmbedding, FaceRecognizer,
    Landmarks5, LivenessScore, Point2, RecognitionError, RgbFrame, Verifier,
};
use facerecog::scan_events::ScanEventLog;
use facerecog::visitors::checkin_existing::CHECK_IN_PATH;
use facerecog::visitors::enroll_biometrics::{MAX_PHOTO_BYTES, SUPERSEDED_REASON};
use facerecog::visitors::register_walkin::REGISTER_PATH;
use facerecog::visitors::search::SEARCH_PATH;
use facerecog::{AppState, router};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const EMBEDDING_MODEL: &str = "auraface-v1-glintr100";
const GUARD_PASSWORD: &str = "copper kettle meadow 42";
const PIN: &str = "480317";
const PHONE: &str = "09171234567";
const ADULT_DOB: &str = "1990-05-17";
const GUARDIAN: &str = "Lito Reyes";

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
/// Red values the fake detector understands.
const NO_FACE: u8 = 0;
const ONE_FACE: u8 = 1;
const TWO_FACES: u8 = 2;
const BLURRED_FACE: u8 = 3;
const SMALL_FACE: u8 = 4;
/// Faces, as green values.
const CARA: u8 = 10;
const DINA: u8 = 20;

// ---------------------------------------------------------------------------
// Fake models
// ---------------------------------------------------------------------------

fn face(width: f32, score: f32) -> FaceDetection {
    let (x, y, height) = (80.0, 40.0, width * 1.2);
    let p = |dx: f32, dy: f32| Point2::new(x + width * dx, y + height * dy);
    FaceDetection {
        bbox: BoundingBox::new(x, y, width, height),
        score,
        landmarks: Landmarks5::from_array([
            p(0.3, 0.35),
            p(0.7, 0.35),
            p(0.5, 0.55),
            p(0.35, 0.75),
            p(0.65, 0.75),
        ]),
    }
}

#[derive(Default)]
struct FakeDetector {
    calls: AtomicUsize,
}

impl FaceDetector for FakeDetector {
    fn detect(&self, frame: &RgbFrame) -> Result<FaceDetections, DetectionError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let faces = match frame.pixel(0, 0).unwrap()[0] {
            ONE_FACE => vec![face(120.0, 0.95)],
            TWO_FACES => vec![face(120.0, 0.95), face(112.0, 0.93)],
            BLURRED_FACE => vec![face(120.0, 0.89)],
            SMALL_FACE => vec![face(111.0, 0.95)],
            _ => vec![],
        };
        Ok(FaceDetections::new(frame.width(), frame.height(), faces))
    }
}

struct FakeRecognizer;

impl FaceRecognizer for FakeRecognizer {
    fn evaluate_liveness(&self, _: &AlignedCrop128) -> Result<LivenessScore, RecognitionError> {
        LivenessScore::new(0.99, "facenox-antispoof-98.20")
    }

    fn extract_embedding(&self, crop: &AlignedCrop112) -> Result<FaceEmbedding, RecognitionError> {
        let mut raw = vec![0.0f32; EMBEDDING_DIM];
        raw[usize::from(crop.pixel(56, 56).unwrap()[1])] = 1.0;
        let vector = Embedding512::from_model_output(&raw)?;
        Ok(FaceEmbedding::new(vector, EMBEDDING_MODEL))
    }

    fn liveness_model_version(&self) -> &str {
        "facenox-antispoof-98.20"
    }

    fn embedding_model_version(&self) -> &str {
        EMBEDDING_MODEL
    }
}

fn png(code: u8, identity: u8) -> Vec<u8> {
    let image = image::RgbImage::from_pixel(WIDTH, HEIGHT, image::Rgb([code, identity, 40]));
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let byte = |i: usize| u32::from(*group.get(i).unwrap_or(&0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            text.push(match i <= group.len() {
                true => DIGITS[(bits >> (18 - 6 * i) & 63) as usize].into(),
                false => '=',
            });
        }
    }
    text
}

fn photo(code: u8, identity: u8) -> String {
    base64(&png(code, identity))
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

struct Fixture {
    db: TestDb,
    state: AppState,
    app: Router,
    detector: Arc<FakeDetector>,
    guard_id: Uuid,
    kiosk: Uuid,
    cookie: String,
}

/// Rows per table that an opted-in check-in writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::FromRow)]
struct Counts {
    people: i64,
    person_identifiers: i64,
    consent_records: i64,
    face_embeddings: i64,
    attendance_records: i64,
    audit_log: i64,
}

const NOTHING: Counts = Counts {
    people: 0,
    person_identifiers: 0,
    consent_records: 0,
    face_embeddings: 0,
    attendance_records: 0,
    audit_log: 0,
};

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::migrated().await;
        let pool = db.pool.clone();
        let guard_id = insert_operator(&pool, "guard.one", "guard", GUARD_PASSWORD).await;
        store_pin(&pool, guard_id, PIN).await;
        let kiosk = create_kiosk(&pool, "Gate A").await;
        let cookie = kiosk_session_cookie(&pool, guard_id, kiosk).await;
        let detector = Arc::new(FakeDetector::default());
        let verifier = Verifier::new(Arc::new(FakeRecognizer), ScanEventLog::new(pool.clone()));
        let engine = BiometricEngine::new(detector.clone(), verifier);
        let state = AppState::new(pool).with_biometrics(engine);
        let app = app(&state);
        Self {
            db,
            state,
            app,
            detector,
            guard_id,
            kiosk,
            cookie,
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let request = request(Method::POST, path, Some(&self.cookie), Some(body));
        let (status, _, body) = send(&self.app, request).await;
        (status, body)
    }

    /// Posts and expects HTTP 200.
    async fn ok(&self, path: &str, body: Value) -> Value {
        let (status, body) = self.post(path, body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    }

    /// Posts and expects `status` with the `error` code, and no new row.
    async fn refused(&self, path: &str, body: Value, status: u16, error: &str) -> Value {
        let before = self.counts().await;
        let (actual, body) = self.post(path, body).await;
        assert_eq!(actual.as_u16(), status, "{error}: {body}");
        assert_eq!(body["error"], error);
        assert!(body["message"].as_str().is_some_and(|text| text.len() > 5));
        assert_eq!(self.counts().await, before, "{error}");
        body
    }

    async fn execute(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(self.pool()).await.unwrap();
    }

    async fn counts(&self) -> Counts {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM people) AS people,
                    (SELECT count(*) FROM person_identifiers) AS person_identifiers,
                    (SELECT count(*) FROM consent_records) AS consent_records,
                    (SELECT count(*) FROM face_embeddings) AS face_embeddings,
                    (SELECT count(*) FROM attendance_records) AS attendance_records,
                    (SELECT count(*) FROM audit_log) AS audit_log",
        )
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    /// Moves every record into the past, out of the per-person cooldown.
    async fn age_records(&self) {
        self.execute(
            "UPDATE attendance_records
             SET time_in = time_in - interval '2 minutes',
                 time_out = time_out - interval '2 minutes'",
        )
        .await;
    }

    async fn has_active_biometrics(&self, name: &str) -> Value {
        let found = self.ok(SEARCH_PATH, json!({ "query": name })).await;
        assert_eq!(found["matches"].as_array().unwrap().len(), 1);
        found["matches"][0]["has_active_biometrics"].clone()
    }

    /// Runs a live face through the `Kiosk` verification pipeline.
    async fn scan(&self, identity: u8) -> (ScanResultKind, Option<String>) {
        let pixels = [ONE_FACE, identity, 40].repeat((WIDTH * HEIGHT) as usize);
        let frame = RgbFrame::from_raw(WIDTH, HEIGHT, pixels).unwrap();
        let result = ScanPipeline::from_state(&self.state)
            .unwrap()
            .process_locked_face(self.kiosk, &frame, &face(120.0, 0.95))
            .await;
        (result.outcome, result.confirmation.map(|c| c.full_name))
    }
}

fn app(state: &AppState) -> Router {
    let dist = std::env::temp_dir().join("facerecog-visitor-biometrics-tests-no-spa");
    router(state.clone(), &dist)
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Value::Object(extra)) = (base.as_object_mut(), extra) {
        base.extend(extra);
    }
    base
}

fn visit(pass_no: &str, biometrics: Value) -> Value {
    json!({
        "visit_purpose": "Enrollment inquiry",
        "visit_host": "Registrar office",
        "pass_no": pass_no,
        "biometrics": biometrics,
    })
}

fn newcomer(given: &str, pass_no: &str, biometrics: Value) -> Value {
    with(
        visit(pass_no, biometrics),
        json!({
            "given_name": given, "family_name": "Reyes",
            "contact_number": PHONE, "is_minor": false,
        }),
    )
}

fn returning(person: &Value, pass_no: &str, biometrics: Value) -> Value {
    with(visit(pass_no, biometrics), json!({ "person_id": person }))
}

/// An adult opt-in with one good photo.
fn opt_in(identity: u8) -> Value {
    json!({
        "consent": true,
        "date_of_birth": ADULT_DOB,
        "photos": [photo(ONE_FACE, identity)],
    })
}

fn guardian() -> Value {
    json!({ "guardian_name": GUARDIAN, "guardian_relationship": "Father" })
}

/// A date of birth for someone who is 15.
fn minor_dob() -> NaiveDate {
    NaiveDate::from_ymd_opt(Utc::now().year() - 16, 12, 31).unwrap()
}

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

#[derive(Debug, sqlx::FromRow)]
struct Consent {
    id: Uuid,
    is_minor: bool,
    guardian_name: Option<String>,
    guardian_relationship: Option<String>,
    guardian_consented: bool,
    recorded_by_operator_id: Option<Uuid>,
    withdrawal_reason: Option<String>,
}

/// Every `Consent Record`, oldest first.
async fn consents(pool: &PgPool) -> Vec<Consent> {
    sqlx::query_as(
        "SELECT *, guardian_consented_at IS NOT NULL AS guardian_consented
         FROM consent_records ORDER BY granted_at",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Whether a file directly in `dir` holds exactly `bytes`.
fn holds_copy(dir: &Path, bytes: &[u8]) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|entry| {
        entry
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64)
            && std::fs::read(entry.path()).is_ok_and(|found| found == bytes)
    })
}

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_011_fr_012_nfr_003_opted_in_visitor_checks_out_by_face_right_after_registration() {
    let f = Fixture::new().await;
    let biometrics = with(
        opt_in(CARA),
        json!({ "photos": [
            photo(ONE_FACE, CARA),
            format!("data:image/png;base64,{}", photo(ONE_FACE, CARA)),
            photo(ONE_FACE, CARA),
        ] }),
    );
    let recorded = f
        .ok(REGISTER_PATH, newcomer("Cara", "V-014", biometrics))
        .await;
    assert_eq!(recorded["outcome"], "checked_in");
    assert_eq!(recorded["person_created"], true);
    assert_eq!(recorded["photo_path"], Value::Null);
    let consent = &consents(f.pool()).await[0];
    assert_eq!(
        recorded["biometrics"],
        json!({
            "consent_record_id": consent.id,
            "guardian_consent": false,
            "embedding_count": 3,
        })
    );
    assert!(!consent.is_minor && !consent.guardian_consented);
    assert_eq!(consent.recorded_by_operator_id, Some(f.guard_id));
    assert_eq!(
        f.counts().await,
        Counts {
            people: 1,
            person_identifiers: 1,
            consent_records: 1,
            face_embeddings: 3,
            attendance_records: 1,
            audit_log: 2,
        }
    );
    let stored: Vec<(Uuid, Uuid, String, i32, bool)> = sqlx::query_as(
        "SELECT fe.person_id, fe.consent_record_id, fe.model_version, vector_dims(fe.embedding),
                fe.source_photo_path IS NULL AND p.enrollment_photo_path IS NULL
                    AND p.date_of_birth = '1990-05-17'
         FROM face_embeddings AS fe JOIN people AS p ON p.id = fe.person_id",
    )
    .fetch_all(f.pool())
    .await
    .unwrap();
    let person: Uuid = parse(&recorded["person_id"]);
    let expected = (person, consent.id, EMBEDDING_MODEL.to_owned(), 512, true);
    assert_eq!(stored, vec![expected; 3]);
    assert_eq!(f.has_active_biometrics("Cara").await, true);

    // No re-encoding step: the next scan already knows the face.
    f.age_records().await;
    assert_eq!(f.scan(DINA).await, (ScanResultKind::UnknownFace, None));
    assert_eq!(
        f.scan(CARA).await,
        (ScanResultKind::CheckedOut, Some("Cara Reyes".into()))
    );
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_011_declining_biometrics_stores_none_even_without_face_models() {
    let f = Fixture::new().await;
    let app = app(&AppState::new(f.pool().clone()));
    let post = async |body| {
        let request = request(Method::POST, REGISTER_PATH, Some(&f.cookie), Some(body));
        let (status, _, body) = send(&app, request).await;
        (status, body)
    };
    let (status, refused) = post(newcomer("Cara", "V-014", opt_in(CARA))).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused["error"], "biometrics_unavailable");
    assert_eq!(f.counts().await, NOTHING);

    let (status, recorded) = post(newcomer("Cara", "V-014", Value::Null)).await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["biometrics"], Value::Null);
    let counts = f.counts().await;
    assert_eq!((counts.consent_records, counts.face_embeddings), (0, 0));
    assert_eq!(f.has_active_biometrics("Cara").await, false);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_011_nfr_003_refuses_biometrics_without_explicit_consent() {
    let f = Fixture::new().await;
    let mut missing = opt_in(CARA);
    missing.as_object_mut().unwrap().remove("consent");
    for biometrics in [
        missing,
        with(opt_in(CARA), json!({ "consent": false })),
        json!({}),
    ] {
        let body = newcomer("Cara", "V-014", biometrics);
        f.refused(REGISTER_PATH, body, 422, "consent_required")
            .await;
    }
    for (date_of_birth, error) in [
        (Value::Null, "date_of_birth_required"),
        (json!("2999-01-01"), "date_of_birth_invalid"),
    ] {
        let biometrics = with(opt_in(CARA), json!({ "date_of_birth": date_of_birth }));
        let body = newcomer("Cara", "V-014", biometrics);
        f.refused(REGISTER_PATH, body, 422, error).await;
    }
    assert_eq!(f.counts().await, NOTHING);
    assert_eq!(f.detector.calls.load(Ordering::SeqCst), 0);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_011_nfr_003_refuses_a_minor_without_complete_guardian_consent() {
    let f = Fixture::new().await;
    let minor = with(opt_in(CARA), json!({ "date_of_birth": minor_dob() }));
    for partial in [
        json!({}),
        json!({ "guardian_name": GUARDIAN }),
        json!({ "guardian_relationship": "Father" }),
        json!({ "guardian_name": "  ", "guardian_relationship": "Father" }),
    ] {
        // The server computes the age, whatever the Guard's check says.
        for is_minor in [true, false] {
            let biometrics = with(minor.clone(), partial.clone());
            let body = with(
                newcomer("Cara", "V-014", biometrics),
                json!({ "is_minor": is_minor }),
            );
            f.refused(REGISTER_PATH, body, 422, "guardian_consent_required")
                .await;
        }
    }
    // An adult date of birth does not overrule the Guard's "minor" either.
    let flagged = with(
        newcomer("Cara", "V-014", opt_in(CARA)),
        json!({ "is_minor": true }),
    );
    f.refused(REGISTER_PATH, flagged, 422, "guardian_consent_required")
        .await;
    let too_long = with(
        with(minor.clone(), guardian()),
        json!({ "guardian_name": "x".repeat(201) }),
    );
    let body = newcomer("Cara", "V-014", too_long);
    f.refused(REGISTER_PATH, body, 422, "validation").await;
    assert_eq!(f.counts().await, NOTHING);
    assert_eq!(f.detector.calls.load(Ordering::SeqCst), 0);

    let body = newcomer("Cara", "V-014", with(minor, guardian()));
    let recorded = f.ok(REGISTER_PATH, body).await;
    assert_eq!(recorded["biometrics"]["guardian_consent"], true);
    let consent = &consents(f.pool()).await[0];
    assert!(consent.is_minor && consent.guardian_consented);
    assert_eq!(consent.guardian_name.as_deref(), Some(GUARDIAN));
    assert_eq!(consent.guardian_relationship.as_deref(), Some("Father"));
    let found = f.ok(SEARCH_PATH, json!({ "query": "Cara" })).await;
    assert_eq!(found["matches"][0]["is_minor"], true);
    f.age_records().await;
    assert_eq!(f.scan(CARA).await.0, ScanResultKind::CheckedOut);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_011_failed_photo_quality_names_each_retake_and_leaves_no_row_or_file() {
    let f = Fixture::new().await;
    // Bytes after the PNG end marker are ignored, so this one is unique.
    let mut unique = png(NO_FACE, CARA);
    unique.extend_from_slice(Uuid::new_v4().as_bytes());
    let good = photo(ONE_FACE, CARA);
    let oversized = "A".repeat(MAX_PHOTO_BYTES.div_ceil(3) * 4 + 4);
    let cases = [
        (
            json!([base64(&unique), &good, photo(TWO_FACES, CARA)]),
            json!([[0, "no_face"], [2, "multiple_faces"]]),
        ),
        (
            json!([&good, photo(BLURRED_FACE, CARA), photo(SMALL_FACE, CARA)]),
            json!([[1, "low_confidence"], [2, "face_too_small"]]),
        ),
        (
            json!(["not base64!", base64(b"not an image"), oversized]),
            json!([
                [0, "invalid_image"],
                [1, "invalid_image"],
                [2, "invalid_image"]
            ]),
        ),
    ];
    for (photos, expected) in cases {
        let biometrics = with(opt_in(CARA), json!({ "photos": photos }));
        let body = newcomer("Cara", "V-014", biometrics);
        let refused = f
            .refused(REGISTER_PATH, body, 422, "photo_retake_required")
            .await;
        let retakes = refused["photos"].as_array().unwrap();
        let found: Vec<_> = retakes
            .iter()
            .map(|r| json!([r["index"], r["code"]]))
            .collect();
        assert_eq!(json!(found), expected);
        assert!(
            retakes
                .iter()
                .all(|r| r["message"].as_str().unwrap().contains("etake"))
        );
    }
    for photos in [json!([]), json!([&good, &good, &good, &good])] {
        let biometrics = with(opt_in(CARA), json!({ "photos": photos }));
        let body = newcomer("Cara", "V-014", biometrics);
        f.refused(REGISTER_PATH, body, 422, "photo_count_invalid")
            .await;
    }
    assert_eq!(f.counts().await, NOTHING);
    assert!(f.state.undo_tokens.is_empty());
    for dir in [std::env::temp_dir(), std::env::current_dir().unwrap()] {
        assert!(!holds_copy(&dir, &unique), "{}", dir.display());
    }

    // The same form goes through once the photo is retaken.
    f.ok(REGISTER_PATH, newcomer("Cara", "V-014", opt_in(CARA)))
        .await;
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_011_accepts_three_photos_of_the_largest_size() {
    let f = Fixture::new().await;
    let mut largest = png(ONE_FACE, CARA);
    largest.resize(MAX_PHOTO_BYTES, 0);
    let largest = base64(&largest);
    let biometrics = with(
        opt_in(CARA),
        json!({ "photos": [&largest, &largest, &largest] }),
    );
    let recorded = f
        .ok(REGISTER_PATH, newcomer("Cara", "V-014", biometrics))
        .await;
    assert_eq!(recorded["biometrics"]["embedding_count"], 3);
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Returning check-in
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_012_fr_011_returning_visitor_enrolls_only_without_active_embeddings() {
    let f = Fixture::new().await;
    let registered = f
        .ok(REGISTER_PATH, newcomer("Cara", "V-014", Value::Null))
        .await;
    let cara = &registered["person_id"];
    assert_eq!(f.has_active_biometrics("Cara").await, false);

    // A duplicate warning stores no consent. Confirming it does.
    let body = returning(cara, "V-014", opt_in(CARA));
    f.refused(CHECK_IN_PATH, body.clone(), 409, "duplicate_check_in")
        .await;
    let confirmed = with(body.clone(), json!({ "confirm_duplicate": true }));
    let recorded = f.ok(CHECK_IN_PATH, confirmed.clone()).await;
    assert_eq!(recorded["person_created"], false);
    assert_eq!(recorded["biometrics"]["embedding_count"], 1);
    assert_eq!(f.has_active_biometrics("Cara").await, true);
    f.refused(CHECK_IN_PATH, confirmed, 409, "biometrics_already_active")
        .await;

    // The retention purge deletes embeddings, and an expired one is as good
    // as purged. Either way the Visitor consents again.
    for gone in [
        "DELETE FROM face_embeddings",
        "UPDATE face_embeddings SET expires_at = now() - interval '1 day'",
    ] {
        f.execute(gone).await;
        f.age_records().await;
        assert_eq!(f.has_active_biometrics("Cara").await, false);
        f.ok(CHECK_IN_PATH, body.clone()).await;
        assert_eq!(f.has_active_biometrics("Cara").await, true);
    }
    let counts = f.counts().await;
    assert_eq!((counts.people, counts.face_embeddings), (1, 1));
    let reasons: Vec<_> = consents(f.pool())
        .await
        .into_iter()
        .map(|consent| consent.withdrawal_reason)
        .collect();
    let superseded = Some(SUPERSEDED_REASON.to_owned());
    assert_eq!(reasons, [superseded.clone(), superseded, None]);
    f.age_records().await;
    assert_eq!(f.scan(CARA).await.0, ScanResultKind::CheckedOut);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_nfr_003_returning_minor_keeps_the_date_of_birth_on_file() {
    let f = Fixture::new().await;
    let minor = with(opt_in(CARA), json!({ "date_of_birth": minor_dob() }));
    let body = newcomer("Cara", "V-014", with(minor.clone(), guardian()));
    let cara = f.ok(REGISTER_PATH, body).await["person_id"].clone();
    f.execute("DELETE FROM face_embeddings").await;
    f.age_records().await;

    // Claiming to be an adult now does not work, and neither does leaving
    // the date of birth out.
    let body = returning(&cara, "V-014", opt_in(CARA));
    f.refused(CHECK_IN_PATH, body, 422, "date_of_birth_mismatch")
        .await;
    let unknown = with(opt_in(CARA), json!({ "date_of_birth": null }));
    let body = returning(&cara, "V-014", unknown.clone());
    f.refused(CHECK_IN_PATH, body, 422, "guardian_consent_required")
        .await;
    let body = returning(&cara, "V-014", with(unknown, guardian()));
    let recorded = f.ok(CHECK_IN_PATH, body).await;
    assert_eq!(recorded["biometrics"]["guardian_consent"], true);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_returning_enrollment_refuses_people_who_are_not_active_visitors() {
    let f = Fixture::new().await;
    let insert = async |person_type: &str, status: &str| -> Value {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO people (person_type, given_name, family_name, status, archived_at)
             VALUES ($1, 'Finn', 'Reyes', $2, CASE WHEN $2 = 'archived' THEN now() END)
             RETURNING id",
        )
        .bind(person_type)
        .bind(status)
        .fetch_one(f.pool())
        .await
        .unwrap();
        json!(id)
    };
    for (person, status, error) in [
        (json!(Uuid::new_v4()), 404, "not_found"),
        (insert("student", "active").await, 409, "conflict"),
        (insert("visitor", "archived").await, 409, "conflict"),
    ] {
        let body = returning(&person, "V-014", opt_in(CARA));
        f.refused(CHECK_IN_PATH, body, status, error).await;
    }
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_concurrent_returning_enrollments_store_one_consent() {
    let f = Fixture::new().await;
    let registered = f
        .ok(REGISTER_PATH, newcomer("Cara", "V-014", Value::Null))
        .await;
    let body = with(
        returning(&registered["person_id"], "V-014", opt_in(CARA)),
        json!({ "confirm_duplicate": true }),
    );
    let mut statuses: Vec<_> = futures_util::future::join_all(
        (0..3).map(|_| async { f.post(CHECK_IN_PATH, body.clone()).await.0.as_u16() }),
    )
    .await;
    statuses.sort();
    assert_eq!(statuses, [200, 409, 409]);
    let counts = f.counts().await;
    assert_eq!((counts.consent_records, counts.face_embeddings), (1, 1));
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Audit, rollback, and authorization
// ---------------------------------------------------------------------------

#[tokio::test]
async fn nfr_005_fr_011_opt_in_is_audited_without_personal_data() {
    let f = Fixture::new().await;
    let minor = with(opt_in(CARA), json!({ "date_of_birth": minor_dob() }));
    let body = with(
        newcomer("Cara", "V-014", with(minor, guardian())),
        json!({ "pin": PIN }),
    );
    let recorded = f.ok(REGISTER_PATH, body).await;
    let logged = audit_rows(f.pool()).await;
    let (action, actor, entity, reason, before, after) = logged
        .iter()
        .find(|row| row.0 == "visitor.enroll_biometrics")
        .unwrap();
    assert_eq!(logged.len(), 2, "{action}");
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(
        json!(entity),
        recorded["biometrics"]["consent_record_id"],
        "{reason}"
    );
    assert_eq!(before["embedding_count"], 0);
    assert_eq!(after["embedding_count"], 1);
    assert_eq!(after["person_id"], recorded["person_id"]);
    assert_eq!(after["guardian_consent"], true);
    assert_eq!(after["model_version"], EMBEDDING_MODEL);
    assert_eq!(after["reauth_method"], "pin");
    let text = json!([before, after]).to_string();
    for private in ["Reyes", "Lito", "Father", &minor_dob().to_string()] {
        assert!(!text.contains(private), "{private}");
    }
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_fr_012_any_failed_write_rolls_the_opted_in_registration_back() {
    let f = Fixture::new().await;
    f.execute(
        "CREATE FUNCTION fail_write() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'storage down'; END; $$;",
    )
    .await;
    // The second embedding fails after the first one was written.
    let biometrics = with(
        opt_in(CARA),
        json!({ "photos": [photo(ONE_FACE, CARA), photo(ONE_FACE, CARA)] }),
    );
    for (create, drop) in [
        (
            "CREATE TRIGGER fail_it BEFORE INSERT ON consent_records
             FOR EACH ROW EXECUTE FUNCTION fail_write()",
            "DROP TRIGGER fail_it ON consent_records",
        ),
        (
            "CREATE UNIQUE INDEX fail_it ON face_embeddings (person_id)",
            "DROP INDEX fail_it",
        ),
        (
            "CREATE TRIGGER fail_it BEFORE INSERT ON audit_log
             FOR EACH ROW WHEN (NEW.action = 'visitor.enroll_biometrics')
             EXECUTE FUNCTION fail_write()",
            "DROP TRIGGER fail_it ON audit_log",
        ),
    ] {
        f.execute(create).await;
        let body = newcomer("Cara", "V-014", biometrics.clone());
        let (status, _) = f.post(REGISTER_PATH, body).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{create}");
        assert_eq!(f.counts().await, NOTHING, "{create}");
        assert!(f.state.undo_tokens.is_empty());
        f.execute(drop).await;
    }
    f.ok(REGISTER_PATH, newcomer("Cara", "V-014", biometrics))
        .await;
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_fr_011_photos_are_not_processed_before_authorization() {
    let f = Fixture::new().await;
    f.execute("UPDATE kiosks SET lock_mode = 'unattended'")
        .await;
    let body = newcomer("Cara", "V-014", opt_in(CARA));
    f.refused(REGISTER_PATH, body.clone(), 422, "validation")
        .await;
    // Missing consent is refused before a wrong PIN counts as an attempt.
    let no_consent = with(
        newcomer("Cara", "V-014", json!({})),
        json!({ "pin": "112233" }),
    );
    f.refused(REGISTER_PATH, no_consent, 422, "consent_required")
        .await;
    assert_eq!(lockout_state(f.pool(), f.guard_id).await.0, 0);
    let wrong = with(body.clone(), json!({ "pin": "112233" }));
    f.refused(REGISTER_PATH, wrong, 401, "reauth_failed").await;
    assert_eq!(f.detector.calls.load(Ordering::SeqCst), 0);

    f.ok(REGISTER_PATH, with(body, json!({ "pin": PIN }))).await;
    f.db.cleanup().await;
}
