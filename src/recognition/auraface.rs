//! `AuraFace glintr100` 512-d face embeddings (`FR-005`, ADR 0003).
//!
//! The graph is an InsightFace-style IResNet100 with one input `data` of
//! shape `[batch, 3, 112, 112]` and one output of shape `[1, 512]`.
//!
//! - Input: the ArcFace-aligned [`AlignedCrop112`] as planar RGB,
//!   `(byte - 127.5) / 127.5` ([`AlignedCrop112::to_auraface_input`]). The
//!   graph starts directly with a `Conv`, with no built-in `Sub` or `Mul`
//!   normalization, which is the case where InsightFace's `ArcFaceONNX`
//!   uses mean and std `127.5`. InsightFace feeds it with
//!   `blobFromImages(..., swapRB=True)` on BGR images, so the channels are
//!   RGB.
//! - Output: the raw feature after a final `BatchNormalization`, not unit
//!   length. [`Embedding512::from_model_output`] L2-normalizes it, so cosine
//!   similarity is a dot product and the vector fits `pgvector` cosine
//!   distance (`T13`).

use std::path::Path;
use std::sync::Mutex;

use ort::session::Session;

use super::AURAFACE_GLINTR100;
use super::align::{AURAFACE_INPUT_SIZE, AlignedCrop112};
use super::recognizer::{
    EMBEDDING_DIM, Embedding512, FaceEmbedder, FaceEmbedding, RecognitionConfig, RecognitionError,
    check_input_dims, check_output_dims, declared_dims, load_session, run_single,
};

/// Model name used in errors.
const MODEL: &str = "AuraFace";

/// The `AuraFace glintr100` embedding model on ONNX Runtime's CPU execution
/// provider.
///
/// Safe to share across Kiosks (`Send + Sync`). Calls are serialized on an
/// internal lock, since an ONNX Runtime session runs one inference at a
/// time.
pub struct AuraFaceEmbedder {
    session: Mutex<Session>,
    config: RecognitionConfig,
}

impl std::fmt::Debug for AuraFaceEmbedder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuraFaceEmbedder")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl AuraFaceEmbedder {
    /// Loads `auraface_v1_glintr100.onnx` from `models_dir` (see
    /// [`ModelSpec::path_in`](super::ModelSpec::path_in)).
    pub fn from_models_dir(
        models_dir: &Path,
        config: RecognitionConfig,
    ) -> Result<Self, RecognitionError> {
        Self::from_file(&AURAFACE_GLINTR100.path_in(models_dir), config)
    }

    /// Loads an `AuraFace` ONNX file and checks it takes one
    /// `[1, 3, 112, 112]` input and returns one `[1, 512]` output.
    pub fn from_file(path: &Path, config: RecognitionConfig) -> Result<Self, RecognitionError> {
        let session = load_session(MODEL, path, &config)?;
        check_input_dims(
            MODEL,
            &declared_dims(MODEL, session.inputs()[0].dtype())?,
            AURAFACE_INPUT_SIZE,
        )?;
        check_output_dims(
            MODEL,
            &declared_dims(MODEL, session.outputs()[0].dtype())?,
            EMBEDDING_DIM,
        )?;
        Ok(Self {
            session: Mutex::new(session),
            config,
        })
    }

    /// The session settings.
    pub fn config(&self) -> &RecognitionConfig {
        &self.config
    }

    /// The `model_version` tag (`auraface-v1-glintr100`).
    pub fn model_version(&self) -> &'static str {
        AURAFACE_GLINTR100.model_version
    }

    /// Embeds one ArcFace-aligned crop as a unit-length 512-d vector.
    pub fn embed(&self, crop: &AlignedCrop112) -> Result<FaceEmbedding, RecognitionError> {
        let (shape, data) =
            run_single(&self.session, AURAFACE_INPUT_SIZE, crop.to_auraface_input())?;
        let vector = embedding_from_output(&shape, &data)?;
        Ok(FaceEmbedding::new(vector, self.model_version()))
    }
}

impl FaceEmbedder for AuraFaceEmbedder {
    fn model_version(&self) -> &str {
        AuraFaceEmbedder::model_version(self)
    }

    fn embed(&self, crop: &AlignedCrop112) -> Result<FaceEmbedding, RecognitionError> {
        AuraFaceEmbedder::embed(self, crop)
    }
}

/// Checks a `[1, 512]` output and normalizes it.
fn embedding_from_output(shape: &[i64], data: &[f32]) -> Result<Embedding512, RecognitionError> {
    if shape != [1, EMBEDDING_DIM as i64] || data.len() != EMBEDDING_DIM {
        return Err(RecognitionError::UnexpectedModel {
            model: MODEL,
            detail: format!(
                "expected output shape [1, 512], found {shape:?} with {} values",
                data.len()
            ),
        });
    }
    Embedding512::from_model_output(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fr_005_auraface_output_is_normalized_to_unit_length() {
        let raw: Vec<f32> = (0..EMBEDDING_DIM).map(|i| (i % 7) as f32 - 3.0).collect();
        let embedding = embedding_from_output(&[1, 512], &raw).unwrap();
        assert_eq!(embedding.as_slice().len(), EMBEDDING_DIM);
        assert!((embedding.norm() - 1.0).abs() < 1e-5);
        // Direction is kept: same signs, same ratios.
        let scale = embedding.as_slice()[0] / raw[0];
        for (value, raw) in embedding.as_slice().iter().zip(&raw) {
            assert!((value - raw * scale).abs() < 1e-6);
        }
    }

    #[test]
    fn fr_005_auraface_output_shape_and_values_are_checked() {
        for (shape, len) in [(&[1, 511][..], 511), (&[2, 512], 1024), (&[512], 512)] {
            let err = embedding_from_output(shape, &vec![1.0; len]).unwrap_err();
            assert!(
                matches!(
                    err,
                    RecognitionError::UnexpectedModel {
                        model: "AuraFace",
                        ..
                    }
                ),
                "{shape:?}"
            );
        }
        assert_eq!(
            embedding_from_output(&[1, 512], &[0.0; 512]).unwrap_err(),
            RecognitionError::ZeroNorm
        );
        let mut nan = vec![1.0; 512];
        nan[100] = f32::NAN;
        assert_eq!(
            embedding_from_output(&[1, 512], &nan).unwrap_err(),
            RecognitionError::NonFinite
        );
    }

    #[test]
    fn fr_005_auraface_missing_weights_is_a_typed_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = AuraFaceEmbedder::from_models_dir(dir.path(), RecognitionConfig::default())
            .unwrap_err();
        assert_eq!(
            err,
            RecognitionError::ModelMissing {
                model: "AuraFace",
                path: dir.path().join("auraface_v1_glintr100.onnx"),
            }
        );
        let err =
            AuraFaceEmbedder::from_models_dir(dir.path(), RecognitionConfig { intra_threads: 0 })
                .unwrap_err();
        assert!(matches!(err, RecognitionError::InvalidConfig(_)));
    }
}
