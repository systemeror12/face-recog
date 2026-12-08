//! Passive liveness and 512-d face embeddings behind one swappable trait
//! (`FR-005`, ADR 0003).
//!
//! The Kiosk verification pipeline (`T14`) asks a [`FaceRecognizer`] two
//! questions about each locked face:
//!
//! 1. Is it a live person? [`FaceRecognizer::evaluate_liveness`] scores the
//!    `128x128` [`AlignedCrop128`] and returns a [`LivenessScore`], the
//!    probability in `0.0..=1.0` that the face is real.
//! 2. Who is it? [`FaceRecognizer::extract_embedding`] turns the `112x112`
//!    [`AlignedCrop112`] into a [`FaceEmbedding`]: an L2-normalized
//!    [`Embedding512`] tagged with the model version that made it, ready for
//!    a `pgvector` `vector(512)` column (`T13`).
//!
//! [`OnnxFaceRecognizer`] is the production implementation. By default it
//! pairs [`FacenoxAntiSpoof`](super::FacenoxAntiSpoof) with
//! [`AuraFaceEmbedder`](super::AuraFaceEmbedder), and either half can be
//! replaced by any other [`LivenessEstimator`] or [`FaceEmbedder`], so an
//! alternative 512-d model swaps in without touching callers.
//!
//! Embeddings are biometric data (RA 10173), so `Debug` output never prints
//! vector values.

use std::path::PathBuf;

use super::align::{AlignedCrop112, AlignedCrop128};

/// Length of every face embedding (`pgvector` `vector(512)`).
pub const EMBEDDING_DIM: usize = 512;

/// Largest accepted distance between a stored embedding's norm and `1.0`.
/// A `vector(512)` round trip keeps `f32` values exactly, so anything
/// further off was not produced by [`Embedding512::from_model_output`].
pub const UNIT_NORM_TOLERANCE: f32 = 1e-3;

/// Smallest raw model output norm that can be normalized. A smaller norm
/// means the model produced no usable signal.
const MIN_RAW_NORM: f64 = 1e-6;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Why liveness or embedding could not be produced.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RecognitionError {
    /// The model file is missing. Run `facerecog models download`.
    #[error("{model} model not found at {path}; run `facerecog models download`")]
    ModelMissing {
        /// Model display name.
        model: &'static str,
        /// Expected model path.
        path: PathBuf,
    },
    /// A [`RecognitionConfig`] value is out of range.
    #[error("invalid recognition config: {0}")]
    InvalidConfig(&'static str),
    /// The ONNX file or its output does not have the expected shape.
    #[error("unexpected {model} model: {detail}")]
    UnexpectedModel {
        /// Model display name.
        model: &'static str,
        /// What did not match.
        detail: String,
    },
    /// A vector or score holds a NaN or infinite value.
    #[error("value is not finite")]
    NonFinite,
    /// A vector is all zeros (or nearly), so it has no direction.
    #[error("vector has zero norm")]
    ZeroNorm,
    /// A vector has the wrong number of values.
    #[error("vector has {actual} values, expected {expected}")]
    WrongDimension {
        /// Required length.
        expected: usize,
        /// Length passed in.
        actual: usize,
    },
    /// A stored embedding is not unit length.
    #[error("embedding norm is {norm}, expected 1.0")]
    NotUnitNorm {
        /// Measured L2 norm.
        norm: f32,
    },
    /// A liveness probability is outside `0.0..=1.0`.
    #[error("liveness probability {0} is outside 0.0..=1.0")]
    ProbabilityOutOfRange(f32),
    /// Two embeddings from different models were compared.
    #[error("cannot compare embeddings from `{left}` and `{right}`")]
    ModelVersionMismatch {
        /// Model version of the first embedding.
        left: String,
        /// Model version of the second embedding.
        right: String,
    },
    /// ONNX Runtime failed to load or run a model.
    #[error("ONNX Runtime error: {0}")]
    Runtime(String),
}

pub(crate) fn runtime_error(err: impl std::fmt::Display) -> RecognitionError {
    RecognitionError::Runtime(err.to_string())
}

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

/// ONNX Runtime tuning shared by the liveness and embedding sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecognitionConfig {
    /// Intra-op CPU threads per session (ADR 0003 benchmarks use 4).
    pub intra_threads: usize,
}

impl Default for RecognitionConfig {
    fn default() -> Self {
        Self { intra_threads: 4 }
    }
}

impl RecognitionConfig {
    pub(crate) fn validate(&self) -> Result<(), RecognitionError> {
        if self.intra_threads == 0 {
            return Err(RecognitionError::InvalidConfig(
                "intra_threads must be at least 1",
            ));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Embeddings
// ---------------------------------------------------------------------------

/// A finite, L2-normalized 512-d face embedding (norm within
/// [`UNIT_NORM_TOLERANCE`] of `1.0`).
///
/// The only ways to build one validate it, so holders can rely on cosine
/// similarity being a plain dot product.
#[derive(Clone, PartialEq)]
pub struct Embedding512 {
    values: Box<[f32; EMBEDDING_DIM]>,
}

impl Embedding512 {
    /// Normalizes a raw model output to unit length. Fails when it is not
    /// 512 values long, holds a non-finite value, or has (near) zero norm.
    pub fn from_model_output(raw: &[f32]) -> Result<Self, RecognitionError> {
        let mut values = to_array(raw)?;
        // Divide in f64: the norm of 512 large finite f32 values can exceed
        // f32::MAX even though each unit-length result fits easily.
        let norm = l2_norm_f64(&values[..]);
        if norm < MIN_RAW_NORM {
            return Err(RecognitionError::ZeroNorm);
        }
        for value in values.iter_mut() {
            *value = (f64::from(*value) / norm) as f32;
        }
        Ok(Self { values })
    }

    /// Wraps an embedding that should already be unit length, such as one
    /// read back from `pgvector`, without rescaling it. Fails when it is not
    /// 512 finite values with a norm within [`UNIT_NORM_TOLERANCE`] of
    /// `1.0`.
    pub fn from_unit_vector(values: &[f32]) -> Result<Self, RecognitionError> {
        let values = to_array(values)?;
        let norm = l2_norm_f64(&values[..]) as f32;
        if (norm - 1.0).abs() > UNIT_NORM_TOLERANCE {
            return Err(RecognitionError::NotUnitNorm { norm });
        }
        Ok(Self { values })
    }

    /// The 512 values, for binding to a `vector(512)` column.
    pub fn as_slice(&self) -> &[f32] {
        &self.values[..]
    }

    /// The 512 values as a fixed-size array.
    pub fn as_array(&self) -> &[f32; EMBEDDING_DIM] {
        &self.values
    }

    /// Copies the values into a `Vec`.
    pub fn to_vec(&self) -> Vec<f32> {
        self.values.to_vec()
    }

    /// L2 norm, `1.0` up to rounding.
    pub fn norm(&self) -> f32 {
        l2_norm_f64(&self.values[..]) as f32
    }

    /// Cosine similarity in `-1.0..=1.0`. Both vectors are unit length, so
    /// this is their dot product, clamped against rounding.
    pub fn cosine_similarity(&self, other: &Self) -> f32 {
        let dot: f32 = self
            .values
            .iter()
            .zip(other.values.iter())
            .map(|(a, b)| a * b)
            .sum();
        dot.clamp(-1.0, 1.0)
    }
}

impl std::fmt::Debug for Embedding512 {
    // Embeddings are biometric data (RA 10173). Never print the values.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Embedding512")
            .field("dim", &EMBEDDING_DIM)
            .finish_non_exhaustive()
    }
}

fn to_array(values: &[f32]) -> Result<Box<[f32; EMBEDDING_DIM]>, RecognitionError> {
    if values.len() != EMBEDDING_DIM {
        return Err(RecognitionError::WrongDimension {
            expected: EMBEDDING_DIM,
            actual: values.len(),
        });
    }
    if values.iter().any(|v| !v.is_finite()) {
        return Err(RecognitionError::NonFinite);
    }
    let mut array = Box::new([0.0f32; EMBEDDING_DIM]);
    array.copy_from_slice(values);
    Ok(array)
}

/// L2 norm in `f64`, so 512 finite `f32` values can never overflow it.
fn l2_norm_f64(values: &[f32]) -> f64 {
    let sum: f64 = values.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    sum.sqrt()
}

/// An [`Embedding512`] tagged with the `model_version` that produced it, as
/// stored alongside each `pgvector` row (`T13`).
#[derive(Debug, Clone, PartialEq)]
pub struct FaceEmbedding {
    /// The unit-length vector.
    pub vector: Embedding512,
    /// Which model made it, for example `auraface-v1-glintr100`.
    pub model_version: String,
}

impl FaceEmbedding {
    /// Pairs a vector with its model version.
    pub fn new(vector: Embedding512, model_version: impl Into<String>) -> Self {
        Self {
            vector,
            model_version: model_version.into(),
        }
    }

    /// Cosine similarity with `other`. Fails when the two came from
    /// different models, since their vector spaces are unrelated.
    pub fn similarity(&self, other: &Self) -> Result<f32, RecognitionError> {
        if self.model_version != other.model_version {
            return Err(RecognitionError::ModelVersionMismatch {
                left: self.model_version.clone(),
                right: other.model_version.clone(),
            });
        }
        Ok(self.vector.cosine_similarity(&other.vector))
    }
}

// ---------------------------------------------------------------------------
// Liveness
// ---------------------------------------------------------------------------

/// The probability that a face is a live person rather than a spoof
/// (photo, screen, or print), tagged with the model version that scored it.
#[derive(Debug, Clone, PartialEq)]
pub struct LivenessScore {
    probability: f32,
    model_version: String,
}

impl LivenessScore {
    /// Wraps a probability. Fails when it is not finite or outside
    /// `0.0..=1.0`.
    pub fn new(
        probability: f32,
        model_version: impl Into<String>,
    ) -> Result<Self, RecognitionError> {
        if !probability.is_finite() {
            return Err(RecognitionError::NonFinite);
        }
        if !(0.0..=1.0).contains(&probability) {
            return Err(RecognitionError::ProbabilityOutOfRange(probability));
        }
        Ok(Self {
            probability,
            model_version: model_version.into(),
        })
    }

    /// Probability in `0.0..=1.0` that the face is live.
    pub fn probability(&self) -> f32 {
        self.probability
    }

    /// Which model scored it, for example `facenox-antispoof-98.20`.
    pub fn model_version(&self) -> &str {
        &self.model_version
    }

    /// True when the probability is at or above `threshold`.
    pub fn is_live(&self, threshold: f32) -> bool {
        self.probability >= threshold
    }
}

// ---------------------------------------------------------------------------
// Traits
// ---------------------------------------------------------------------------

/// A passive RGB anti-spoofing model, such as
/// [`FacenoxAntiSpoof`](super::FacenoxAntiSpoof).
pub trait LivenessEstimator: Send + Sync {
    /// Version tag stored with every [`LivenessScore`].
    fn model_version(&self) -> &str;

    /// Scores one `128x128` crop.
    fn evaluate(&self, crop: &AlignedCrop128) -> Result<LivenessScore, RecognitionError>;
}

/// A 512-d face embedding model, such as
/// [`AuraFaceEmbedder`](super::AuraFaceEmbedder).
pub trait FaceEmbedder: Send + Sync {
    /// Version tag stored with every [`FaceEmbedding`].
    fn model_version(&self) -> &str;

    /// Embeds one ArcFace-aligned `112x112` crop.
    fn embed(&self, crop: &AlignedCrop112) -> Result<FaceEmbedding, RecognitionError>;
}

/// Everything the verification pipeline (`T14`) needs from the recognition
/// models. [`OnnxFaceRecognizer`] is the production implementation, and
/// tests can supply a fake.
pub trait FaceRecognizer: Send + Sync {
    /// Scores how likely the `128x128` crop shows a live person.
    fn evaluate_liveness(&self, crop: &AlignedCrop128) -> Result<LivenessScore, RecognitionError>;

    /// Extracts the unit-length 512-d embedding of the `112x112` crop.
    fn extract_embedding(&self, crop: &AlignedCrop112) -> Result<FaceEmbedding, RecognitionError>;

    /// Version tag of the liveness model.
    fn liveness_model_version(&self) -> &str;

    /// Version tag of the embedding model. Only embeddings with this tag can
    /// be compared with new ones.
    fn embedding_model_version(&self) -> &str;
}

/// A [`FaceRecognizer`] built from one [`LivenessEstimator`] and one
/// [`FaceEmbedder`]. The defaults are the ADR 0003 models, loaded with
/// [`OnnxFaceRecognizer::from_models_dir`].
///
/// One instance is safe to share across Kiosks. Each model serializes its
/// own calls, and both are CPU-bound, so async callers should run them on a
/// blocking thread.
#[derive(Debug)]
pub struct OnnxFaceRecognizer<
    L = super::facenox::FacenoxAntiSpoof,
    E = super::auraface::AuraFaceEmbedder,
> {
    liveness: L,
    embedder: E,
}

impl<L: LivenessEstimator, E: FaceEmbedder> OnnxFaceRecognizer<L, E> {
    /// Pairs a liveness model with an embedding model.
    pub fn new(liveness: L, embedder: E) -> Self {
        Self { liveness, embedder }
    }

    /// The liveness model.
    pub fn liveness(&self) -> &L {
        &self.liveness
    }

    /// The embedding model.
    pub fn embedder(&self) -> &E {
        &self.embedder
    }

    /// Splits the recognizer into its two models.
    pub fn into_parts(self) -> (L, E) {
        (self.liveness, self.embedder)
    }
}

impl OnnxFaceRecognizer {
    /// Loads `facenox` and `AuraFace` from `models_dir`. Both sessions come
    /// from the shared [`onnx_environment`](super::onnx_environment).
    pub fn from_models_dir(
        models_dir: &std::path::Path,
        config: RecognitionConfig,
    ) -> Result<Self, RecognitionError> {
        Ok(Self::new(
            super::facenox::FacenoxAntiSpoof::from_models_dir(models_dir, config)?,
            super::auraface::AuraFaceEmbedder::from_models_dir(models_dir, config)?,
        ))
    }
}

impl<L: LivenessEstimator, E: FaceEmbedder> FaceRecognizer for OnnxFaceRecognizer<L, E> {
    fn evaluate_liveness(&self, crop: &AlignedCrop128) -> Result<LivenessScore, RecognitionError> {
        self.liveness.evaluate(crop)
    }

    fn extract_embedding(&self, crop: &AlignedCrop112) -> Result<FaceEmbedding, RecognitionError> {
        self.embedder.embed(crop)
    }

    fn liveness_model_version(&self) -> &str {
        self.liveness.model_version()
    }

    fn embedding_model_version(&self) -> &str {
        self.embedder.model_version()
    }
}

// ---------------------------------------------------------------------------
// Shared ONNX helpers
// ---------------------------------------------------------------------------

/// Checks an input shape is `[batch, 3, size, size]`, where the batch may be
/// dynamic (`<= 0`) or 1.
pub(crate) fn check_input_dims(
    model: &'static str,
    dims: &[i64],
    size: usize,
) -> Result<(), RecognitionError> {
    let size = i64::try_from(size).map_err(runtime_error)?;
    match dims {
        [batch, 3, h, w] if (*batch <= 0 || *batch == 1) && *h == size && *w == size => Ok(()),
        other => Err(RecognitionError::UnexpectedModel {
            model,
            detail: format!("expected input shape [1, 3, {size}, {size}], found {other:?}"),
        }),
    }
}

/// Checks a declared output shape is `[batch, width]`, where the batch may
/// be dynamic (`<= 0`) or 1.
pub(crate) fn check_output_dims(
    model: &'static str,
    dims: &[i64],
    width: usize,
) -> Result<(), RecognitionError> {
    let width = i64::try_from(width).map_err(runtime_error)?;
    match dims {
        [batch, w] if (*batch <= 0 || *batch == 1) && *w == width => Ok(()),
        other => Err(RecognitionError::UnexpectedModel {
            model,
            detail: format!("expected output shape [1, {width}], found {other:?}"),
        }),
    }
}

/// Builds a CPU session for `path` from the shared [`onnx_environment`]
/// (never `ort::init()`), and checks it has exactly one input and one
/// output.
///
/// [`onnx_environment`]: super::onnx_environment
pub(crate) fn load_session(
    model: &'static str,
    path: &std::path::Path,
    config: &RecognitionConfig,
) -> Result<ort::session::Session, RecognitionError> {
    use ort::session::Session;
    use ort::session::builder::GraphOptimizationLevel;

    config.validate()?;
    if !path.is_file() {
        return Err(RecognitionError::ModelMissing {
            model,
            path: path.to_path_buf(),
        });
    }
    let environment = super::onnx_environment().map_err(runtime_error)?;
    let session = Session::builder(&environment)
        .map_err(runtime_error)?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(runtime_error)?
        .with_intra_threads(config.intra_threads)
        .map_err(runtime_error)?
        .with_inter_threads(1)
        .map_err(runtime_error)?
        .commit_from_file(path)
        .map_err(runtime_error)?;
    if session.inputs().len() != 1 || session.outputs().len() != 1 {
        return Err(RecognitionError::UnexpectedModel {
            model,
            detail: format!(
                "expected 1 input and 1 output, found {} and {}",
                session.inputs().len(),
                session.outputs().len()
            ),
        });
    }
    Ok(session)
}

/// The tensor shape declared for a session input or output.
pub(crate) fn declared_dims(
    model: &'static str,
    dtype: &ort::value::ValueType,
) -> Result<Vec<i64>, RecognitionError> {
    let shape = dtype
        .tensor_shape()
        .ok_or_else(|| RecognitionError::UnexpectedModel {
            model,
            detail: "input or output is not a tensor".to_string(),
        })?;
    let dims: &[i64] = shape;
    Ok(dims.to_vec())
}

/// Runs a single-input, single-output session on one `[1, 3, size, size]`
/// tensor and returns the output shape and values.
pub(crate) fn run_single(
    session: &std::sync::Mutex<ort::session::Session>,
    size: usize,
    input: Vec<f32>,
) -> Result<(Vec<i64>, Vec<f32>), RecognitionError> {
    use std::sync::PoisonError;

    let tensor =
        ort::value::Tensor::from_array(([1usize, 3, size, size], input)).map_err(runtime_error)?;
    let mut session = session.lock().unwrap_or_else(PoisonError::into_inner);
    let outputs = session.run(ort::inputs![tensor]).map_err(runtime_error)?;
    let (shape, data) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(runtime_error)?;
    let dims: &[i64] = shape;
    Ok((dims.to_vec(), data.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AURAFACE: &str = "auraface-v1-glintr100";

    fn basis(index: usize, scale: f32) -> Vec<f32> {
        let mut values = vec![0.0; EMBEDDING_DIM];
        values[index] = scale;
        values
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn fr_005_embedding_from_model_output_is_unit_norm() {
        let mut raw = vec![0.0; EMBEDDING_DIM];
        raw[0] = 3.0;
        raw[1] = 4.0;
        let embedding = Embedding512::from_model_output(&raw).unwrap();
        assert_eq!(embedding.as_slice().len(), EMBEDDING_DIM);
        assert_close(embedding.as_slice()[0], 0.6);
        assert_close(embedding.as_slice()[1], 0.8);
        assert_close(embedding.norm(), 1.0);

        // Every value set, large and negative: still unit norm.
        let raw: Vec<f32> = (0..EMBEDDING_DIM)
            .map(|i| (i as f32 - 256.0) * 1.0e3)
            .collect();
        let embedding = Embedding512::from_model_output(&raw).unwrap();
        assert!((embedding.norm() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn fr_005_embedding_normalization_is_deterministic() {
        let raw: Vec<f32> = (0..EMBEDDING_DIM).map(|i| (i as f32).sin()).collect();
        let a = Embedding512::from_model_output(&raw).unwrap();
        let b = Embedding512::from_model_output(&raw).unwrap();
        let bits = |e: &Embedding512| e.as_slice().iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&a), bits(&b));
    }

    #[test]
    fn fr_005_embedding_rejects_invalid_model_output() {
        assert_eq!(
            Embedding512::from_model_output(&[1.0; 511]),
            Err(RecognitionError::WrongDimension {
                expected: 512,
                actual: 511
            })
        );
        assert_eq!(
            Embedding512::from_model_output(&[]),
            Err(RecognitionError::WrongDimension {
                expected: 512,
                actual: 0
            })
        );
        assert_eq!(
            Embedding512::from_model_output(&[0.0; EMBEDDING_DIM]),
            Err(RecognitionError::ZeroNorm)
        );
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut raw = basis(0, 1.0);
            raw[7] = bad;
            assert_eq!(
                Embedding512::from_model_output(&raw),
                Err(RecognitionError::NonFinite)
            );
        }
        // Finite but huge values still normalize (the norm is summed in f64).
        let huge = vec![f32::MAX; EMBEDDING_DIM];
        let embedding = Embedding512::from_model_output(&huge).unwrap();
        assert!((embedding.norm() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn fr_005_embedding_from_unit_vector_checks_norm_without_rescaling() {
        let unit = basis(3, 1.0);
        let embedding = Embedding512::from_unit_vector(&unit).unwrap();
        assert_eq!(embedding.as_slice(), unit.as_slice());
        assert_eq!(embedding.to_vec(), unit);
        assert_eq!(embedding.as_array()[3], 1.0);

        assert_eq!(
            Embedding512::from_unit_vector(&basis(3, 2.0)),
            Err(RecognitionError::NotUnitNorm { norm: 2.0 })
        );
        assert_eq!(
            Embedding512::from_unit_vector(&[0.0; EMBEDDING_DIM]),
            Err(RecognitionError::NotUnitNorm { norm: 0.0 })
        );
        assert_eq!(
            Embedding512::from_unit_vector(&[0.0; 513]),
            Err(RecognitionError::WrongDimension {
                expected: 512,
                actual: 513
            })
        );
        let mut nan = basis(0, 1.0);
        nan[1] = f32::NAN;
        assert_eq!(
            Embedding512::from_unit_vector(&nan),
            Err(RecognitionError::NonFinite)
        );
    }

    #[test]
    fn fr_005_cosine_similarity_matches_known_angles() {
        let x = Embedding512::from_model_output(&basis(0, 5.0)).unwrap();
        let y = Embedding512::from_model_output(&basis(1, 0.5)).unwrap();
        let minus_x = Embedding512::from_model_output(&basis(0, -2.0)).unwrap();
        let mut diagonal = basis(0, 1.0);
        diagonal[1] = 1.0;
        let diagonal = Embedding512::from_model_output(&diagonal).unwrap();

        assert_close(x.cosine_similarity(&x), 1.0);
        assert_close(x.cosine_similarity(&y), 0.0);
        assert_close(x.cosine_similarity(&minus_x), -1.0);
        assert_close(
            x.cosine_similarity(&diagonal),
            std::f32::consts::FRAC_1_SQRT_2,
        );
        assert_close(
            diagonal.cosine_similarity(&x),
            x.cosine_similarity(&diagonal),
        );
    }

    #[test]
    fn fr_005_face_embedding_similarity_requires_same_model_version() {
        let vector = Embedding512::from_model_output(&basis(0, 1.0)).unwrap();
        let a = FaceEmbedding::new(vector.clone(), AURAFACE);
        let b = FaceEmbedding::new(vector.clone(), AURAFACE);
        assert_close(a.similarity(&b).unwrap(), 1.0);

        let other = FaceEmbedding::new(vector, "other-512d-v2");
        assert_eq!(
            a.similarity(&other),
            Err(RecognitionError::ModelVersionMismatch {
                left: AURAFACE.to_string(),
                right: "other-512d-v2".to_string(),
            })
        );
    }

    #[test]
    fn nfr_003_embedding_debug_never_prints_values() {
        let embedding = Embedding512::from_model_output(&basis(0, 0.123_456_7)).unwrap();
        let face = FaceEmbedding::new(embedding.clone(), AURAFACE);
        for text in [format!("{embedding:?}"), format!("{face:?}")] {
            assert!(!text.contains("1.0"), "{text}");
            assert!(text.contains("512"), "{text}");
        }
    }

    #[test]
    fn fr_005_liveness_score_accepts_only_probabilities() {
        let score = LivenessScore::new(0.75, "facenox-antispoof-98.20").unwrap();
        assert_eq!(score.probability(), 0.75);
        assert_eq!(score.model_version(), "facenox-antispoof-98.20");
        assert!(score.is_live(0.5));
        assert!(score.is_live(0.75));
        assert!(!score.is_live(0.9));

        assert!(LivenessScore::new(0.0, "v").is_ok());
        assert!(LivenessScore::new(1.0, "v").is_ok());
        assert_eq!(
            LivenessScore::new(1.5, "v"),
            Err(RecognitionError::ProbabilityOutOfRange(1.5))
        );
        assert_eq!(
            LivenessScore::new(-0.1, "v"),
            Err(RecognitionError::ProbabilityOutOfRange(-0.1))
        );
        assert_eq!(
            LivenessScore::new(f32::NAN, "v"),
            Err(RecognitionError::NonFinite)
        );
    }

    #[test]
    fn fr_005_recognition_config_rejects_zero_threads() {
        assert_eq!(RecognitionConfig::default().intra_threads, 4);
        assert_eq!(
            RecognitionConfig { intra_threads: 0 }.validate(),
            Err(RecognitionError::InvalidConfig(
                "intra_threads must be at least 1"
            ))
        );
    }

    #[test]
    fn fr_005_signature_checks_accept_dynamic_or_unit_batch_only() {
        assert!(check_input_dims("m", &[1, 3, 112, 112], 112).is_ok());
        assert!(check_input_dims("m", &[-1, 3, 112, 112], 112).is_ok());
        assert!(check_input_dims("m", &[0, 3, 128, 128], 128).is_ok());
        for bad in [
            &[2, 3, 112, 112][..],
            &[1, 1, 112, 112],
            &[1, 3, 128, 128],
            &[1, 3, 112],
            &[1, 112, 112, 3],
        ] {
            let err = check_input_dims("m", bad, 112).unwrap_err();
            assert!(
                matches!(err, RecognitionError::UnexpectedModel { .. }),
                "{bad:?}"
            );
        }

        assert!(check_output_dims("m", &[1, 512], 512).is_ok());
        assert!(check_output_dims("m", &[-1, 2], 2).is_ok());
        for bad in [&[1, 2][..], &[1, 512, 1], &[4, 512], &[512]] {
            assert!(check_output_dims("m", bad, 512).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn fr_005_missing_model_file_is_a_typed_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent.onnx");
        let err = load_session("Test", &path, &RecognitionConfig::default()).unwrap_err();
        assert_eq!(
            err,
            RecognitionError::ModelMissing {
                model: "Test",
                path: path.clone()
            }
        );
        // Config errors come first, before touching the file system.
        let err = load_session("Test", &path, &RecognitionConfig { intra_threads: 0 }).unwrap_err();
        assert!(matches!(err, RecognitionError::InvalidConfig(_)));
    }

    // -- Swapping models behind the trait (ADR 0003) -----------------------

    struct FixedLiveness(f32);

    impl LivenessEstimator for FixedLiveness {
        fn model_version(&self) -> &str {
            "fake-liveness-v1"
        }
        fn evaluate(&self, _crop: &AlignedCrop128) -> Result<LivenessScore, RecognitionError> {
            LivenessScore::new(self.0, self.model_version())
        }
    }

    /// A stand-in 512-d model that hashes the crop's mean brightness into
    /// one axis.
    struct BrightnessEmbedder;

    impl FaceEmbedder for BrightnessEmbedder {
        fn model_version(&self) -> &str {
            "fake-512d-v1"
        }
        fn embed(&self, crop: &AlignedCrop112) -> Result<FaceEmbedding, RecognitionError> {
            let bytes = crop.as_rgb_bytes();
            let mean = bytes.iter().map(|&b| usize::from(b)).sum::<usize>() / bytes.len();
            let vector = Embedding512::from_model_output(&basis(mean % EMBEDDING_DIM, 1.0))?;
            Ok(FaceEmbedding::new(vector, self.model_version()))
        }
    }

    #[test]
    fn adr_0003_fr_005_recognizer_routes_to_swappable_models() {
        let recognizer = OnnxFaceRecognizer::new(FixedLiveness(0.9), BrightnessEmbedder);
        let shared: std::sync::Arc<dyn FaceRecognizer> = std::sync::Arc::new(recognizer);

        assert_eq!(shared.liveness_model_version(), "fake-liveness-v1");
        assert_eq!(shared.embedding_model_version(), "fake-512d-v1");

        let crop128 = AlignedCrop128::from_rgb_bytes(vec![10; 128 * 128 * 3]).unwrap();
        let score = shared.evaluate_liveness(&crop128).unwrap();
        assert_eq!(score.probability(), 0.9);
        assert_eq!(score.model_version(), "fake-liveness-v1");

        let crop112 = AlignedCrop112::from_rgb_bytes(vec![7; 112 * 112 * 3]).unwrap();
        let embedding = shared.extract_embedding(&crop112).unwrap();
        assert_eq!(embedding.model_version, shared.embedding_model_version());
        assert_eq!(embedding.vector.as_slice()[7], 1.0);
        assert_close(embedding.vector.norm(), 1.0);
    }

    #[test]
    fn adr_0003_recognizer_parts_are_reachable() {
        let recognizer = OnnxFaceRecognizer::new(FixedLiveness(0.1), BrightnessEmbedder);
        assert_eq!(recognizer.liveness().model_version(), "fake-liveness-v1");
        assert_eq!(recognizer.embedder().model_version(), "fake-512d-v1");
        let (liveness, _embedder) = recognizer.into_parts();
        assert_eq!(liveness.0, 0.1);
    }
}
