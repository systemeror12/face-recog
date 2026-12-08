//! On-premises face recognition (ADR 0003).
//!
//! - [`downloader`]: the ONNX model manifest and `facerecog models download`.
//! - [`yunet`]: frame decoding and `YuNet 2023mar` face detection with
//!   5-point landmarks (`T11`, `FR-004`).
//! - [`align`]: the `112x112` `AuraFace` and `128x128` `facenox` face crops
//!   (`T11`), consumed by `T12` embedding and anti-spoofing.
//! - [`recognizer`]: the [`FaceRecognizer`] trait, [`Embedding512`],
//!   [`FaceEmbedding`], [`LivenessScore`], and [`OnnxFaceRecognizer`]
//!   (`T12`, `FR-005`).
//! - [`facenox`]: `facenox` passive liveness scoring on `128x128` crops.
//! - [`auraface`]: `AuraFace glintr100` 512-d embeddings on `112x112` crops.
//! - [`embedding_store`]: consent-gated `pgvector` embedding storage with the
//!   5-per-`Person` cap and HNSW cosine top-1-per-`Person` lookup (`T13`,
//!   `FR-005`, `NFR-003`).
//! - [`verify`]: the single-shot [`Verifier`] pipeline (`facenox`, then
//!   `AuraFace` and the HNSW lookup) with typed [`VerificationOutcome`]s and
//!   deduplicated `Scan Events` (`T14`, `FR-005`, `NFR-004`).
//! - [`stability_tracker`]: the per-stream `YuNet` stability lock and
//!   multi-face guard (`T24`, `FR-004`).
//! - [`bench_stats`]: nearest-rank latency percentiles and the `NFR-008`
//!   budget check for the `FR-29` `Kiosk` latency benchmark.
//! - [`BiometricEngine`]: the shared detector and [`Verifier`] that every
//!   `Kiosk` scan WebSocket uses (`T24`).
//!
//! Every ONNX session in the process must come from [`onnx_environment`],
//! since ONNX Runtime allows only one environment per process.

pub mod align;
pub mod auraface;
pub mod bench_stats;
pub mod downloader;
pub mod embedding_store;
pub mod facenox;
pub mod recognizer;
pub mod stability_tracker;
pub mod verify;
pub mod yunet;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use sqlx::PgPool;

use crate::scan_events::ScanEventLog;

pub use align::{
    ARCFACE_TEMPLATE_112, AURAFACE_INPUT_SIZE, AlignError, AlignedCrop, AlignedCrop112,
    AlignedCrop128, FACENOX_BOX_EXPANSION, FACENOX_INPUT_SIZE, SimilarityTransform,
    align_auraface_112, align_detection_112, crop_detection_128, crop_facenox_128,
    estimate_arcface_transform,
};
pub use auraface::AuraFaceEmbedder;
pub use downloader::{
    AURAFACE_GLINTR100, DownloadError, DownloadOutcome, FACENOX_ANTISPOOF_98_20, MODEL_MANIFEST,
    ModelDownloader, ModelReport, ModelRole, ModelSpec, YUNET_2023MAR, sha256_file, verify_file,
};
pub use embedding_store::{
    EmbeddingMatch, EmbeddingStoreError, MAX_EMBEDDINGS_PER_PERSON, MAX_TOP_MATCHES, PersonStatus,
    StoreEmbeddingOptions, StoredEmbedding, best_match, embedding_count, explain_top_matches,
    store_embedding, store_embedding_in, top_matches,
};
pub use facenox::{
    FACENOX_REAL_INDEX, FACENOX_SPOOF_INDEX, FacenoxAntiSpoof, liveness_probability,
};
pub use recognizer::{
    EMBEDDING_DIM, Embedding512, FaceEmbedder, FaceEmbedding, FaceRecognizer, LivenessEstimator,
    LivenessScore, OnnxFaceRecognizer, RecognitionConfig, RecognitionError, UNIT_NORM_TOLERANCE,
};
pub use stability_tracker::{AlignmentZone, StabilityConfig, StabilityStatus, StabilityTracker};
pub use verify::{
    InactivePerson, SpoofDetected, UnknownFace, VerificationError, VerificationInput,
    VerificationOutcome, VerificationThresholds, VerifiedMatch, Verifier,
};
pub use yunet::{
    BoundingBox, DetectionError, FaceDetection, FaceDetections, FaceDetector, ImageDecodeError,
    Landmarks5, MAX_FRAME_DIMENSION, Point2, RgbFrame, YuNetConfig, YuNetDetector,
    decode_image_bytes,
};

/// The face detector and verification pipeline shared by every `Kiosk`
/// scan WebSocket. Cheap to clone. Tests build one from fakes with
/// [`BiometricEngine::new`], so they run without model weights.
#[derive(Clone)]
pub struct BiometricEngine {
    /// Finds faces in each `Kiosk` frame (`YuNet` in production).
    pub detector: Arc<dyn FaceDetector>,
    /// Runs anti-spoofing, embedding, and matching on a locked face.
    pub verifier: Verifier,
}

impl std::fmt::Debug for BiometricEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BiometricEngine")
            .field("verifier", &self.verifier)
            .finish_non_exhaustive()
    }
}

/// Why [`BiometricEngine::load`] could not load the models.
#[derive(Debug, thiserror::Error)]
pub enum EngineLoadError {
    #[error("loading the YuNet detector: {0}")]
    Detector(#[from] DetectionError),
    #[error("loading facenox or AuraFace: {0}")]
    Recognizer(#[from] RecognitionError),
}

impl BiometricEngine {
    pub fn new(detector: Arc<dyn FaceDetector>, verifier: Verifier) -> Self {
        Self { detector, verifier }
    }

    /// Loads `YuNet`, `facenox`, and `AuraFace` from `models_dir` with
    /// default tuning. `Scan Events` go to `pool`. This blocks while ONNX
    /// Runtime builds the sessions, so call it from a blocking thread.
    pub fn load(models_dir: &Path, pool: PgPool) -> Result<Self, EngineLoadError> {
        let detector = YuNetDetector::from_models_dir(models_dir, YuNetConfig::default())?;
        let recognizer =
            OnnxFaceRecognizer::from_models_dir(models_dir, RecognitionConfig::default())?;
        Ok(Self::new(
            Arc::new(detector),
            Verifier::new(Arc::new(recognizer), ScanEventLog::new(pool)),
        ))
    }
}

static ONNX_ENVIRONMENT: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);

/// The process-wide ONNX Runtime environment, created on first use with
/// telemetry off (RA 10173: nothing leaves the host).
///
/// Build every `ort` session from this environment. Calling `ort::init()`
/// elsewhere fails once this one exists.
pub fn onnx_environment() -> Result<ort::environment::Environment, ort::Error> {
    let mut slot = ONNX_ENVIRONMENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(environment) = slot.as_ref() {
        return Ok(environment.clone());
    }
    let environment = ort::init()
        .with_name("facerecog")
        .with_telemetry(false)
        .build()?;
    *slot = Some(environment.clone());
    Ok(environment)
}
