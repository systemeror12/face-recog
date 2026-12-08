//! Single-shot verification of one stabilized `Kiosk` face (`T14`,
//! `FR-005`, `NFR-004`, `FR-2 D1`, `D3`, `D4`, `D7`).
//!
//! [`Verifier::verify`] runs, in order:
//!
//! 1. `facenox` passive anti-spoofing on the `128x128` crop. A liveness
//!    probability below [`VerificationThresholds::liveness`] (default
//!    `0.50`) stops here: `AuraFace` and the HNSW lookup never run, a
//!    `spoof_detected` `Scan Event` is recorded, and the outcome is
//!    [`VerificationOutcome::SpoofDetected`].
//! 2. `AuraFace` 512-d embedding of the `112x112` crop, then the `T13`
//!    consented HNSW lookup ([`best_match`]).
//! 3. No match, or a best similarity below
//!    [`VerificationThresholds::similarity`] (default `0.60`): an
//!    `unknown_face` `Scan Event` and [`VerificationOutcome::UnknownFace`].
//! 4. A match on an archived or inactive `Person` (`FR-2 D3`): an
//!    `inactive_person` `Scan Event` and
//!    [`VerificationOutcome::InactivePerson`].
//! 5. A match on an active `Person`: [`VerificationOutcome::Matched`], with
//!    no `Scan Event`. Logging the `Attendance Record` is the caller's job
//!    (`T16`).
//!
//! Both models run on one blocking thread, so a `Kiosk` WebSocket task
//! never stalls the async runtime. The `Scan Event` write comes last, after
//! all inference and the lookup, and runs in its own transaction, so an
//! inference or database error leaves no partial row
//! ([`VerificationError`]). `Scan Events` keep scores only, never the
//! crops (`NFR-004`, `FR-2 D7`).

use std::sync::Arc;

use uuid::Uuid;

use super::align::{AlignError, AlignedCrop112, AlignedCrop128};
use super::embedding_store::{EmbeddingMatch, EmbeddingStoreError, PersonStatus, best_match};
use super::recognizer::{FaceEmbedding, FaceRecognizer, LivenessScore, RecognitionError};
use super::yunet::{FaceDetection, RgbFrame};
use crate::scan_events::{NewScanEvent, ScanEventError, ScanEventKind, ScanEventLog};
use crate::settings::kiosk_settings::{
    DEFAULT_ANTI_SPOOF_THRESHOLD, DEFAULT_RECOGNITION_SIMILARITY_THRESHOLD, KioskSettings,
};

// ---------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------

/// The two decision thresholds (`FR-2 D1`), Admin-configurable through the
/// `Kiosk` settings (`FR-002`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VerificationThresholds {
    /// Lowest `facenox` liveness probability that passes. Below it the
    /// face is a spoof.
    pub liveness: f32,
    /// Lowest `AuraFace` cosine similarity that counts as a match.
    pub similarity: f64,
}

impl Default for VerificationThresholds {
    /// `0.50` liveness and `0.60` similarity.
    fn default() -> Self {
        Self {
            liveness: DEFAULT_ANTI_SPOOF_THRESHOLD as f32,
            similarity: DEFAULT_RECOGNITION_SIMILARITY_THRESHOLD,
        }
    }
}

impl VerificationThresholds {
    /// The thresholds currently saved in the `Kiosk` settings.
    pub fn from_settings(settings: &KioskSettings) -> Self {
        Self {
            liveness: settings.anti_spoof_threshold as f32,
            similarity: settings.recognition_similarity_threshold,
        }
    }

    /// Both thresholds must be finite and strictly between 0 and 1, as the
    /// settings screen enforces.
    pub fn validate(&self) -> Result<(), VerificationError> {
        if !(self.liveness.is_finite() && self.liveness > 0.0 && self.liveness < 1.0) {
            return Err(VerificationError::InvalidThresholds(
                "liveness threshold must be greater than 0 and less than 1",
            ));
        }
        if !(self.similarity.is_finite() && self.similarity > 0.0 && self.similarity < 1.0) {
            return Err(VerificationError::InvalidThresholds(
                "similarity threshold must be greater than 0 and less than 1",
            ));
        }
        Ok(())
    }
}

/// One stabilized face from one `Kiosk`: the two crops the models need.
/// It owns them so inference can move to a blocking thread.
#[derive(Clone)]
pub struct VerificationInput {
    pub kiosk_id: Uuid,
    /// `128x128` crop for `facenox`.
    pub liveness_crop: AlignedCrop128,
    /// ArcFace-aligned `112x112` crop for `AuraFace`.
    pub embedding_crop: AlignedCrop112,
}

impl std::fmt::Debug for VerificationInput {
    // The crop types already hide pixels. Keep the output short.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerificationInput")
            .field("kiosk_id", &self.kiosk_id)
            .finish_non_exhaustive()
    }
}

impl VerificationInput {
    /// Cuts both crops for the locked `face` in `frame`.
    pub fn from_detection(
        kiosk_id: Uuid,
        frame: &RgbFrame,
        face: &FaceDetection,
    ) -> Result<Self, AlignError> {
        Ok(Self {
            kiosk_id,
            liveness_crop: super::align::crop_detection_128(frame, face)?,
            embedding_crop: super::align::align_detection_112(frame, face)?,
        })
    }
}

// ---------------------------------------------------------------------------
// Outcomes
// ---------------------------------------------------------------------------

/// The result of verifying one face. Only [`Self::Matched`] may lead to an
/// `Attendance Record`.
#[derive(Debug, Clone, PartialEq)]
pub enum VerificationOutcome {
    /// A live face matched an active, consented `Person`.
    Matched(VerifiedMatch),
    /// `facenox` scored the face below the liveness threshold.
    SpoofDetected(SpoofDetected),
    /// A live face had no consented match at or above the similarity
    /// threshold. Unconsented `Persons` land here too (`FR-2 D2`).
    UnknownFace(UnknownFace),
    /// A live face matched an archived or inactive `Person` (`FR-2 D3`).
    InactivePerson(InactivePerson),
}

impl VerificationOutcome {
    /// The `Scan Event` this verification recorded, or `None` for a match
    /// or a repeat suppressed by the 5-second window.
    pub fn scan_event_id(&self) -> Option<Uuid> {
        match self {
            Self::Matched(_) => None,
            Self::SpoofDetected(spoof) => spoof.scan_event_id,
            Self::UnknownFace(unknown) => unknown.scan_event_id,
            Self::InactivePerson(inactive) => inactive.scan_event_id,
        }
    }

    /// The verified match, if any.
    pub fn matched(&self) -> Option<&VerifiedMatch> {
        match self {
            Self::Matched(matched) => Some(matched),
            _ => None,
        }
    }
}

/// A live face matched an active, consented `Person`.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedMatch {
    pub person_id: Uuid,
    /// Cosine similarity of the best embedding, at or above the threshold.
    pub score: f64,
    /// `facenox` liveness probability, at or above the threshold.
    pub liveness_score: f32,
    /// The stored embedding that matched.
    pub embedding_id: Uuid,
    /// The `Consent Record` that authorized that embedding.
    pub consent_record_id: Uuid,
    /// `AuraFace` model version of the query and the match.
    pub model_version: String,
    /// `facenox` model version.
    pub liveness_model_version: String,
}

/// `facenox` flagged a spoof. `AuraFace` did not run.
#[derive(Debug, Clone, PartialEq)]
pub struct SpoofDetected {
    /// `facenox` liveness probability, below the threshold.
    pub score: f32,
    /// `facenox` model version.
    pub liveness_model_version: String,
    /// The new `spoof_detected` `Scan Event`, or `None` when the 5-second
    /// window suppressed it. Push a live spoof alert only when this is set.
    pub scan_event_id: Option<Uuid>,
}

/// A live face with no match at or above the threshold.
#[derive(Debug, Clone, PartialEq)]
pub struct UnknownFace {
    /// Best cosine similarity found, or `None` when no consented embedding
    /// with this model version exists.
    pub best_score: Option<f64>,
    /// `facenox` liveness probability, at or above the threshold.
    pub liveness_score: f32,
    /// The new `unknown_face` `Scan Event`, or `None` when suppressed.
    pub scan_event_id: Option<Uuid>,
}

/// A live face matched an archived or inactive `Person`.
#[derive(Debug, Clone, PartialEq)]
pub struct InactivePerson {
    pub person_id: Uuid,
    /// Cosine similarity of the best embedding, at or above the threshold.
    pub score: f64,
    /// `Inactive` or `Archived`.
    pub person_status: PersonStatus,
    /// `facenox` liveness probability, at or above the threshold.
    pub liveness_score: f32,
    /// The new `inactive_person` `Scan Event`, or `None` when suppressed.
    pub scan_event_id: Option<Uuid>,
}

/// Why verification failed. No `Scan Event` row was written, so the
/// `Kiosk` should prompt a retry or `Manual Check-In` (`FR-005`).
#[derive(Debug, thiserror::Error)]
pub enum VerificationError {
    #[error("invalid verification thresholds: {0}")]
    InvalidThresholds(&'static str),
    /// `facenox` or `AuraFace` failed.
    #[error("face inference failed: {0}")]
    Inference(#[from] RecognitionError),
    /// The blocking inference task panicked or was cancelled.
    #[error("face inference task failed: {0}")]
    InferenceTask(String),
    /// The HNSW lookup failed.
    #[error("embedding lookup failed: {0}")]
    Lookup(#[from] EmbeddingStoreError),
    /// Writing the `Scan Event` failed.
    #[error("scan event write failed: {0}")]
    ScanEvent(#[from] ScanEventError),
}

// ---------------------------------------------------------------------------
// Pipeline
// ---------------------------------------------------------------------------

/// Runs verification for every `Kiosk`. Cheap to clone. Keep one per
/// process so all `Kiosks` share the models and the `Scan Event`
/// deduplication state.
#[derive(Clone)]
pub struct Verifier {
    recognizer: Arc<dyn FaceRecognizer>,
    scan_events: ScanEventLog,
}

impl std::fmt::Debug for Verifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Verifier")
            .field("liveness_model", &self.recognizer.liveness_model_version())
            .field(
                "embedding_model",
                &self.recognizer.embedding_model_version(),
            )
            .field("scan_events", &self.scan_events)
            .finish()
    }
}

impl Verifier {
    /// Pairs the models with the `Scan Event` log. The lookup uses the
    /// log's pool.
    pub fn new(recognizer: Arc<dyn FaceRecognizer>, scan_events: ScanEventLog) -> Self {
        Self {
            recognizer,
            scan_events,
        }
    }

    /// The models.
    pub fn recognizer(&self) -> &Arc<dyn FaceRecognizer> {
        &self.recognizer
    }

    /// The `Scan Event` log.
    pub fn scan_events(&self) -> &ScanEventLog {
        &self.scan_events
    }

    /// Verifies one stabilized face. See the [module docs](self) for the
    /// steps. Errors are also logged with the `Kiosk` ID (never a face or
    /// `Person` ID).
    pub async fn verify(
        &self,
        input: VerificationInput,
        thresholds: VerificationThresholds,
    ) -> Result<VerificationOutcome, VerificationError> {
        let kiosk_id = input.kiosk_id;
        let result = self.run(input, thresholds).await;
        if let Err(err) = &result {
            tracing::error!(%kiosk_id, error = %err, "face verification failed");
        }
        result
    }

    async fn run(
        &self,
        input: VerificationInput,
        thresholds: VerificationThresholds,
    ) -> Result<VerificationOutcome, VerificationError> {
        thresholds.validate()?;
        let kiosk_id = input.kiosk_id;
        let recognizer = Arc::clone(&self.recognizer);
        let inference = tokio::task::spawn_blocking(move || {
            run_inference(recognizer.as_ref(), &input, thresholds.liveness)
        })
        .await
        .map_err(|err| VerificationError::InferenceTask(err.to_string()))??;

        let (liveness, embedding) = match inference {
            Inference::Spoof(liveness) => {
                let event = NewScanEvent::new(kiosk_id, ScanEventKind::SpoofDetected)
                    .with_anti_spoof_score(liveness.probability())
                    .with_model_version(liveness.model_version());
                let recorded = self.scan_events.record(&event).await?;
                return Ok(VerificationOutcome::SpoofDetected(SpoofDetected {
                    score: liveness.probability(),
                    liveness_model_version: liveness.model_version().to_owned(),
                    scan_event_id: recorded.scan_event_id(),
                }));
            }
            Inference::Live {
                liveness,
                embedding,
            } => (liveness, embedding),
        };

        let best = best_match(self.scan_events.pool(), &embedding).await?;
        match decide(best, thresholds.similarity) {
            Decision::Matched(best) => Ok(VerificationOutcome::Matched(VerifiedMatch {
                person_id: best.person_id,
                score: best.similarity,
                liveness_score: liveness.probability(),
                embedding_id: best.embedding_id,
                consent_record_id: best.consent_record_id,
                model_version: embedding.model_version,
                liveness_model_version: liveness.model_version().to_owned(),
            })),
            Decision::Unknown(best_score) => {
                let mut event = NewScanEvent::new(kiosk_id, ScanEventKind::UnknownFace)
                    .with_anti_spoof_score(liveness.probability())
                    .with_model_version(&embedding.model_version);
                event.similarity_score = best_score.map(score_to_real);
                let recorded = self.scan_events.record(&event).await?;
                Ok(VerificationOutcome::UnknownFace(UnknownFace {
                    best_score,
                    liveness_score: liveness.probability(),
                    scan_event_id: recorded.scan_event_id(),
                }))
            }
            Decision::Inactive(best) => {
                let event = NewScanEvent::new(
                    kiosk_id,
                    ScanEventKind::InactivePerson {
                        person_id: best.person_id,
                    },
                )
                .with_anti_spoof_score(liveness.probability())
                .with_similarity_score(score_to_real(best.similarity))
                .with_model_version(&embedding.model_version);
                let recorded = self.scan_events.record(&event).await?;
                Ok(VerificationOutcome::InactivePerson(InactivePerson {
                    person_id: best.person_id,
                    score: best.similarity,
                    person_status: best.person_status,
                    liveness_score: liveness.probability(),
                    scan_event_id: recorded.scan_event_id(),
                }))
            }
        }
    }
}

/// What the models said about one face.
#[derive(Debug)]
enum Inference {
    /// Below the liveness threshold. No embedding was made.
    Spoof(LivenessScore),
    Live {
        liveness: LivenessScore,
        embedding: FaceEmbedding,
    },
}

/// Liveness first, then the embedding only for a live face.
fn run_inference(
    recognizer: &dyn FaceRecognizer,
    input: &VerificationInput,
    liveness_threshold: f32,
) -> Result<Inference, RecognitionError> {
    let liveness = recognizer.evaluate_liveness(&input.liveness_crop)?;
    if !liveness.is_live(liveness_threshold) {
        return Ok(Inference::Spoof(liveness));
    }
    let embedding = recognizer.extract_embedding(&input.embedding_crop)?;
    Ok(Inference::Live {
        liveness,
        embedding,
    })
}

/// What the lookup means for a live face.
#[derive(Debug, PartialEq)]
enum Decision {
    Matched(EmbeddingMatch),
    /// The best similarity, if any match came back.
    Unknown(Option<f64>),
    Inactive(EmbeddingMatch),
}

fn decide(best: Option<EmbeddingMatch>, similarity_threshold: f64) -> Decision {
    match best {
        None => Decision::Unknown(None),
        Some(best) if best.similarity < similarity_threshold => {
            Decision::Unknown(Some(best.similarity))
        }
        Some(best) if best.person_status.is_active() => Decision::Matched(best),
        Some(best) => Decision::Inactive(best),
    }
}

/// `scan_events.similarity_score` is `REAL`.
fn score_to_real(score: f64) -> f32 {
    score.clamp(-1.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::recognition::{EMBEDDING_DIM, Embedding512};

    fn matched(similarity: f64, person_status: PersonStatus) -> EmbeddingMatch {
        EmbeddingMatch {
            person_id: Uuid::from_u128(1),
            person_status,
            embedding_id: Uuid::from_u128(2),
            consent_record_id: Uuid::from_u128(3),
            similarity,
        }
    }

    #[test]
    fn fr_005_d1_default_thresholds_are_050_liveness_and_060_similarity() {
        let thresholds = VerificationThresholds::default();
        assert_eq!(thresholds.liveness, 0.50);
        assert_eq!(thresholds.similarity, 0.60);
        assert!(thresholds.validate().is_ok());
    }

    #[test]
    fn fr_005_thresholds_reject_values_outside_open_unit_interval() {
        for (liveness, similarity) in [(0.0, 0.6), (1.0, 0.6), (f32::NAN, 0.6), (0.5, 0.0)] {
            let thresholds = VerificationThresholds {
                liveness,
                similarity,
            };
            assert!(matches!(
                thresholds.validate(),
                Err(VerificationError::InvalidThresholds(_))
            ));
        }
        let thresholds = VerificationThresholds {
            liveness: 0.5,
            similarity: 1.0,
        };
        assert!(thresholds.validate().is_err());
    }

    #[test]
    fn fr_005_d3_decide_rejects_unknown_low_and_inactive_matches() {
        assert_eq!(decide(None, 0.6), Decision::Unknown(None));
        assert_eq!(
            decide(Some(matched(0.59, PersonStatus::Active)), 0.6),
            Decision::Unknown(Some(0.59))
        );
        assert_eq!(
            decide(Some(matched(0.6, PersonStatus::Active)), 0.6),
            Decision::Matched(matched(0.6, PersonStatus::Active))
        );
        for status in [PersonStatus::Archived, PersonStatus::Inactive] {
            assert_eq!(
                decide(Some(matched(0.9, status)), 0.6),
                Decision::Inactive(matched(0.9, status))
            );
            // Below threshold an archived face is just unknown.
            assert_eq!(
                decide(Some(matched(0.3, status)), 0.6),
                Decision::Unknown(Some(0.3))
            );
        }
    }

    struct CountingRecognizer {
        liveness: f32,
        embeddings: AtomicUsize,
    }

    impl FaceRecognizer for CountingRecognizer {
        fn evaluate_liveness(
            &self,
            _crop: &AlignedCrop128,
        ) -> Result<LivenessScore, RecognitionError> {
            LivenessScore::new(self.liveness, "liveness-test")
        }

        fn extract_embedding(
            &self,
            _crop: &AlignedCrop112,
        ) -> Result<FaceEmbedding, RecognitionError> {
            self.embeddings.fetch_add(1, Ordering::SeqCst);
            let mut raw = vec![0.0; EMBEDDING_DIM];
            raw[0] = 1.0;
            Ok(FaceEmbedding::new(
                Embedding512::from_model_output(&raw)?,
                "embedding-test",
            ))
        }

        fn liveness_model_version(&self) -> &str {
            "liveness-test"
        }

        fn embedding_model_version(&self) -> &str {
            "embedding-test"
        }
    }

    fn input() -> VerificationInput {
        VerificationInput {
            kiosk_id: Uuid::nil(),
            liveness_crop: AlignedCrop128::from_rgb_bytes(vec![0; 128 * 128 * 3]).unwrap(),
            embedding_crop: AlignedCrop112::from_rgb_bytes(vec![0; 112 * 112 * 3]).unwrap(),
        }
    }

    #[test]
    fn fr_005_spoof_short_circuits_before_embedding() {
        let recognizer = CountingRecognizer {
            liveness: 0.49,
            embeddings: AtomicUsize::new(0),
        };
        let result = run_inference(&recognizer, &input(), 0.5).unwrap();
        assert!(matches!(result, Inference::Spoof(score) if score.probability() == 0.49));
        assert_eq!(recognizer.embeddings.load(Ordering::SeqCst), 0);

        let recognizer = CountingRecognizer {
            liveness: 0.5,
            embeddings: AtomicUsize::new(0),
        };
        let result = run_inference(&recognizer, &input(), 0.5).unwrap();
        assert!(matches!(result, Inference::Live { .. }));
        assert_eq!(recognizer.embeddings.load(Ordering::SeqCst), 1);
    }
}
