//! `facenox` liveness and `AuraFace glintr100` embeddings against the real
//! downloaded weights (`FR-005`, ADR 0003).
//!
//! The weights stay out of Git, so each test skips cleanly when
//! `facenox_antispoof_98_20.onnx` or `auraface_v1_glintr100.onnx` is not in
//! `MODELS_DIR` (default `models/`). Fetch them with
//! `cargo run -- models download`.
//!
//! Set `FACERECOG_RECOGNITION_SAMPLE_IMAGE` to a local JPEG or PNG with one
//! clear face (this also needs the `YuNet` weights) to check the full
//! detect, crop, liveness, and embed path on a real face. Never commit such
//! an image.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use facerecog::recognition::{
    AURAFACE_GLINTR100, AlignedCrop112, AlignedCrop128, AuraFaceEmbedder, EMBEDDING_DIM,
    FACENOX_ANTISPOOF_98_20, FaceRecognizer, FacenoxAntiSpoof, OnnxFaceRecognizer,
    RecognitionConfig, YUNET_2023MAR, YuNetConfig, YuNetDetector, align_detection_112,
    crop_detection_128, decode_image_bytes, liveness_probability,
};

fn models_dir() -> PathBuf {
    std::env::var_os("MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models"))
}

/// The recognizer, or `None` (with a note) when either weight file is
/// absent.
fn recognizer() -> Option<OnnxFaceRecognizer> {
    let dir = models_dir();
    for spec in [FACENOX_ANTISPOOF_98_20, AURAFACE_GLINTR100] {
        if !spec.path_in(&dir).is_file() {
            eprintln!(
                "skipping: {} not found in {}; run `cargo run -- models download`",
                spec.file_name,
                dir.display()
            );
            return None;
        }
    }
    Some(
        OnnxFaceRecognizer::from_models_dir(&dir, RecognitionConfig::default())
            .expect("load facenox and AuraFace"),
    )
}

/// A deterministic synthetic `SIZE x SIZE` RGB pattern. `seed` shifts it.
fn pattern(size: usize, seed: usize) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(size * size * 3);
    for y in 0..size {
        for x in 0..size {
            rgb.extend([
                ((x * 2 + seed) % 256) as u8,
                ((y * 2 + seed * 3) % 256) as u8,
                ((x + y + seed * 7) % 256) as u8,
            ]);
        }
    }
    rgb
}

fn crop112(seed: usize) -> AlignedCrop112 {
    AlignedCrop112::from_rgb_bytes(pattern(112, seed)).unwrap()
}

fn crop128(seed: usize) -> AlignedCrop128 {
    AlignedCrop128::from_rgb_bytes(pattern(128, seed)).unwrap()
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|v| v.to_bits()).collect()
}

#[test]
fn fr_005_real_models_load_with_model_versions() {
    let Some(recognizer) = recognizer() else {
        return;
    };
    assert_eq!(
        recognizer.liveness_model_version(),
        "facenox-antispoof-98.20"
    );
    assert_eq!(
        recognizer.embedding_model_version(),
        "auraface-v1-glintr100"
    );
    assert_eq!(recognizer.liveness().config().intra_threads, 4);
    assert_eq!(recognizer.embedder().config().intra_threads, 4);
}

#[test]
fn fr_005_real_auraface_returns_deterministic_unit_512_embeddings() {
    let Some(recognizer) = recognizer() else {
        return;
    };
    let first = recognizer.extract_embedding(&crop112(0)).expect("embed");
    let again = recognizer.extract_embedding(&crop112(0)).expect("embed");
    assert_eq!(first.vector.as_slice().len(), EMBEDDING_DIM);
    assert_eq!(first.model_version, "auraface-v1-glintr100");
    assert!(
        (first.vector.norm() - 1.0).abs() < 1e-4,
        "{}",
        first.vector.norm()
    );
    assert!(first.vector.as_slice().iter().all(|v| v.is_finite()));
    assert_eq!(bits(first.vector.as_slice()), bits(again.vector.as_slice()));
    assert!((first.similarity(&again).unwrap() - 1.0).abs() < 1e-5);

    let other = recognizer.extract_embedding(&crop112(40)).expect("embed");
    assert!((other.vector.norm() - 1.0).abs() < 1e-4);
    assert!(first.similarity(&other).unwrap() < 0.999);

    // Guards the `(byte - 127.5) / 127.5` input scaling: fed raw `0..=255`
    // pixels, AuraFace collapses and scores unrelated crops above 0.9.
    let gray = AlignedCrop112::from_rgb_bytes(vec![128; 112 * 112 * 3]).unwrap();
    let gray = recognizer.extract_embedding(&gray).expect("embed");
    let similarity = first.similarity(&gray).unwrap();
    assert!(similarity < 0.5, "pattern vs gray similarity {similarity}");
}

#[test]
fn fr_005_real_facenox_returns_deterministic_probability() {
    let Some(recognizer) = recognizer() else {
        return;
    };
    for seed in [0, 40, 90] {
        let crop = crop128(seed);
        let score = recognizer.evaluate_liveness(&crop).expect("liveness");
        let again = recognizer.evaluate_liveness(&crop).expect("liveness");
        assert!((0.0..=1.0).contains(&score.probability()), "{score:?}");
        assert_eq!(score.probability().to_bits(), again.probability().to_bits());
        assert_eq!(score.model_version(), "facenox-antispoof-98.20");

        let [real, spoof] = recognizer.liveness().logits(&crop).expect("logits");
        assert!(real.is_finite() && spoof.is_finite());
        assert_eq!(
            liveness_probability(real, spoof).unwrap(),
            score.probability()
        );
    }
}

#[test]
fn fr_005_nfr_008_real_recognizer_is_consistent_across_concurrent_kiosks() {
    let Some(recognizer) = recognizer() else {
        return;
    };
    let shared: Arc<dyn FaceRecognizer> = Arc::new(recognizer);
    let expected_embedding = bits(
        shared
            .extract_embedding(&crop112(5))
            .unwrap()
            .vector
            .as_slice(),
    );
    let expected_liveness = shared.evaluate_liveness(&crop128(5)).unwrap().probability();

    let handles: Vec<_> = (0..4)
        .map(|_| {
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                let embedding = shared.extract_embedding(&crop112(5)).unwrap();
                let liveness = shared.evaluate_liveness(&crop128(5)).unwrap();
                (bits(embedding.vector.as_slice()), liveness.probability())
            })
        })
        .collect();
    for handle in handles {
        let (embedding, liveness) = handle.join().expect("kiosk thread");
        assert_eq!(embedding, expected_embedding);
        assert_eq!(liveness.to_bits(), expected_liveness.to_bits());
    }
}

#[test]
fn adr_0003_real_models_load_individually_beside_yunet() {
    let dir = models_dir();
    if !YUNET_2023MAR.path_in(&dir).is_file() {
        eprintln!("skipping: {} not found", YUNET_2023MAR.file_name);
        return;
    }
    let Some(_recognizer) = recognizer() else {
        return;
    };
    // Every session shares the one process-wide ONNX Runtime environment, so
    // extra sessions of each model load side by side.
    let _detector = YuNetDetector::from_models_dir(&dir, YuNetConfig::default()).expect("YuNet");
    let facenox = FacenoxAntiSpoof::from_models_dir(&dir, RecognitionConfig { intra_threads: 1 })
        .expect("facenox");
    let auraface = AuraFaceEmbedder::from_models_dir(&dir, RecognitionConfig { intra_threads: 1 })
        .expect("AuraFace");
    let swapped = OnnxFaceRecognizer::new(facenox, auraface);
    assert_eq!(
        swapped.embedding_model_version(),
        AURAFACE_GLINTR100.model_version
    );
}

#[test]
fn fr_005_real_sample_face_gets_liveness_and_a_stable_embedding() {
    let Some(recognizer) = recognizer() else {
        return;
    };
    let Some(path) = std::env::var_os("FACERECOG_RECOGNITION_SAMPLE_IMAGE") else {
        eprintln!("skipping: FACERECOG_RECOGNITION_SAMPLE_IMAGE is not set");
        return;
    };
    let dir = models_dir();
    let detector = YuNetDetector::from_models_dir(&dir, YuNetConfig::default()).expect("YuNet");
    let frame = decode_image_bytes(&std::fs::read(path).expect("read sample")).expect("decode");
    let detections = detector.detect_frame(&frame).expect("detect");
    let face = detections.best().expect("expected a face");

    let aligned = align_detection_112(&frame, face).expect("align");
    let padded = crop_detection_128(&frame, face).expect("crop");

    let score = recognizer.evaluate_liveness(&padded).expect("liveness");
    assert!((0.0..=1.0).contains(&score.probability()));
    eprintln!("sample liveness probability: {:.4}", score.probability());

    let embedding = recognizer.extract_embedding(&aligned).expect("embed");
    assert!((embedding.vector.norm() - 1.0).abs() < 1e-4);

    // A mirrored face is still the same face: AuraFace should agree with
    // itself far above chance (unrelated faces sit near 0).
    let mut mirrored = Vec::with_capacity(112 * 112 * 3);
    for y in 0..112 {
        for x in (0..112).rev() {
            mirrored.extend(aligned.pixel(x, y).unwrap());
        }
    }
    let mirrored = AlignedCrop112::from_rgb_bytes(mirrored).unwrap();
    let mirrored = recognizer.extract_embedding(&mirrored).expect("embed");
    let similarity = embedding.similarity(&mirrored).unwrap();
    eprintln!("sample mirror similarity: {similarity:.4}");
    assert!(similarity > 0.5, "mirror similarity {similarity}");

    // And a face is nothing like a flat gray crop.
    let gray = AlignedCrop112::from_rgb_bytes(vec![128; 112 * 112 * 3]).unwrap();
    let gray = recognizer.extract_embedding(&gray).expect("embed");
    let similarity = embedding.similarity(&gray).unwrap();
    eprintln!("sample vs gray similarity: {similarity:.4}");
    assert!(similarity < 0.3, "face vs gray similarity {similarity}");
}
