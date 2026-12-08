//! `facenox` face-antispoof 98.20 passive liveness scoring (`FR-005`,
//! ADR 0003).
//!
//! The model is MiniFASNet V2 SE, exported by upstream
//! `scripts/export_onnx.py` with one input `input` of shape
//! `[batch, 3, 128, 128]` and one output `output` of shape `[batch, 2]`.
//!
//! - Input: the [`AlignedCrop128`] as planar RGB, `byte / 255`
//!   ([`AlignedCrop128::to_facenox_input`]), as upstream
//!   `src/inference/preprocess.py` does after its BGR to RGB conversion.
//! - Output: two raw logits with no softmax in the graph. Index 0 is
//!   "real" and index 1 is "spoof" (upstream `process_with_logits`, and
//!   CelebA-Spoof label 0 is live in its `spoof_categories`).
//!
//! The calibrated liveness probability is the softmax of the real logit,
//! `sigmoid(real - spoof)`. Upstream's demo turns its `--threshold`
//! probability into a logit-difference threshold the same way, so a
//! [`LivenessScore`] threshold of `p` here matches upstream `--threshold p`.

use std::path::Path;
use std::sync::Mutex;

use ort::session::Session;

use super::FACENOX_ANTISPOOF_98_20;
use super::align::{AlignedCrop128, FACENOX_INPUT_SIZE};
use super::recognizer::{
    LivenessEstimator, LivenessScore, RecognitionConfig, RecognitionError, check_input_dims,
    check_output_dims, declared_dims, load_session, run_single,
};

/// Model name used in errors.
const MODEL: &str = "facenox";

/// Output index of the "real" logit.
pub const FACENOX_REAL_INDEX: usize = 0;

/// Output index of the "spoof" logit.
pub const FACENOX_SPOOF_INDEX: usize = 1;

/// Number of output classes (real, spoof).
const CLASSES: usize = 2;

/// The `facenox` passive anti-spoofing model on ONNX Runtime's CPU
/// execution provider.
///
/// Safe to share across Kiosks (`Send + Sync`). Calls are serialized on an
/// internal lock, since an ONNX Runtime session runs one inference at a
/// time.
pub struct FacenoxAntiSpoof {
    session: Mutex<Session>,
    config: RecognitionConfig,
}

impl std::fmt::Debug for FacenoxAntiSpoof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FacenoxAntiSpoof")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl FacenoxAntiSpoof {
    /// Loads `facenox_antispoof_98_20.onnx` from `models_dir` (see
    /// [`ModelSpec::path_in`](super::ModelSpec::path_in)).
    pub fn from_models_dir(
        models_dir: &Path,
        config: RecognitionConfig,
    ) -> Result<Self, RecognitionError> {
        Self::from_file(&FACENOX_ANTISPOOF_98_20.path_in(models_dir), config)
    }

    /// Loads a `facenox` ONNX file and checks it takes one
    /// `[1, 3, 128, 128]` input and returns one `[1, 2]` output.
    pub fn from_file(path: &Path, config: RecognitionConfig) -> Result<Self, RecognitionError> {
        let session = load_session(MODEL, path, &config)?;
        check_input_dims(
            MODEL,
            &declared_dims(MODEL, session.inputs()[0].dtype())?,
            FACENOX_INPUT_SIZE,
        )?;
        check_output_dims(
            MODEL,
            &declared_dims(MODEL, session.outputs()[0].dtype())?,
            CLASSES,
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

    /// The `model_version` tag (`facenox-antispoof-98.20`).
    pub fn model_version(&self) -> &'static str {
        FACENOX_ANTISPOOF_98_20.model_version
    }

    /// The raw `[real, spoof]` logits for one crop.
    pub fn logits(&self, crop: &AlignedCrop128) -> Result<[f32; 2], RecognitionError> {
        let (shape, data) = run_single(&self.session, FACENOX_INPUT_SIZE, crop.to_facenox_input())?;
        logits_from_output(&shape, &data)
    }

    /// Scores how likely the crop shows a live person.
    pub fn evaluate(&self, crop: &AlignedCrop128) -> Result<LivenessScore, RecognitionError> {
        let [real, spoof] = self.logits(crop)?;
        LivenessScore::new(liveness_probability(real, spoof)?, self.model_version())
    }
}

impl LivenessEstimator for FacenoxAntiSpoof {
    fn model_version(&self) -> &str {
        FacenoxAntiSpoof::model_version(self)
    }

    fn evaluate(&self, crop: &AlignedCrop128) -> Result<LivenessScore, RecognitionError> {
        FacenoxAntiSpoof::evaluate(self, crop)
    }
}

/// Checks a `[1, 2]` output and returns `[real, spoof]`.
fn logits_from_output(shape: &[i64], data: &[f32]) -> Result<[f32; 2], RecognitionError> {
    if shape != [1, CLASSES as i64] || data.len() != CLASSES {
        return Err(RecognitionError::UnexpectedModel {
            model: MODEL,
            detail: format!(
                "expected output shape [1, 2], found {shape:?} with {} values",
                data.len()
            ),
        });
    }
    Ok([data[FACENOX_REAL_INDEX], data[FACENOX_SPOOF_INDEX]])
}

/// The softmax probability of "real", `sigmoid(real - spoof)`, computed
/// without overflow for any finite logits.
pub fn liveness_probability(real_logit: f32, spoof_logit: f32) -> Result<f32, RecognitionError> {
    if !real_logit.is_finite() || !spoof_logit.is_finite() {
        return Err(RecognitionError::NonFinite);
    }
    let diff = f64::from(real_logit) - f64::from(spoof_logit);
    let probability = if diff >= 0.0 {
        1.0 / (1.0 + (-diff).exp())
    } else {
        let e = diff.exp();
        e / (1.0 + e)
    };
    Ok((probability as f32).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn fr_005_facenox_probability_matches_golden_softmax_values() {
        assert_close(liveness_probability(0.0, 0.0).unwrap(), 0.5);
        assert_close(liveness_probability(3.0, 3.0).unwrap(), 0.5);
        // sigmoid(2) and sigmoid(-2).
        assert_close(liveness_probability(2.0, 0.0).unwrap(), 0.880_797_1);
        assert_close(liveness_probability(0.0, 2.0).unwrap(), 0.119_202_92);
        assert_close(liveness_probability(1.5, -0.5).unwrap(), 0.880_797_1);
        // Real logit first: a larger real logit means more likely live.
        assert!(liveness_probability(4.0, -1.0).unwrap() > 0.99);
        assert!(liveness_probability(-1.0, 4.0).unwrap() < 0.01);
    }

    #[test]
    fn fr_005_facenox_probability_stays_in_unit_range_at_extremes() {
        for (real, spoof) in [
            (1000.0, -1000.0),
            (-1000.0, 1000.0),
            (f32::MAX, f32::MIN),
            (f32::MIN, f32::MAX),
        ] {
            let p = liveness_probability(real, spoof).unwrap();
            assert!((0.0..=1.0).contains(&p), "{real} {spoof} -> {p}");
        }
        assert_eq!(liveness_probability(1000.0, -1000.0).unwrap(), 1.0);
        assert_eq!(liveness_probability(-1000.0, 1000.0).unwrap(), 0.0);
    }

    #[test]
    fn fr_005_facenox_probability_rejects_non_finite_logits() {
        for (real, spoof) in [
            (f32::NAN, 0.0),
            (0.0, f32::NAN),
            (f32::INFINITY, 0.0),
            (0.0, f32::NEG_INFINITY),
        ] {
            assert_eq!(
                liveness_probability(real, spoof),
                Err(RecognitionError::NonFinite)
            );
        }
    }

    #[test]
    fn fr_005_facenox_output_must_be_one_by_two() {
        assert_eq!(
            logits_from_output(&[1, 2], &[1.25, -0.5]).unwrap(),
            [1.25, -0.5]
        );
        for (shape, data) in [
            (&[1, 3][..], &[0.0, 0.0, 0.0][..]),
            (&[2, 2], &[0.0; 4]),
            (&[2], &[0.0, 0.0]),
            (&[1, 2], &[0.0]),
        ] {
            let err = logits_from_output(shape, data).unwrap_err();
            assert!(
                matches!(
                    err,
                    RecognitionError::UnexpectedModel {
                        model: "facenox",
                        ..
                    }
                ),
                "{shape:?}"
            );
        }
    }

    #[test]
    fn fr_005_facenox_missing_weights_is_a_typed_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = FacenoxAntiSpoof::from_models_dir(dir.path(), RecognitionConfig::default())
            .unwrap_err();
        assert_eq!(
            err,
            RecognitionError::ModelMissing {
                model: "facenox",
                path: dir.path().join("facenox_antispoof_98_20.onnx"),
            }
        );
    }

    #[test]
    fn fr_005_facenox_rejects_a_file_that_is_not_onnx() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.onnx");
        std::fs::write(&path, b"not an onnx graph").unwrap();
        let err = FacenoxAntiSpoof::from_file(&path, RecognitionConfig::default()).unwrap_err();
        assert!(matches!(err, RecognitionError::Runtime(_)), "{err:?}");
    }
}
