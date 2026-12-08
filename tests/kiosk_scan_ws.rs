//! `FR-27` (`T24`): the biometric `Kiosk` scan WebSocket, `YuNet`
//! stability lock, multi-face guard, and post-lock pipeline (`FR-004` to
//! `FR-008`, `NFR-002`, `NFR-003`), against a real PostgreSQL + `pgvector`
//! server and a real WebSocket connection.
//!
//! The models are faked. Each test frame is a PNG whose top-left pixel's
//! red value picks what the fake detector "sees", so the stream runs the
//! real decoder, tracker, verifier, and attendance code without weights.

mod common;

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use common::TestDb;
use common::operators::{insert_operator, kiosk_session_cookie, request, send};
use facerecog::auth::{CookieSettings, SessionKind, session};
use facerecog::kiosks::scan_ws::{
    INACTIVE_PERSON_PROMPT, RETRY_PROMPT, SCAN_WS_PATH, SESSION_ENDED_CLOSE_CODE, SPOOF_PROMPT,
    ScanPipeline, ScanResultKind, UNAVAILABLE_PROMPT, UNKNOWN_FACE_PROMPT,
};
use facerecog::realtime::RealtimeEvent;
use facerecog::realtime::bus::Received;
use facerecog::recognition::{
    AlignedCrop112, AlignedCrop128, BiometricEngine, BoundingBox, DetectionError, EMBEDDING_DIM,
    Embedding512, FaceDetection, FaceDetections, FaceDetector, FaceEmbedding, FaceRecognizer,
    Landmarks5, LivenessScore, Point2, RecognitionError, RgbFrame, StoreEmbeddingOptions, Verifier,
    store_embedding,
};
use facerecog::scan_events::ScanEventLog;
use facerecog::{AppState, router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::COOKIE;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use uuid::Uuid;

const EMBEDDING_MODEL: &str = "auraface-v1-glintr100";
const LIVENESS_MODEL: &str = "facenox-antispoof-98.20";
const GUARD_PASSWORD: &str = "copper kettle meadow 42";
const WAIT: Duration = Duration::from_secs(5);
const FRAME_INTERVAL: Duration = Duration::from_millis(100);
const LOCK_MS: u64 = 500;
const PHOTO_PATH: &str = "photos/00000000-0000-4000-8000-000000000001.jpg";

const FRAME_WIDTH: u32 = 320;
const FRAME_HEIGHT: u32 = 240;
/// Top-left red values the fake detector understands.
const NO_FACE: u8 = 0;
const ONE_FACE: u8 = 1;
const TWO_FACES: u8 = 2;
const FACE_OUTSIDE_ZONE: u8 = 3;

// ---------------------------------------------------------------------------
// Fake models
// ---------------------------------------------------------------------------

fn face(x: f32, y: f32, width: f32) -> FaceDetection {
    let height = width * 1.2;
    let p = |dx: f32, dy: f32| Point2::new(x + width * dx, y + height * dy);
    FaceDetection {
        bbox: BoundingBox::new(x, y, width, height),
        score: 0.9,
        landmarks: Landmarks5::from_array([
            p(0.3, 0.35),
            p(0.7, 0.35),
            p(0.5, 0.55),
            p(0.35, 0.75),
            p(0.65, 0.75),
        ]),
    }
}

fn centered_face() -> FaceDetection {
    face(110.0, 60.0, 100.0)
}

/// Reads the scenario from the frame's top-left pixel.
struct PixelCodedDetector;

impl FaceDetector for PixelCodedDetector {
    fn detect(&self, frame: &RgbFrame) -> Result<FaceDetections, DetectionError> {
        let code = frame.pixel(0, 0).map(|[r, _, _]| r).unwrap_or(NO_FACE);
        let faces = match code {
            ONE_FACE => vec![centered_face()],
            TWO_FACES => vec![centered_face(), face(60.0, 40.0, 80.0)],
            FACE_OUTSIDE_ZONE => vec![face(0.0, 60.0, 50.0)],
            _ => vec![],
        };
        Ok(FaceDetections::new(frame.width(), frame.height(), faces))
    }
}

struct FakeRecognizer {
    liveness: Result<f32, RecognitionError>,
    embedding: Embedding512,
    calls: AtomicUsize,
}

impl FakeRecognizer {
    fn new(liveness: f32, embedding: Embedding512) -> Arc<Self> {
        Arc::new(Self {
            liveness: Ok(liveness),
            embedding,
            calls: AtomicUsize::new(0),
        })
    }

    fn failing() -> Arc<Self> {
        Arc::new(Self {
            liveness: Err(RecognitionError::Runtime("simulated failure".into())),
            embedding: axis(0),
            calls: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl FaceRecognizer for FakeRecognizer {
    fn evaluate_liveness(&self, _crop: &AlignedCrop128) -> Result<LivenessScore, RecognitionError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        LivenessScore::new(self.liveness.clone()?, LIVENESS_MODEL)
    }

    fn extract_embedding(&self, _crop: &AlignedCrop112) -> Result<FaceEmbedding, RecognitionError> {
        Ok(FaceEmbedding::new(self.embedding.clone(), EMBEDDING_MODEL))
    }

    fn liveness_model_version(&self) -> &str {
        LIVENESS_MODEL
    }

    fn embedding_model_version(&self) -> &str {
        EMBEDDING_MODEL
    }
}

fn axis(index: usize) -> Embedding512 {
    let mut raw = vec![0.0f32; EMBEDDING_DIM];
    raw[index] = 1.0;
    Embedding512::from_model_output(&raw).unwrap()
}

fn engine(pool: &PgPool, recognizer: Arc<FakeRecognizer>) -> BiometricEngine {
    BiometricEngine::new(
        Arc::new(PixelCodedDetector),
        Verifier::new(recognizer, ScanEventLog::new(pool.clone())),
    )
}

fn png_frame(code: u8) -> Vec<u8> {
    let image = image::RgbImage::from_pixel(FRAME_WIDTH, FRAME_HEIGHT, image::Rgb([code, 40, 40]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn rgb_frame() -> RgbFrame {
    RgbFrame::from_raw(
        FRAME_WIDTH,
        FRAME_HEIGHT,
        vec![40; (FRAME_WIDTH * FRAME_HEIGHT * 3) as usize],
    )
    .unwrap()
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

struct Fixture {
    db: TestDb,
    state: AppState,
    addr: SocketAddr,
    server: JoinHandle<()>,
    guard_id: Uuid,
    kiosk: Uuid,
    kiosk_cookie: String,
    person: Uuid,
    recognizer: Option<Arc<FakeRecognizer>>,
}

impl Fixture {
    /// A `Kiosk` with a live `Kiosk` session, one consented `Person`
    /// enrolled along axis 0, and a 500 ms stability lock. `recognizer`
    /// `None` leaves the face models unloaded.
    async fn new(recognizer: Option<Arc<FakeRecognizer>>) -> Self {
        let db = TestDb::migrated().await;
        let pool = db.pool.clone();
        let guard_id = insert_operator(&pool, "guard.one", "guard", GUARD_PASSWORD).await;
        let kiosk: Uuid =
            sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ('Gate A') RETURNING id")
                .fetch_one(&pool)
                .await
                .unwrap();
        let kiosk_cookie = kiosk_session_cookie(&pool, guard_id, kiosk).await;
        let person = enrolled_person(&pool).await;
        sqlx::query("UPDATE institution_profile SET stability_lock_ms = $1 WHERE id = 1")
            .bind(LOCK_MS as i32)
            .execute(&pool)
            .await
            .unwrap();

        let mut state = AppState::new(pool.clone());
        if let Some(recognizer) = &recognizer {
            state = state.with_biometrics(engine(&pool, Arc::clone(recognizer)));
        }
        let dist = std::env::temp_dir().join("facerecog-scan-ws-tests-no-spa");
        let app = router(state.clone(), &dist);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        Self {
            db,
            state,
            addr,
            server,
            guard_id,
            kiosk,
            kiosk_cookie,
            person,
            recognizer,
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    fn recognizer_calls(&self) -> usize {
        self.recognizer.as_ref().map_or(0, |r| r.calls())
    }

    async fn connect(&self, cookie: Option<&str>) -> Result<Client, WsError> {
        let mut request = format!("ws://{}{SCAN_WS_PATH}", self.addr)
            .into_client_request()
            .unwrap();
        if let Some(cookie) = cookie {
            request
                .headers_mut()
                .insert(COOKIE, cookie.parse().unwrap());
        }
        let (ws, _) = tokio_tungstenite::connect_async(request).await?;
        Ok(Client { ws })
    }

    /// Connects with the `Kiosk` cookie and reads the `ready` message.
    async fn kiosk_client(&self) -> Client {
        let mut client = self.connect(Some(&self.kiosk_cookie)).await.unwrap();
        let ready = client.next_json().await;
        assert_eq!(ready["type"], "ready", "{ready}");
        assert_eq!(ready["kiosk_id"], json!(self.kiosk));
        assert_eq!(ready["stability_lock_ms"], json!(LOCK_MS));
        client
    }

    async fn set_setting(&self, column: &str, value: Value) {
        let sql = match column {
            "kiosk_photo_display" => {
                "UPDATE institution_profile SET kiosk_photo_display = ($1::text)::boolean WHERE id = 1"
            }
            "scan_cooldown_seconds" => {
                "UPDATE institution_profile SET scan_cooldown_seconds = ($1::text)::integer WHERE id = 1"
            }
            _ => panic!("unknown setting {column}"),
        };
        sqlx::query(sql)
            .bind(value.to_string())
            .execute(self.pool())
            .await
            .unwrap();
    }

    async fn cleanup(self) {
        self.server.abort();
        self.db.cleanup().await;
    }
}

/// A consented adult `Person` with PII that must never reach a `Kiosk`.
async fn enrolled_person(pool: &PgPool) -> Uuid {
    let born = NaiveDate::from_ymd_opt(Utc::now().year() - 31, 4, 17).unwrap();
    let person: Uuid = sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, middle_name, family_name, name_suffix,
                             sex, date_of_birth, contact_info, enrollment_photo_path)
         VALUES ('personnel', 'Ana', 'Reyes', 'Santos', 'Jr.', 'female', $1,
                 'user@example.com', $2)
         RETURNING id",
    )
    .bind(born)
    .bind(PHOTO_PATH)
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
        &FaceEmbedding::new(axis(0), EMBEDDING_MODEL),
        &StoreEmbeddingOptions::default(),
    )
    .await
    .unwrap();
    person
}

async fn count(pool: &PgPool, table: &str) -> i64 {
    let sql = match table {
        "attendance_records" => "SELECT count(*) FROM attendance_records",
        "scan_events" => "SELECT count(*) FROM scan_events",
        _ => panic!("unknown table {table}"),
    };
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

async fn dashboard_cookie(pool: &PgPool, operator_id: Uuid) -> String {
    let mut tx = pool.begin().await.unwrap();
    let new = session::create(&mut tx, operator_id, SessionKind::Dashboard)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let header = CookieSettings::default().set_cookie(&new.token, new.kind);
    header
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Client {
    async fn next_message(&mut self) -> Message {
        loop {
            let message = tokio::time::timeout(WAIT, self.ws.next())
                .await
                .expect("server answered in time")
                .expect("socket still open")
                .expect("socket read succeeds");
            if !matches!(message, Message::Ping(_) | Message::Pong(_)) {
                return message;
            }
        }
    }

    async fn next_json(&mut self) -> Value {
        match self.next_message().await {
            Message::Text(text) => serde_json::from_str(&text).unwrap(),
            other => panic!("expected a JSON text message, got {other:?}"),
        }
    }

    /// Sends one frame and returns its `tracking` reply.
    async fn frame(&mut self, code: u8) -> Value {
        self.ws
            .send(Message::Binary(png_frame(code).into()))
            .await
            .unwrap();
        let reply = self.next_json().await;
        assert_eq!(reply["type"], "tracking", "{reply}");
        reply
    }

    /// Sends `code` frames every [`FRAME_INTERVAL`] until one locks. Returns
    /// the `tracking` replies before the lock and the time from the first
    /// send to the lock.
    async fn hold_until_locked(&mut self, code: u8) -> (Vec<Value>, Duration) {
        let started = Instant::now();
        let mut before = Vec::new();
        for _ in 0..30 {
            let reply = self.frame(code).await;
            if reply["status"] == "locked" {
                return (before, started.elapsed());
            }
            before.push(reply);
            tokio::time::sleep(FRAME_INTERVAL).await;
        }
        panic!("no lock after 30 frames: {before:?}");
    }

    async fn expect_close(&mut self, code: CloseCode) {
        match self.next_message().await {
            Message::Close(Some(frame)) => assert_eq!(frame.code, code),
            other => panic!("expected a close frame, got {other:?}"),
        }
    }
}

fn keys(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

fn assert_steadying_from_zero(replies: &[Value]) {
    assert!(!replies.is_empty());
    assert_eq!(replies[0]["progress"], json!(0.0), "{replies:?}");
    let mut last = -1.0;
    for reply in replies {
        assert_eq!(reply["status"], "steadying", "{reply}");
        assert_eq!(reply["prompt"], "Hold still");
        let progress = reply["progress"].as_f64().unwrap();
        assert!(progress >= last && progress < 1.0, "{replies:?}");
        last = progress;
    }
}

// ---------------------------------------------------------------------------
// Handshake
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_004_nfr_002_scan_ws_refuses_missing_and_dashboard_sessions() {
    let f = Fixture::new(Some(FakeRecognizer::new(0.9, axis(0)))).await;

    let status = |err: WsError| match err {
        WsError::Http(response) => response.status().as_u16(),
        other => panic!("expected an HTTP refusal, got {other:?}"),
    };
    let missing = f.connect(None).await.err().expect("no session is refused");
    assert_eq!(status(missing), 401);

    let dashboard = dashboard_cookie(f.pool(), f.guard_id).await;
    let refused = f
        .connect(Some(&dashboard))
        .await
        .err()
        .expect("a dashboard session is refused");
    assert_eq!(status(refused), 403);

    // A plain GET with a `Kiosk` session still needs the upgrade headers.
    let app = router(f.state.clone(), &std::env::temp_dir());
    let (code, _, _) = send(
        &app,
        request(Method::GET, SCAN_WS_PATH, Some(&f.kiosk_cookie), None),
    )
    .await;
    assert!(
        code.is_client_error() && code != StatusCode::FORBIDDEN,
        "{code}"
    );

    f.cleanup().await;
}

#[tokio::test]
async fn fr_005_scan_ws_reports_unavailable_without_face_models() {
    let f = Fixture::new(None).await;
    let mut client = f.connect(Some(&f.kiosk_cookie)).await.unwrap();
    assert_eq!(
        client.next_json().await,
        json!({ "type": "unavailable", "prompt": UNAVAILABLE_PROMPT })
    );
    client.expect_close(CloseCode::Again).await;
    f.cleanup().await;
}

// ---------------------------------------------------------------------------
// Stability lock and multi-face guard (FR-004)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_004_steady_single_face_locks_after_stability_duration_and_verifies_once() {
    let f = Fixture::new(Some(FakeRecognizer::new(0.9, axis(0)))).await;
    let mut client = f.kiosk_client().await;

    let (before, elapsed) = client.hold_until_locked(ONE_FACE).await;
    assert!(
        elapsed >= Duration::from_millis(LOCK_MS),
        "locked after {elapsed:?}"
    );
    assert_steadying_from_zero(&before);
    // Nothing is verified before the lock.
    let result = client.next_json().await;
    assert_eq!(result["type"], "result");
    assert_eq!(result["outcome"], "checked_in", "{result}");
    assert_eq!(f.recognizer_calls(), 1);

    // Holding still after the lock does not verify again.
    for _ in 0..5 {
        let reply = client.frame(ONE_FACE).await;
        assert_eq!(reply["status"], "cooldown", "{reply}");
        assert_eq!(reply["progress"], json!(0.0));
    }
    assert_eq!(f.recognizer_calls(), 1);
    assert_eq!(count(f.pool(), "attendance_records").await, 1);
    f.cleanup().await;
}

#[tokio::test]
async fn fr_004_two_faces_pause_with_one_person_at_a_time_until_one_remains() {
    let f = Fixture::new(Some(FakeRecognizer::new(0.9, axis(0)))).await;
    let mut client = f.kiosk_client().await;

    for _ in 0..3 {
        assert_eq!(client.frame(ONE_FACE).await["status"], "steadying");
        tokio::time::sleep(FRAME_INTERVAL).await;
    }
    // Two faces in the zone pause locking for longer than the lock duration.
    let paused_at = Instant::now();
    while paused_at.elapsed() < Duration::from_millis(LOCK_MS * 2) {
        let reply = client.frame(TWO_FACES).await;
        assert_eq!(
            reply,
            json!({
                "type": "tracking",
                "status": "multi_face",
                "prompt": "One person at a time",
                "progress": 0.0,
                "faces": 2,
            })
        );
        tokio::time::sleep(FRAME_INTERVAL).await;
    }
    assert_eq!(f.recognizer_calls(), 0);

    // One face remains: the hold starts over from zero, then locks.
    let (before, elapsed) = client.hold_until_locked(ONE_FACE).await;
    assert_steadying_from_zero(&before);
    assert!(elapsed >= Duration::from_millis(LOCK_MS), "{elapsed:?}");
    assert_eq!(client.next_json().await["outcome"], "checked_in");
    assert_eq!(f.recognizer_calls(), 1);
    f.cleanup().await;
}

#[tokio::test]
async fn fr_004_leaving_the_zone_resets_the_stability_timer() {
    let f = Fixture::new(Some(FakeRecognizer::new(0.9, axis(0)))).await;
    let mut client = f.kiosk_client().await;

    let mut last_progress = 0.0;
    for _ in 0..4 {
        let reply = client.frame(ONE_FACE).await;
        assert_eq!(reply["status"], "steadying");
        last_progress = reply["progress"].as_f64().unwrap();
        tokio::time::sleep(FRAME_INTERVAL).await;
    }
    assert!(last_progress > 0.3, "{last_progress}");

    // The face moves out of the guided zone, then out of frame.
    let outside = client.frame(FACE_OUTSIDE_ZONE).await;
    assert_eq!(outside["status"], "align_face");
    assert_eq!(outside["prompt"], "Center your face in the guide");
    assert_eq!(outside["progress"], json!(0.0));
    assert_eq!(outside["faces"], 1);
    let empty = client.frame(NO_FACE).await;
    assert_eq!(empty["status"], "align_face");
    assert_eq!(empty["faces"], 0);

    // Back in the zone, the full lock duration must pass again.
    let (before, elapsed) = client.hold_until_locked(ONE_FACE).await;
    assert_steadying_from_zero(&before);
    assert!(elapsed >= Duration::from_millis(LOCK_MS), "{elapsed:?}");
    assert_eq!(client.next_json().await["outcome"], "checked_in");
    assert_eq!(f.recognizer_calls(), 1);
    f.cleanup().await;
}

#[tokio::test]
async fn fr_004_undecodable_frames_are_rejected_and_reset_the_timer() {
    let f = Fixture::new(Some(FakeRecognizer::new(0.9, axis(0)))).await;
    let mut client = f.kiosk_client().await;

    client.frame(ONE_FACE).await;
    client
        .ws
        .send(Message::Binary(b"not an image".to_vec().into()))
        .await
        .unwrap();
    let rejected = client.next_json().await;
    assert_eq!(rejected["type"], "frame_rejected");
    assert_eq!(rejected["reason"], "invalid_image");
    client.ws.send(Message::Text("hello".into())).await.unwrap();
    assert_eq!(client.next_json().await["reason"], "unsupported_message");
    assert_eq!(client.frame(ONE_FACE).await["progress"], json!(0.0));
    f.cleanup().await;
}

#[tokio::test]
async fn fr_004_nfr_002_revoked_session_ends_the_stream_before_verification() {
    let f = Fixture::new(Some(FakeRecognizer::new(0.9, axis(0)))).await;
    let mut client = f.kiosk_client().await;
    client.frame(ONE_FACE).await;

    sqlx::query("UPDATE sessions SET revoked_at = now() WHERE kiosk_id = $1")
        .bind(f.kiosk)
        .execute(f.pool())
        .await
        .unwrap();
    let (_, _) = client.hold_until_locked(ONE_FACE).await;
    assert_eq!(
        client.next_json().await,
        json!({ "type": "session_ended", "prompt": "Kiosk session ended \u{2014} see Guard" })
    );
    client
        .expect_close(CloseCode::from(SESSION_ENDED_CLOSE_CODE))
        .await;
    assert_eq!(f.recognizer_calls(), 0);
    assert_eq!(count(f.pool(), "attendance_records").await, 0);
    f.cleanup().await;
}

// ---------------------------------------------------------------------------
// Privacy-first confirmation and Guard Undo (FR-006, NFR-003)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_006_nfr_003_confirmation_shows_only_name_status_time_photo_and_undo() {
    let f = Fixture::new(Some(FakeRecognizer::new(0.9, axis(0)))).await;
    let mut client = f.kiosk_client().await;

    client.hold_until_locked(ONE_FACE).await;
    let result = client.next_json().await;
    assert_eq!(
        keys(&result),
        BTreeSet::from([
            "type",
            "outcome",
            "prompt",
            "full_name",
            "recorded_at",
            "attendance_date",
            "photo_path",
            "undo",
            "guard_notice",
        ]),
        "{result}"
    );
    assert_eq!(result["outcome"], "checked_in");
    assert_eq!(result["prompt"], "Checked in");
    assert_eq!(result["full_name"], "Ana Reyes Santos Jr.");
    assert_eq!(result["photo_path"], PHOTO_PATH);
    assert_eq!(result["guard_notice"], Value::Null);

    // No PII beyond the name and photo, and no internal IDs.
    let text = result.to_string();
    let born: NaiveDate = sqlx::query_scalar("SELECT date_of_birth FROM people WHERE id = $1")
        .bind(f.person)
        .fetch_one(f.pool())
        .await
        .unwrap();
    for forbidden in [
        born.to_string(),
        "user@example.com".to_owned(),
        "female".to_owned(),
        f.person.to_string(),
        "lrn".to_owned(),
        "date_of_birth".to_owned(),
        "contact".to_owned(),
        "person_id".to_owned(),
        "record_id".to_owned(),
    ] {
        assert!(!text.contains(&forbidden), "{forbidden} leaked: {text}");
    }

    // The 30-second Undo window works through the Guard Undo endpoint.
    let undo = &result["undo"];
    assert_eq!(
        keys(undo),
        BTreeSet::from(["undo_token", "action", "expires_at"])
    );
    assert_eq!(undo["action"], "check_in");
    let token = undo["undo_token"].as_str().unwrap();
    assert_eq!(token.len(), 32);
    let recorded_at: DateTime<Utc> = result["recorded_at"].as_str().unwrap().parse().unwrap();
    let expires_at: DateTime<Utc> = undo["expires_at"].as_str().unwrap().parse().unwrap();
    let window = (expires_at - recorded_at).num_milliseconds();
    assert!((29_000..=31_000).contains(&window), "{window} ms");

    let app = router(f.state.clone(), &std::env::temp_dir());
    let (status, _, body) = send(
        &app,
        request(
            Method::POST,
            "/api/kiosks/current/undo",
            Some(&f.kiosk_cookie),
            Some(json!({ "undo_token": token, "reason": "accidental_scan" })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "voided");

    // With the Admin photo toggle off, the card has no photo.
    f.set_setting("kiosk_photo_display", json!(false)).await;
    assert_eq!(client.frame(NO_FACE).await["status"], "align_face");
    client.hold_until_locked(ONE_FACE).await;
    let result = client.next_json().await;
    assert_eq!(result["outcome"], "checked_in", "{result}");
    assert_eq!(result["full_name"], "Ana Reyes Santos Jr.");
    assert_eq!(result["photo_path"], Value::Null);
    f.cleanup().await;
}

#[tokio::test]
async fn fr_007_check_out_after_cooldown_confirms_with_its_own_undo() {
    let f = Fixture::new(Some(FakeRecognizer::new(0.9, axis(0)))).await;
    f.set_setting("scan_cooldown_seconds", json!(1)).await;
    let mut client = f.kiosk_client().await;

    client.hold_until_locked(ONE_FACE).await;
    assert_eq!(client.next_json().await["outcome"], "checked_in");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(client.frame(NO_FACE).await["status"], "align_face");
    client.hold_until_locked(ONE_FACE).await;
    let result = client.next_json().await;
    assert_eq!(result["outcome"], "checked_out", "{result}");
    assert_eq!(result["prompt"], "Checked out");
    assert_eq!(result["undo"]["action"], "check_out");
    assert_eq!(count(f.pool(), "attendance_records").await, 1);
    f.cleanup().await;
}

// ---------------------------------------------------------------------------
// Rejections, spoof alerts, and failures (FR-005, FR-007, FR-008)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_005_fr_008_spoof_shows_non_accusing_prompt_and_pushes_spoof_alert() {
    let f = Fixture::new(Some(FakeRecognizer::new(0.1, axis(0)))).await;
    let mut alerts = f.state.realtime.subscribe();
    let mut client = f.kiosk_client().await;

    client.hold_until_locked(ONE_FACE).await;
    assert_eq!(
        client.next_json().await,
        json!({
            "type": "result",
            "outcome": "spoof_detected",
            "prompt": "Verification failed \u{2014} adjust lighting or see Guard",
        })
    );
    assert_eq!(
        SPOOF_PROMPT,
        "Verification failed \u{2014} adjust lighting or see Guard"
    );

    let alert = match tokio::time::timeout(WAIT, alerts.recv()).await {
        Ok(Received::Event(published)) => match &published.envelope.event {
            RealtimeEvent::SpoofAlert(alert) => alert.clone(),
            other => panic!("expected a spoof alert, got {other:?}"),
        },
        other => panic!("expected a spoof alert, got {other:?}"),
    };
    assert_eq!(alert.kiosk_id, f.kiosk);
    assert_eq!(alert.kiosk_name, "Gate A");
    let spoof_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM scan_events WHERE event_type = 'spoof_detected' AND id = $1",
    )
    .bind(alert.scan_event_id)
    .fetch_one(f.pool())
    .await
    .unwrap();
    assert_eq!(spoof_events, 1);
    assert_eq!(count(f.pool(), "attendance_records").await, 0);
    f.cleanup().await;
}

/// The post-lock pipeline for one recognizer, sharing the fixture's bus
/// and Undo store.
fn pipeline(f: &Fixture, recognizer: Arc<FakeRecognizer>) -> ScanPipeline {
    ScanPipeline::new(
        f.pool().clone(),
        f.state.realtime.clone(),
        f.state.undo_tokens.clone(),
        Verifier::new(recognizer, ScanEventLog::new(f.pool().clone())),
    )
}

#[tokio::test]
async fn fr_005_fr_007_rejections_return_exact_prompts_and_write_nothing() {
    let f = Fixture::new(None).await;
    let frame = rgb_frame();
    let locked = centered_face();

    // No consented match: unknown face.
    let unknown = pipeline(&f, FakeRecognizer::new(0.9, axis(1)))
        .process_locked_face(f.kiosk, &frame, &locked)
        .await;
    assert_eq!(unknown.outcome, ScanResultKind::UnknownFace);
    assert_eq!(unknown.prompt, UNKNOWN_FACE_PROMPT);
    assert_eq!(unknown.prompt, "Not recognized \u{2014} see Guard");
    assert!(unknown.confirmation.is_none());

    // Dedicated Check-Out with no open session (mode mismatch).
    sqlx::query("UPDATE kiosks SET mode = 'check_out' WHERE id = $1")
        .bind(f.kiosk)
        .execute(f.pool())
        .await
        .unwrap();
    let matcher = pipeline(&f, FakeRecognizer::new(0.9, axis(0)));
    let no_check_in = matcher.process_locked_face(f.kiosk, &frame, &locked).await;
    assert_eq!(no_check_in.outcome, ScanResultKind::NoActiveCheckIn);
    assert_eq!(
        no_check_in.prompt,
        "No active check-in found \u{2014} see Guard"
    );
    assert!(no_check_in.confirmation.is_none());
    assert_eq!(count(f.pool(), "attendance_records").await, 0);

    // A check-in, then an immediate repeat inside the cooldown.
    sqlx::query("UPDATE kiosks SET mode = 'auto' WHERE id = $1")
        .bind(f.kiosk)
        .execute(f.pool())
        .await
        .unwrap();
    let checked_in = matcher.process_locked_face(f.kiosk, &frame, &locked).await;
    assert_eq!(checked_in.outcome, ScanResultKind::CheckedIn);
    let cooldown = matcher.process_locked_face(f.kiosk, &frame, &locked).await;
    assert_eq!(cooldown.outcome, ScanResultKind::Cooldown);
    assert_eq!(cooldown.prompt, "Already recorded just now");
    assert!(cooldown.confirmation.is_none());
    assert_eq!(count(f.pool(), "attendance_records").await, 1);
    assert_eq!(f.state.undo_tokens.len(), 1);

    // Archived or inactive Person.
    sqlx::query("UPDATE people SET status = 'inactive' WHERE id = $1")
        .bind(f.person)
        .execute(f.pool())
        .await
        .unwrap();
    let inactive = matcher.process_locked_face(f.kiosk, &frame, &locked).await;
    assert_eq!(inactive.outcome, ScanResultKind::InactivePerson);
    assert_eq!(inactive.prompt, INACTIVE_PERSON_PROMPT);
    assert_eq!(inactive.prompt, "Not currently enrolled \u{2014} see Guard");
    assert_eq!(count(f.pool(), "attendance_records").await, 1);
    f.cleanup().await;
}

#[tokio::test]
async fn fr_005_inference_and_database_failures_roll_back_with_retry_prompt() {
    let f = Fixture::new(None).await;
    let frame = rgb_frame();
    let locked = centered_face();

    // ONNX inference fails: nothing is written.
    let failed = pipeline(&f, FakeRecognizer::failing())
        .process_locked_face(f.kiosk, &frame, &locked)
        .await;
    assert_eq!(failed.outcome, ScanResultKind::Failed);
    assert_eq!(failed.prompt, RETRY_PROMPT);
    assert!(failed.confirmation.is_none());
    assert_eq!(count(f.pool(), "scan_events").await, 0);

    // A locked face that cannot be cropped is a safe retry too.
    let broken = face(f32::NAN, 60.0, 100.0);
    let failed = pipeline(&f, FakeRecognizer::new(0.9, axis(0)))
        .process_locked_face(f.kiosk, &frame, &broken)
        .await;
    assert_eq!(failed.outcome, ScanResultKind::Failed);
    assert_eq!(count(f.pool(), "attendance_records").await, 0);

    // The attendance transaction fails after the match: it rolls back.
    sqlx::query("UPDATE kiosks SET is_active = FALSE WHERE id = $1")
        .bind(f.kiosk)
        .execute(f.pool())
        .await
        .unwrap();
    let failed = pipeline(&f, FakeRecognizer::new(0.9, axis(0)))
        .process_locked_face(f.kiosk, &frame, &locked)
        .await;
    assert_eq!(failed.outcome, ScanResultKind::Failed);
    assert_eq!(count(f.pool(), "attendance_records").await, 0);
    assert!(f.state.undo_tokens.is_empty());

    f.cleanup().await;
}
