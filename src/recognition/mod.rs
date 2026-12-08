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
//!
//! Every ONNX session in the process must come from [`onnx_environment`],
//! since ONNX Runtime allows only one environment per process.

pub mod align;
pub mod auraface;
pub mod downloader;
pub mod embedding_store;
pub mod facenox;
pub mod recognizer;
pub mod verify;
pub mod yunet;

use std::sync::{Mutex, PoisonError};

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
pub use verify::{
    InactivePerson, SpoofDetected, UnknownFace, VerificationError, VerificationInput,
    VerificationOutcome, VerificationThresholds, VerifiedMatch, Verifier,
};
pub use yunet::{
    BoundingBox, DetectionError, FaceDetection, FaceDetections, FaceDetector, ImageDecodeError,
    Landmarks5, MAX_FRAME_DIMENSION, Point2, RgbFrame, YuNetConfig, YuNetDetector,
    decode_image_bytes,
};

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
