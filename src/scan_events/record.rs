//! Records `Scan Events` with 5-second deduplication (`FR-005`, `NFR-004`,
//! `FR-2 D4`, `D7`).
//!
//! [`ScanEventLog::record`] writes at most one row per deduplication key in
//! any [`SCAN_EVENT_DEDUP_WINDOW`]:
//!
//! - `spoof_detected` and `unknown_face` are keyed by `(Kiosk, event_type)`.
//!   The check runs in PostgreSQL against `scan_events` itself (using
//!   `scan_events_dedup_idx`), so it holds across restarts and processes.
//! - `inactive_person` is keyed by `(Kiosk, event_type, person_id)`. The
//!   `Person` ID is never stored in `scan_events` (`NFR-004` keeps only event
//!   type, `Kiosk` ID, timestamp, and model scores), so this key is tracked
//!   in memory by the [`ScanEventLog`] for the length of the window. A
//!   restart forgets it, which can at most let one extra `inactive_person`
//!   event through.
//!
//! Every write takes a transaction-scoped advisory lock on its key before
//! the check, so a burst of concurrent scans on one `Kiosk` cannot insert
//! duplicates. Any error rolls the transaction back and leaves no row.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// How long a recorded `Scan Event` suppresses repeats of the same key
/// (`FR-005`, `FR-2 D4`).
pub const SCAN_EVENT_DEDUP_WINDOW: Duration = Duration::from_secs(5);

/// The `scan_events.event_type` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScanEventType {
    /// `facenox` scored the face below the liveness threshold.
    SpoofDetected,
    /// A live face had no consented match at or above the similarity
    /// threshold.
    UnknownFace,
    /// A live face matched an archived or inactive `Person` (`FR-2 D3`).
    InactivePerson,
}

impl ScanEventType {
    /// Every event type, in schema order.
    pub const ALL: [Self; 3] = [Self::SpoofDetected, Self::UnknownFace, Self::InactivePerson];

    /// Value stored in `scan_events.event_type`.
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::SpoofDetected => "spoof_detected",
            Self::UnknownFace => "unknown_face",
            Self::InactivePerson => "inactive_person",
        }
    }

    /// Parses a stored `scan_events.event_type` value.
    pub fn from_db(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_db_str() == value)
    }
}

impl fmt::Display for ScanEventType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_db_str())
    }
}

/// What happened, with the extra deduplication key `inactive_person` needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScanEventKind {
    SpoofDetected,
    UnknownFace,
    /// `person_id` only scopes deduplication. It is never written to
    /// `scan_events`.
    InactivePerson {
        person_id: Uuid,
    },
}

impl ScanEventKind {
    /// The stored event type.
    pub fn event_type(self) -> ScanEventType {
        match self {
            Self::SpoofDetected => ScanEventType::SpoofDetected,
            Self::UnknownFace => ScanEventType::UnknownFace,
            Self::InactivePerson { .. } => ScanEventType::InactivePerson,
        }
    }

    /// The `Person` in the deduplication key, for `inactive_person` only.
    pub fn person_id(self) -> Option<Uuid> {
        match self {
            Self::InactivePerson { person_id } => Some(person_id),
            Self::SpoofDetected | Self::UnknownFace => None,
        }
    }
}

/// A `Scan Event` to record. There is no field for a frame, crop, or
/// embedding: v1 stores scores only (`NFR-004`, `FR-2 D7`).
#[derive(Debug, Clone, PartialEq)]
pub struct NewScanEvent {
    pub kiosk_id: Uuid,
    pub kind: ScanEventKind,
    /// `facenox` liveness probability, `0.0..=1.0`.
    pub anti_spoof_score: Option<f32>,
    /// Best `AuraFace` cosine similarity, `-1.0..=1.0`.
    pub similarity_score: Option<f32>,
    /// Version tag of the model whose score decided the event.
    pub model_version: Option<String>,
}

impl NewScanEvent {
    /// An event with no scores yet.
    pub fn new(kiosk_id: Uuid, kind: ScanEventKind) -> Self {
        Self {
            kiosk_id,
            kind,
            anti_spoof_score: None,
            similarity_score: None,
            model_version: None,
        }
    }

    /// Sets the `facenox` liveness probability.
    pub fn with_anti_spoof_score(mut self, score: f32) -> Self {
        self.anti_spoof_score = Some(score);
        self
    }

    /// Sets the best cosine similarity.
    pub fn with_similarity_score(mut self, score: f32) -> Self {
        self.similarity_score = Some(score);
        self
    }

    /// Sets the deciding model's version tag.
    pub fn with_model_version(mut self, model_version: impl Into<String>) -> Self {
        self.model_version = Some(model_version.into());
        self
    }

    fn validate(&self) -> Result<(), ScanEventError> {
        if let Some(score) = self.anti_spoof_score
            && !(score.is_finite() && (0.0..=1.0).contains(&score))
        {
            return Err(ScanEventError::InvalidScore {
                field: "anti_spoof_score",
                value: score,
            });
        }
        if let Some(score) = self.similarity_score
            && !(score.is_finite() && (-1.0..=1.0).contains(&score))
        {
            return Err(ScanEventError::InvalidScore {
                field: "similarity_score",
                value: score,
            });
        }
        if self
            .model_version
            .as_deref()
            .is_some_and(|version| version.trim().is_empty())
        {
            return Err(ScanEventError::BlankModelVersion);
        }
        Ok(())
    }
}

/// A stored `scan_events` row. These are all of its columns.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanEvent {
    pub id: Uuid,
    pub kiosk_id: Uuid,
    pub event_type: ScanEventType,
    pub occurred_at: DateTime<Utc>,
    pub anti_spoof_score: Option<f32>,
    pub similarity_score: Option<f32>,
    pub model_version: Option<String>,
}

/// Whether [`ScanEventLog::record`] wrote a row.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordOutcome {
    /// A new row. For `spoof_detected`, this is when a live alert should be
    /// pushed to `Guard` and `Admin`.
    Recorded(ScanEvent),
    /// The same key was recorded inside the deduplication window, so
    /// nothing was written.
    Suppressed,
}

impl RecordOutcome {
    /// The new row, if one was written.
    pub fn recorded(&self) -> Option<&ScanEvent> {
        match self {
            Self::Recorded(event) => Some(event),
            Self::Suppressed => None,
        }
    }

    /// The new row's ID, if one was written.
    pub fn scan_event_id(&self) -> Option<Uuid> {
        self.recorded().map(|event| event.id)
    }

    /// True when deduplication skipped the write.
    pub fn is_suppressed(&self) -> bool {
        matches!(self, Self::Suppressed)
    }
}

/// Why a `Scan Event` could not be recorded. Nothing was written.
#[derive(Debug, thiserror::Error)]
pub enum ScanEventError {
    #[error("{field} {value} is not a finite score in range")]
    InvalidScore { field: &'static str, value: f32 },
    #[error("scan event model version must not be blank when set")]
    BlankModelVersion,
    #[error("kiosk {0} not found")]
    KioskNotFound(Uuid),
    #[error("scan event database error: {0}")]
    Database(#[from] sqlx::Error),
}

/// Writes deduplicated `Scan Events`. Cheap to clone: clones share the
/// pool and the in-memory `inactive_person` keys, so keep one per process
/// (for example in the app state) rather than one per request.
#[derive(Clone)]
pub struct ScanEventLog {
    pool: PgPool,
    window: Duration,
    person_keys: Arc<Mutex<PersonKeys>>,
}

impl fmt::Debug for ScanEventLog {
    // The in-memory keys hold `Person` IDs. Keep them out of logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScanEventLog")
            .field("window", &self.window)
            .finish_non_exhaustive()
    }
}

impl ScanEventLog {
    /// A log with the standard [`SCAN_EVENT_DEDUP_WINDOW`].
    pub fn new(pool: PgPool) -> Self {
        Self::with_dedup_window(pool, SCAN_EVENT_DEDUP_WINDOW)
    }

    /// A log with a custom window, for tests. A zero window turns
    /// deduplication off.
    pub fn with_dedup_window(pool: PgPool, window: Duration) -> Self {
        Self {
            pool,
            window,
            person_keys: Arc::default(),
        }
    }

    /// The pool events are written to.
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// How long a recorded key suppresses repeats.
    pub fn dedup_window(&self) -> Duration {
        self.window
    }

    /// Records `event` in its own transaction unless its key was recorded
    /// inside the window. See the [module docs](self) for the keys.
    ///
    /// On any error the transaction rolls back, no row is written, and the
    /// key stays free, so a retry can record it.
    pub async fn record(&self, event: &NewScanEvent) -> Result<RecordOutcome, ScanEventError> {
        event.validate()?;
        let event_type = event.kind.event_type();

        // `inactive_person`: claim the in-memory key first. The claim is
        // released if the write fails or the future is dropped.
        let mut claim = match event.kind.person_id() {
            Some(person_id) => {
                let key = PersonKey {
                    kiosk_id: event.kiosk_id,
                    event_type,
                    person_id,
                };
                match self.claim(key) {
                    Some(claim) => Some(claim),
                    None => return Ok(RecordOutcome::Suppressed),
                }
            }
            None => None,
        };

        let outcome = self.insert(event, claim.is_some()).await?;
        if let Some(claim) = claim.as_mut() {
            claim.keep();
        }
        Ok(outcome)
    }

    async fn insert(
        &self,
        event: &NewScanEvent,
        person_keyed: bool,
    ) -> Result<RecordOutcome, ScanEventError> {
        let event_type = event.kind.event_type();
        let lock_key = match event.kind.person_id() {
            Some(person_id) => format!("scan_events:{}:{event_type}:{person_id}", event.kiosk_id),
            None => format!("scan_events:{}:{event_type}", event.kiosk_id),
        };
        let model_version = event.model_version.as_deref().map(str::trim);

        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(&lock_key)
            .execute(&mut *tx)
            .await?;
        let row: Option<(Uuid, DateTime<Utc>)> = sqlx::query_as(INSERT_SQL)
            .bind(event.kiosk_id)
            .bind(event_type.as_db_str())
            .bind(event.anti_spoof_score)
            .bind(event.similarity_score)
            .bind(model_version)
            .bind(person_keyed)
            .bind(self.window.as_secs_f64())
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| kiosk_error(err, event.kiosk_id))?;
        let Some((id, occurred_at)) = row else {
            tx.rollback().await?;
            return Ok(RecordOutcome::Suppressed);
        };
        tx.commit().await?;

        Ok(RecordOutcome::Recorded(ScanEvent {
            id,
            kiosk_id: event.kiosk_id,
            event_type,
            occurred_at,
            anti_spoof_score: event.anti_spoof_score,
            similarity_score: event.similarity_score,
            model_version: model_version.map(str::to_owned),
        }))
    }

    /// Claims `key` unless it was claimed inside the window.
    fn claim(&self, key: PersonKey) -> Option<PersonKeyClaim<'_>> {
        let now = Instant::now();
        let mut keys = self.person_keys();
        let window = self.window;
        keys.claims
            .retain(|_, claim| now.duration_since(claim.at) < window);
        if keys.claims.contains_key(&key) {
            return None;
        }
        keys.next_token = keys.next_token.wrapping_add(1);
        let token = keys.next_token;
        keys.claims.insert(key, Claim { at: now, token });
        Some(PersonKeyClaim {
            log: self,
            key,
            token,
            keep: false,
        })
    }

    fn person_keys(&self) -> MutexGuard<'_, PersonKeys> {
        self.person_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Inserts one row, or nothing when `$6` is false and the same
/// `(kiosk_id, event_type)` has a row inside the `$7`-second window.
/// `occurred_at` comes from the server clock after the advisory lock, so
/// rows under one key are ordered the same way they were checked.
const INSERT_SQL: &str = "INSERT INTO scan_events
         (kiosk_id, event_type, occurred_at, anti_spoof_score, similarity_score, model_version)
     SELECT $1, $2, clock_timestamp(), $3, $4, $5
     WHERE $6 OR NOT EXISTS (
         SELECT 1 FROM scan_events
         WHERE kiosk_id = $1
           AND event_type = $2
           AND occurred_at > clock_timestamp() - make_interval(secs => $7))
     RETURNING id, occurred_at";

/// Maps the `kiosk_id` foreign key violation (the table's only one) to
/// [`ScanEventError::KioskNotFound`].
fn kiosk_error(err: sqlx::Error, kiosk_id: Uuid) -> ScanEventError {
    if err
        .as_database_error()
        .is_some_and(|db| db.is_foreign_key_violation())
    {
        ScanEventError::KioskNotFound(kiosk_id)
    } else {
        ScanEventError::Database(err)
    }
}

// ---------------------------------------------------------------------------
// In-memory `inactive_person` keys
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PersonKey {
    kiosk_id: Uuid,
    event_type: ScanEventType,
    person_id: Uuid,
}

#[derive(Debug, Clone, Copy)]
struct Claim {
    at: Instant,
    token: u64,
}

#[derive(Debug, Default)]
struct PersonKeys {
    next_token: u64,
    claims: HashMap<PersonKey, Claim>,
}

/// A claimed key. Dropping it without [`keep`](Self::keep) frees the key.
struct PersonKeyClaim<'a> {
    log: &'a ScanEventLog,
    key: PersonKey,
    token: u64,
    keep: bool,
}

impl PersonKeyClaim<'_> {
    fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for PersonKeyClaim<'_> {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        let mut keys = self.log.person_keys();
        if keys
            .claims
            .get(&self.key)
            .is_some_and(|claim| claim.token == self.token)
        {
            keys.claims.remove(&self.key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fr_005_event_types_round_trip_schema_values() {
        for kind in ScanEventType::ALL {
            assert_eq!(ScanEventType::from_db(kind.as_db_str()), Some(kind));
        }
        assert_eq!(ScanEventType::from_db("attendance"), None);
        assert_eq!(
            ScanEventType::ALL.map(ScanEventType::as_db_str),
            ["spoof_detected", "unknown_face", "inactive_person"]
        );
    }

    #[test]
    fn fr_005_dedup_window_is_five_seconds() {
        assert_eq!(SCAN_EVENT_DEDUP_WINDOW, Duration::from_secs(5));
    }

    #[test]
    fn fr_005_only_inactive_person_keys_on_person() {
        let person_id = Uuid::nil();
        assert_eq!(ScanEventKind::SpoofDetected.person_id(), None);
        assert_eq!(ScanEventKind::UnknownFace.person_id(), None);
        assert_eq!(
            ScanEventKind::InactivePerson { person_id }.person_id(),
            Some(person_id)
        );
        assert_eq!(
            ScanEventKind::InactivePerson { person_id }.event_type(),
            ScanEventType::InactivePerson
        );
    }

    #[test]
    fn fr_005_new_scan_event_rejects_out_of_range_scores() {
        let base = NewScanEvent::new(Uuid::nil(), ScanEventKind::SpoofDetected);
        for score in [f32::NAN, -0.1, 1.1] {
            assert!(matches!(
                base.clone().with_anti_spoof_score(score).validate(),
                Err(ScanEventError::InvalidScore {
                    field: "anti_spoof_score",
                    ..
                })
            ));
        }
        for score in [f32::INFINITY, -1.5, 1.5] {
            assert!(matches!(
                base.clone().with_similarity_score(score).validate(),
                Err(ScanEventError::InvalidScore {
                    field: "similarity_score",
                    ..
                })
            ));
        }
        assert!(matches!(
            base.clone().with_model_version("  ").validate(),
            Err(ScanEventError::BlankModelVersion)
        ));
        assert!(
            base.with_anti_spoof_score(0.0)
                .with_similarity_score(-1.0)
                .with_model_version("facenox-antispoof-98.20")
                .validate()
                .is_ok()
        );
    }
}
