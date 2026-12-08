//! Biometric `Kiosk` scan WebSocket (`T24`, `FR-004` to `FR-008`,
//! `NFR-003`).
//!
//! # Route
//!
//! `GET /api/kiosks/current/scan/ws` ([`SCAN_WS_PATH`]), upgraded to a
//! WebSocket. The browser sends its `Kiosk` session cookie with the
//! handshake. Without a live session the handshake answers HTTP 401
//! `unauthorized`, and a dashboard session answers HTTP 403 `forbidden`.
//! The cookie is `SameSite=Strict`, so a cross-site page cannot open the
//! socket with it.
//!
//! # Client to server
//!
//! Binary messages only. Each one is a single camera frame, JPEG or PNG
//! encoded, at most [`MAX_FRAME_BYTES`] bytes and
//! [`MAX_FRAME_DIMENSION`](crate::recognition::MAX_FRAME_DIMENSION) pixels
//! per side. A larger message closes the socket. Send the next frame
//! only after the server has answered the previous one with `tracking` (and
//! `result`, when the frame locked), so frames never queue up behind a
//! verification. Text messages are answered with `frame_rejected` and
//! otherwise ignored.
//!
//! # Server to client
//!
//! JSON text messages tagged by `type` ([`ServerMessage`]):
//!
//! - `ready`, once after the upgrade:
//!   `{"type":"ready","kiosk_id","mode":"auto|check_in|check_out",
//!   "stability_lock_ms":750,"zone":{"left","top","right","bottom"},
//!   "max_frame_bytes"}`. `zone` is the guided alignment zone as fractions
//!   of the frame.
//! - `tracking`, exactly once per frame:
//!   `{"type":"tracking","status","prompt","progress","faces"}`. `status` is
//!   `align_face`, `move_closer`, `multi_face`, `steadying`, `locked`, or
//!   `cooldown` (see [`StabilityStatus`]). `prompt` is the text to show, or
//!   `null`. `progress` is the stability lock progress from `0.0` to `1.0`.
//!   `faces` counts every face `YuNet` found in the frame.
//! - `result`, once after each `locked` frame ([`ScanResult`]):
//!   `{"type":"result","outcome","prompt", ...}`. `outcome` is one of
//!   `checked_in`, `checked_out`, `cooldown`, `no_active_check_in`,
//!   `spoof_detected`, `unknown_face`, `inactive_person`, or `failed`. Only
//!   `checked_in` and `checked_out` add the confirmation fields
//!   ([`Confirmation`]): `full_name`, `recorded_at`, `attendance_date`,
//!   `photo_path` (`null` unless the `Admin` photo toggle is on), `undo`
//!   (`{"undo_token","action","expires_at"}` for
//!   `POST /api/kiosks/current/undo`, or `null`), and `guard_notice`
//!   (`{"notice":"missed_checkout_marked","message"}` or `null`). No
//!   result ever carries an `LRN`, date of birth, sex, contact information,
//!   or internal `Person` ID (`NFR-003`).
//! - `frame_rejected`: `{"type":"frame_rejected","reason","prompt"}` with
//!   `reason` `invalid_image`, `detection_failed`, or `unsupported_message`.
//!   The stability timer resets.
//! - `unavailable`: `{"type":"unavailable","prompt"}` when the face models
//!   are not loaded. The server then closes with code 1013 (try again
//!   later).
//! - `session_ended`: `{"type":"session_ended","prompt"}` when the `Kiosk`
//!   session was revoked, expired, or its `Kiosk` deactivated. The server
//!   then closes with code [`SESSION_ENDED_CLOSE_CODE`]. The session is
//!   checked again every [`SESSION_RECHECK_INTERVAL`] and before every
//!   verification.
//!
//! # Post-lock pipeline
//!
//! [`ScanPipeline::process_locked_face`] runs one locked face through `T14`
//! verification and, on a match, the `T16` `Attendance Record` write and the
//! `T17` Undo window. `T25` benchmarks call it directly. Decoding and `YuNet`
//! run on a blocking thread, and so does verification inference.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use super::{KioskMode, control, parse_mode};
use crate::app::AppState;
use crate::attendance::{
    self, AttendanceError, COOLDOWN_MESSAGE, GuardNotice, NO_ACTIVE_CHECK_IN_MESSAGE, ScanOutcome,
    ScanRequest, UndoAction, UndoToken, UndoTokenStore,
};
use crate::auth::session::{self, SessionToken};
use crate::auth::{AuthSession, SessionKind};
use crate::error::AppError;
use crate::realtime::RealtimeBus;
use crate::recognition::{
    AlignError, AlignmentZone, FaceDetection, FaceDetections, FaceDetector, RgbFrame,
    StabilityConfig, StabilityStatus, StabilityTracker, VerificationError, VerificationInput,
    VerificationOutcome, VerificationThresholds, Verifier, decode_image_bytes,
};
use crate::settings::kiosk_settings::{self, KioskSettings};

/// Path of the `Kiosk` scan WebSocket.
pub const SCAN_WS_PATH: &str = "/api/kiosks/current/scan/ws";
/// Largest accepted frame message, in bytes.
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
/// How often a streaming socket re-checks its `Kiosk` session and reloads
/// the stability settings.
pub const SESSION_RECHECK_INTERVAL: Duration = Duration::from_secs(15);
/// Close code sent after `session_ended`.
pub const SESSION_ENDED_CLOSE_CODE: u16 = 4401;

/// Prompt after a successful check-in.
pub const CHECKED_IN_PROMPT: &str = "Checked in";
/// Prompt after a successful check-out.
pub const CHECKED_OUT_PROMPT: &str = "Checked out";
/// Non-accusing prompt for a spoof (FR-005).
pub const SPOOF_PROMPT: &str = "Verification failed \u{2014} adjust lighting or see Guard";
/// Prompt for a face with no consented match (FR-005).
pub const UNKNOWN_FACE_PROMPT: &str = "Not recognized \u{2014} see Guard";
/// Prompt for an archived or inactive `Person` (FR-005).
pub const INACTIVE_PERSON_PROMPT: &str = "Not currently enrolled \u{2014} see Guard";
/// Prompt when inference or the database failed and nothing was written
/// (FR-005).
pub const RETRY_PROMPT: &str = "Could not complete the scan \u{2014} try again or see Guard";
/// Prompt for a frame the server could not read.
pub const FRAME_REJECTED_PROMPT: &str = "Camera image could not be read \u{2014} try again";
/// Prompt when the face models are not loaded.
pub const UNAVAILABLE_PROMPT: &str =
    "Face scanning is unavailable \u{2014} see Guard for Manual Check-In";
/// Prompt when the `Kiosk` session ended.
pub const SESSION_ENDED_PROMPT: &str = "Kiosk session ended \u{2014} see Guard";

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// Every JSON message the server sends. See the [module docs](self).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Ready {
        kiosk_id: Uuid,
        mode: KioskMode,
        stability_lock_ms: u64,
        zone: AlignmentZone,
        max_frame_bytes: usize,
    },
    Tracking {
        status: &'static str,
        prompt: Option<&'static str>,
        progress: f32,
        faces: usize,
    },
    Result(ScanResult),
    FrameRejected {
        reason: FrameRejection,
        prompt: &'static str,
    },
    Unavailable {
        prompt: &'static str,
    },
    SessionEnded {
        prompt: &'static str,
    },
}

impl ServerMessage {
    fn tracking(status: &StabilityStatus, faces: usize) -> Self {
        Self::Tracking {
            status: status.name(),
            prompt: status.prompt(),
            progress: status.progress(),
            faces,
        }
    }

    fn frame_rejected(reason: FrameRejection) -> Self {
        let prompt = match reason {
            FrameRejection::DetectionFailed => RETRY_PROMPT,
            FrameRejection::InvalidImage | FrameRejection::UnsupportedMessage => {
                FRAME_REJECTED_PROMPT
            }
        };
        Self::FrameRejected { reason, prompt }
    }
}

/// Why a client message produced no tracking update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameRejection {
    /// Not a decodable JPEG or PNG within the size limits.
    InvalidImage,
    /// `YuNet` failed on the frame.
    DetectionFailed,
    /// A text message, which the socket does not accept.
    UnsupportedMessage,
}

/// The outcome of one locked face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanResultKind {
    CheckedIn,
    CheckedOut,
    /// Inside the per-person cooldown. Nothing was written.
    Cooldown,
    /// Dedicated `Check-Out` with no open session. Nothing was written.
    NoActiveCheckIn,
    SpoofDetected,
    UnknownFace,
    InactivePerson,
    /// Inference or the database failed. Nothing was written.
    Failed,
}

/// The `result` message for one locked face. Only a recorded scan carries
/// a [`Confirmation`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScanResult {
    pub outcome: ScanResultKind,
    pub prompt: &'static str,
    #[serde(flatten)]
    pub confirmation: Option<Confirmation>,
}

impl ScanResult {
    /// A result with a prompt and no confirmation.
    pub fn prompt_only(outcome: ScanResultKind) -> Self {
        let prompt = match outcome {
            ScanResultKind::CheckedIn => CHECKED_IN_PROMPT,
            ScanResultKind::CheckedOut => CHECKED_OUT_PROMPT,
            ScanResultKind::Cooldown => COOLDOWN_MESSAGE,
            ScanResultKind::NoActiveCheckIn => NO_ACTIVE_CHECK_IN_MESSAGE,
            ScanResultKind::SpoofDetected => SPOOF_PROMPT,
            ScanResultKind::UnknownFace => UNKNOWN_FACE_PROMPT,
            ScanResultKind::InactivePerson => INACTIVE_PERSON_PROMPT,
            ScanResultKind::Failed => RETRY_PROMPT,
        };
        Self {
            outcome,
            prompt,
            confirmation: None,
        }
    }

    /// Whether the scan wrote an `Attendance Record`.
    pub fn is_recorded(&self) -> bool {
        matches!(
            self.outcome,
            ScanResultKind::CheckedIn | ScanResultKind::CheckedOut
        )
    }
}

/// The privacy-first confirmation card (FR-006, NFR-003). It holds only
/// what the public `Kiosk` screen may show.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Confirmation {
    /// Given, middle, and family name with any suffix.
    pub full_name: String,
    /// The check-in or check-out time.
    pub recorded_at: DateTime<Utc>,
    /// Operational day of the session.
    pub attendance_date: NaiveDate,
    /// Relative media path of the enrollment photo. `None` unless the
    /// `Admin` photo toggle is on and the `Person` has a photo.
    pub photo_path: Option<String>,
    /// The Guard Undo window, or `None` if it could not be opened.
    pub undo: Option<KioskUndo>,
    pub guard_notice: Option<KioskGuardNotice>,
}

/// The Guard Undo window as the `Kiosk` needs it. The token is the only
/// thing `POST /api/kiosks/current/undo` needs besides the reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct KioskUndo {
    pub undo_token: UndoToken,
    pub action: UndoAction,
    pub expires_at: DateTime<Utc>,
}

/// A Guard notice without record details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct KioskGuardNotice {
    /// Always `missed_checkout_marked` for now.
    pub notice: &'static str,
    pub message: &'static str,
}

impl From<GuardNotice> for KioskGuardNotice {
    fn from(notice: GuardNotice) -> Self {
        match notice {
            GuardNotice::MissedCheckoutMarked { .. } => Self {
                notice: "missed_checkout_marked",
                message: notice.message(),
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Post-lock pipeline
// ---------------------------------------------------------------------------

/// Why a locked face could not be processed. Logged, never sent.
#[derive(Debug, thiserror::Error)]
enum ScanError {
    #[error("loading kiosk settings: {0}")]
    Settings(sqlx::Error),
    #[error("cropping the locked face: {0}")]
    Align(#[from] AlignError),
    #[error(transparent)]
    Verification(#[from] VerificationError),
    #[error("recording attendance: {0}")]
    Attendance(#[from] AttendanceError),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("kiosk is missing or inactive")]
    KioskInactive,
    #[error(transparent)]
    App(#[from] AppError),
}

/// Runs one locked face from verification to the Undo window. Cheap to
/// clone. One per process is enough.
#[derive(Clone)]
pub struct ScanPipeline {
    pool: PgPool,
    realtime: RealtimeBus,
    undo_tokens: UndoTokenStore,
    verifier: Verifier,
}

impl std::fmt::Debug for ScanPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScanPipeline")
            .field("verifier", &self.verifier)
            .finish_non_exhaustive()
    }
}

impl ScanPipeline {
    pub fn new(
        pool: PgPool,
        realtime: RealtimeBus,
        undo_tokens: UndoTokenStore,
        verifier: Verifier,
    ) -> Self {
        Self {
            pool,
            realtime,
            undo_tokens,
            verifier,
        }
    }

    /// The pipeline over the app's shared pool, bus, Undo store, and
    /// verifier. `None` when the face models are not loaded.
    pub fn from_state(state: &AppState) -> Option<Self> {
        let engine = state.biometrics.as_ref()?;
        Some(Self::new(
            state.pool.clone(),
            state.realtime.clone(),
            state.undo_tokens.clone(),
            engine.verifier.clone(),
        ))
    }

    /// Verifies `face` in `frame` for `kiosk_id` and, on a match, records
    /// the scan and opens its Undo window:
    ///
    /// 1. Loads the `Kiosk` settings (thresholds, photo toggle, Undo
    ///    window).
    /// 2. Runs `facenox`, `AuraFace`, and the HNSW lookup through
    ///    [`Verifier::verify`]. A spoof with a new `Scan Event` pushes a live
    ///    `spoof_alert`.
    /// 3. On a match, in one transaction: reads the `Kiosk` mode (before the
    ///    `Person` lock, and without locking the `kiosks` row), records the
    ///    scan, and reads the name and photo path. Then it commits, pushes
    ///    `attendance_updated`, and opens the Undo window.
    ///
    /// Never fails: an inference or database error rolls back, is logged
    /// with the `Kiosk` ID only, and returns [`ScanResultKind::Failed`].
    pub async fn process_locked_face(
        &self,
        kiosk_id: Uuid,
        frame: &RgbFrame,
        face: &FaceDetection,
    ) -> ScanResult {
        match self.try_process(kiosk_id, frame, face).await {
            Ok(result) => result,
            Err(err) => {
                tracing::error!(%kiosk_id, error = %err, "kiosk scan failed and was rolled back");
                ScanResult::prompt_only(ScanResultKind::Failed)
            }
        }
    }

    async fn try_process(
        &self,
        kiosk_id: Uuid,
        frame: &RgbFrame,
        face: &FaceDetection,
    ) -> Result<ScanResult, ScanError> {
        let settings = load_settings(&self.pool)
            .await
            .map_err(ScanError::Settings)?;
        let input = VerificationInput::from_detection(kiosk_id, frame, face)?;
        let outcome = self
            .verifier
            .verify(input, VerificationThresholds::from_settings(&settings))
            .await?;

        match outcome {
            VerificationOutcome::SpoofDetected(spoof) => {
                if let Some(scan_event_id) = spoof.scan_event_id {
                    self.realtime
                        .publish_spoof_alert(&self.pool, scan_event_id)
                        .await;
                }
                Ok(ScanResult::prompt_only(ScanResultKind::SpoofDetected))
            }
            VerificationOutcome::UnknownFace(_) => {
                Ok(ScanResult::prompt_only(ScanResultKind::UnknownFace))
            }
            VerificationOutcome::InactivePerson(_) => {
                Ok(ScanResult::prompt_only(ScanResultKind::InactivePerson))
            }
            VerificationOutcome::Matched(matched) => {
                self.record(kiosk_id, matched.person_id, &settings).await
            }
        }
    }

    async fn record(
        &self,
        kiosk_id: Uuid,
        person_id: Uuid,
        settings: &KioskSettings,
    ) -> Result<ScanResult, ScanError> {
        let mut tx = self.pool.begin().await?;
        // Read the mode before `record_scan_in` takes the `Person` lock, and
        // never lock the `kiosks` row here: Guard Undo locks `kiosks` first,
        // then the `Person`.
        let mode: Option<String> =
            sqlx::query_scalar("SELECT mode FROM kiosks WHERE id = $1 AND is_active")
                .bind(kiosk_id)
                .fetch_optional(&mut *tx)
                .await?;
        let mode = parse_mode(&mode.ok_or(ScanError::KioskInactive)?)?;

        let request = ScanRequest {
            person_id,
            kiosk_id,
            mode,
            scanned_at: Utc::now(),
        };
        let outcome = match attendance::record_scan_in(&mut tx, &request).await {
            Ok(outcome) => outcome,
            // Archived or deactivated after the match.
            Err(AttendanceError::PersonNotActive) => {
                tx.rollback().await?;
                return Ok(ScanResult::prompt_only(ScanResultKind::InactivePerson));
            }
            Err(err) => return Err(err.into()),
        };

        let (kind, session, guard_notice) = match outcome {
            ScanOutcome::CheckedIn {
                session,
                guard_notice,
            } => (ScanResultKind::CheckedIn, session, guard_notice),
            ScanOutcome::CheckedOut { session } => (ScanResultKind::CheckedOut, session, None),
            ScanOutcome::Cooldown { .. } => {
                tx.rollback().await?;
                return Ok(ScanResult::prompt_only(ScanResultKind::Cooldown));
            }
            ScanOutcome::NoActiveCheckIn => {
                tx.rollback().await?;
                return Ok(ScanResult::prompt_only(ScanResultKind::NoActiveCheckIn));
            }
        };

        let display = DisplayPerson::load(&mut tx, person_id).await?;
        tx.commit().await?;
        attendance::publish_outcome(&self.realtime, &self.pool, &outcome).await;

        let window = TimeDelta::seconds(i64::from(settings.undo_window_seconds));
        let undo = match self
            .undo_tokens
            .issue_for_outcome(kiosk_id, &outcome, Utc::now(), window)
        {
            Ok(grant) => grant.map(|grant| KioskUndo {
                undo_token: grant.token,
                action: grant.action,
                expires_at: grant.expires_at,
            }),
            Err(err) => {
                tracing::error!(%kiosk_id, error = %err, "could not open the Guard Undo window");
                None
            }
        };

        let recorded_at = session.time_out.unwrap_or(session.time_in);
        Ok(ScanResult {
            outcome: kind,
            prompt: ScanResult::prompt_only(kind).prompt,
            confirmation: Some(Confirmation {
                full_name: display.full_name(),
                recorded_at,
                attendance_date: session.attendance_date,
                photo_path: display
                    .enrollment_photo_path
                    .filter(|_| settings.kiosk_photo_display),
                undo,
                guard_notice: guard_notice.map(KioskGuardNotice::from),
            }),
        })
    }
}

async fn load_settings(pool: &PgPool) -> Result<KioskSettings, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    Ok(kiosk_settings::load(&mut conn).await?.settings)
}

/// The only `Person` columns a `Kiosk` confirmation reads (NFR-003).
#[derive(Debug, sqlx::FromRow)]
struct DisplayPerson {
    given_name: String,
    middle_name: Option<String>,
    family_name: String,
    name_suffix: Option<String>,
    enrollment_photo_path: Option<String>,
}

impl DisplayPerson {
    async fn load(conn: &mut sqlx::PgConnection, person_id: Uuid) -> Result<Self, sqlx::Error> {
        sqlx::query_as(
            "SELECT given_name, middle_name, family_name, name_suffix, enrollment_photo_path
             FROM people WHERE id = $1",
        )
        .bind(person_id)
        .fetch_one(&mut *conn)
        .await
    }

    fn full_name(&self) -> String {
        [
            Some(self.given_name.as_str()),
            self.middle_name.as_deref(),
            Some(self.family_name.as_str()),
            self.name_suffix.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
    }
}

// ---------------------------------------------------------------------------
// WebSocket
// ---------------------------------------------------------------------------

/// `GET /api/kiosks/current/scan/ws`. Authenticates before the upgrade.
pub async fn scan_ws(
    State(state): State<AppState>,
    session: AuthSession,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, AppError> {
    let kiosk_id = control::kiosk_of(&session)?;
    let token = state
        .cookies
        .token_from_headers(&headers)
        .ok_or(AppError::Unauthorized)?;
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(rejection) => return Ok(rejection.into_response()),
    };

    let stream = ScanStream {
        pool: state.pool.clone(),
        token,
        kiosk_id,
        engine: state.biometrics.as_ref().and_then(|engine| {
            ScanPipeline::from_state(&state)
                .map(|pipeline| (Arc::clone(&engine.detector), pipeline))
        }),
    };
    Ok(upgrade
        .max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| stream.run(socket)))
}

/// One `Kiosk`'s scan stream.
struct ScanStream {
    pool: PgPool,
    token: SessionToken,
    kiosk_id: Uuid,
    engine: Option<(Arc<dyn FaceDetector>, ScanPipeline)>,
}

/// Why the stream stopped early.
enum Stop {
    /// The client went away or a send failed.
    Disconnected,
    /// The `Kiosk` session is no longer live.
    SessionEnded,
}

impl ScanStream {
    async fn run(self, mut socket: WebSocket) {
        let Some((detector, pipeline)) = self.engine.clone() else {
            let message = ServerMessage::Unavailable {
                prompt: UNAVAILABLE_PROMPT,
            };
            if send(&mut socket, &message).await.is_ok() {
                close(&mut socket, close_code::AGAIN, "face models not loaded").await;
            }
            return;
        };

        let settings = load_settings(&self.pool).await.ok();
        let config = settings
            .as_ref()
            .map(StabilityConfig::from_settings)
            .unwrap_or_default();
        let mode = self.current_mode().await.unwrap_or(KioskMode::Auto);
        let ready = ServerMessage::Ready {
            kiosk_id: self.kiosk_id,
            mode,
            stability_lock_ms: u64::try_from(config.lock_duration.as_millis()).unwrap_or(750),
            zone: config.zone,
            max_frame_bytes: MAX_FRAME_BYTES,
        };
        if send(&mut socket, &ready).await.is_err() {
            return;
        }

        let mut tracker = StabilityTracker::new(config);
        let mut last_check = Instant::now();
        let stop = loop {
            let Some(Ok(message)) = socket.recv().await else {
                break Stop::Disconnected;
            };
            let bytes = match message {
                Message::Binary(bytes) => bytes,
                Message::Text(_) => {
                    let rejected =
                        ServerMessage::frame_rejected(FrameRejection::UnsupportedMessage);
                    if send(&mut socket, &rejected).await.is_err() {
                        break Stop::Disconnected;
                    }
                    continue;
                }
                Message::Close(_) => break Stop::Disconnected,
                Message::Ping(_) | Message::Pong(_) => continue,
            };
            let received_at = Instant::now();

            if received_at.duration_since(last_check) >= SESSION_RECHECK_INTERVAL {
                if !self.session_is_live().await {
                    break Stop::SessionEnded;
                }
                if let Ok(settings) = load_settings(&self.pool).await {
                    tracker.set_config(StabilityConfig::from_settings(&settings));
                }
                last_check = received_at;
            }

            let detector = Arc::clone(&detector);
            let detected = tokio::task::spawn_blocking(move || detect(detector.as_ref(), &bytes))
                .await
                .unwrap_or(Err(FrameRejection::DetectionFailed));
            let (frame, detections) = match detected {
                Ok(found) => found,
                Err(reason) => {
                    tracker.reset();
                    if send(&mut socket, &ServerMessage::frame_rejected(reason))
                        .await
                        .is_err()
                    {
                        break Stop::Disconnected;
                    }
                    continue;
                }
            };

            let status = tracker.observe(&detections, received_at);
            let tracking = ServerMessage::tracking(&status, detections.face_count());
            if send(&mut socket, &tracking).await.is_err() {
                break Stop::Disconnected;
            }
            let Some(face) = status.locked() else {
                continue;
            };

            if !self.session_is_live().await {
                break Stop::SessionEnded;
            }
            last_check = Instant::now();
            let result = pipeline
                .process_locked_face(self.kiosk_id, &frame, face)
                .await;
            if send(&mut socket, &ServerMessage::Result(result))
                .await
                .is_err()
            {
                break Stop::Disconnected;
            }
        };

        if let Stop::SessionEnded = stop {
            let ended = ServerMessage::SessionEnded {
                prompt: SESSION_ENDED_PROMPT,
            };
            if send(&mut socket, &ended).await.is_ok() {
                close(&mut socket, SESSION_ENDED_CLOSE_CODE, "kiosk session ended").await;
            }
        }
    }

    /// Whether the cookie's session is still a live session on this
    /// `Kiosk`, and the `Kiosk` is still active. A database error counts as
    /// live, because the next verification fails safely on its own.
    async fn session_is_live(&self) -> bool {
        let check = async {
            let Some(session) = session::validate(&self.pool, &self.token).await? else {
                return Ok(false);
            };
            if session.kind != SessionKind::Kiosk(self.kiosk_id) {
                return Ok(false);
            }
            let active: Option<bool> =
                sqlx::query_scalar("SELECT is_active FROM kiosks WHERE id = $1")
                    .bind(self.kiosk_id)
                    .fetch_optional(&self.pool)
                    .await?;
            Ok::<_, sqlx::Error>(active == Some(true))
        };
        match check.await {
            Ok(live) => live,
            Err(err) => {
                tracing::warn!(kiosk_id = %self.kiosk_id, error = %err, "kiosk session re-check failed");
                true
            }
        }
    }

    async fn current_mode(&self) -> Option<KioskMode> {
        let mode: Option<String> = sqlx::query_scalar("SELECT mode FROM kiosks WHERE id = $1")
            .bind(self.kiosk_id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten();
        mode.as_deref().and_then(KioskMode::from_db)
    }
}

/// Decodes one frame and finds its faces. Runs on a blocking thread.
fn detect(
    detector: &dyn FaceDetector,
    bytes: &[u8],
) -> Result<(RgbFrame, FaceDetections), FrameRejection> {
    let frame = decode_image_bytes(bytes).map_err(|_| FrameRejection::InvalidImage)?;
    let detections = detector.detect(&frame).map_err(|err| {
        tracing::warn!(error = %err, "face detection failed on a kiosk frame");
        FrameRejection::DetectionFailed
    })?;
    Ok((frame, detections))
}

async fn send(socket: &mut WebSocket, message: &ServerMessage) -> Result<(), axum::Error> {
    let text = serde_json::to_string(message).map_err(axum::Error::new)?;
    socket.send(Message::Text(text.into())).await
}

async fn close(socket: &mut WebSocket, code: u16, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn fr_005_fr_007_prompts_match_the_requirements_text() {
        let prompt = |kind| ScanResult::prompt_only(kind).prompt;
        assert_eq!(
            prompt(ScanResultKind::SpoofDetected),
            "Verification failed \u{2014} adjust lighting or see Guard"
        );
        assert_eq!(
            prompt(ScanResultKind::UnknownFace),
            "Not recognized \u{2014} see Guard"
        );
        assert_eq!(
            prompt(ScanResultKind::InactivePerson),
            "Not currently enrolled \u{2014} see Guard"
        );
        assert_eq!(
            prompt(ScanResultKind::Cooldown),
            "Already recorded just now"
        );
        assert_eq!(
            prompt(ScanResultKind::NoActiveCheckIn),
            "No active check-in found \u{2014} see Guard"
        );
        assert!(!ScanResult::prompt_only(ScanResultKind::Failed).is_recorded());
    }

    #[test]
    fn fr_004_rejection_and_tracking_messages_serialize_with_type_tags() {
        let tracking = ServerMessage::tracking(&StabilityStatus::MultiFace { faces: 2 }, 2);
        assert_eq!(
            serde_json::to_value(&tracking).unwrap(),
            json!({
                "type": "tracking",
                "status": "multi_face",
                "prompt": "One person at a time",
                "progress": 0.0,
                "faces": 2,
            })
        );
        assert_eq!(
            serde_json::to_value(ServerMessage::Result(ScanResult::prompt_only(
                ScanResultKind::UnknownFace
            )))
            .unwrap(),
            json!({
                "type": "result",
                "outcome": "unknown_face",
                "prompt": "Not recognized \u{2014} see Guard",
            })
        );
        assert_eq!(
            serde_json::to_value(ServerMessage::frame_rejected(FrameRejection::InvalidImage))
                .unwrap()["reason"],
            json!("invalid_image")
        );
    }

    #[test]
    fn nfr_003_full_name_joins_present_parts_only() {
        let person = DisplayPerson {
            given_name: "Ana".into(),
            middle_name: Some("  ".into()),
            family_name: "Santos".into(),
            name_suffix: Some("Jr.".into()),
            enrollment_photo_path: None,
        };
        assert_eq!(person.full_name(), "Ana Santos Jr.");
        let person = DisplayPerson {
            middle_name: Some("Reyes".into()),
            name_suffix: None,
            ..person
        };
        assert_eq!(person.full_name(), "Ana Reyes Santos");
    }

    #[test]
    fn fr_006_guard_notice_drops_record_details() {
        let notice = GuardNotice::MissedCheckoutMarked {
            record_id: Uuid::from_u128(7),
            attendance_date: NaiveDate::from_ymd_opt(2026, 3, 10).unwrap(),
            time_in: Utc::now(),
        };
        assert_eq!(
            serde_json::to_value(KioskGuardNotice::from(notice)).unwrap(),
            json!({
                "notice": "missed_checkout_marked",
                "message": attendance::MISSED_CHECKOUT_NOTICE,
            })
        );
    }
}
