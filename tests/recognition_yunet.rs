//! `YuNet 2023mar` inference against the real downloaded weights (`FR-004`,
//! ADR 0003).
//!
//! The weights stay out of Git, so each test skips cleanly when
//! `face_detection_yunet_2023mar.onnx` is not in `MODELS_DIR` (default
//! `models/`). Fetch it with `cargo run -- models download`.
//!
//! Set `FACERECOG_YUNET_SAMPLE_IMAGE` to a local JPEG or PNG with at least
//! one face to also check a positive detection and both crops. Never commit
//! such an image.

use std::path::PathBuf;

use facerecog::recognition::{
    AlignedCrop112, AlignedCrop128, RgbFrame, YUNET_2023MAR, YuNetConfig, YuNetDetector,
    align_detection_112, crop_detection_128, decode_image_bytes,
};

fn models_dir() -> PathBuf {
    std::env::var_os("MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models"))
}

/// The detector, or `None` (with a note) when the weights are absent.
fn detector() -> Option<YuNetDetector> {
    let dir = models_dir();
    if !YUNET_2023MAR.path_in(&dir).is_file() {
        eprintln!(
            "skipping: {} not found in {}; run `cargo run -- models download`",
            YUNET_2023MAR.file_name,
            dir.display()
        );
        return None;
    }
    Some(YuNetDetector::from_models_dir(&dir, YuNetConfig::default()).expect("load YuNet"))
}

#[test]
fn fr_004_real_yunet_loads_with_fixed_640_input() {
    let Some(detector) = detector() else { return };
    assert_eq!(detector.input_size(), (640, 640));
    assert_eq!(detector.model_version(), "yunet-2023mar");
    assert_eq!(detector.config().intra_threads, 4);
}

#[test]
fn fr_004_real_yunet_finds_zero_faces_in_blank_and_synthetic_frames() {
    let Some(detector) = detector() else { return };
    let blank = RgbFrame::from_raw(640, 480, vec![128; 640 * 480 * 3]).unwrap();
    let mut gradient = Vec::with_capacity(1280 * 720 * 3);
    for y in 0..720u32 {
        for x in 0..1280u32 {
            gradient.extend([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8]);
        }
    }
    let gradient = RgbFrame::from_raw(1280, 720, gradient).unwrap();
    let tiny = RgbFrame::from_raw(1, 1, vec![0, 0, 0]).unwrap();
    for frame in [blank, gradient, tiny] {
        let detections = detector.detect_frame(&frame).expect("detect");
        assert_eq!(detections.face_count(), 0, "{frame:?}");
        assert_eq!(
            (detections.frame_width(), detections.frame_height()),
            (frame.width(), frame.height())
        );
    }
}

#[test]
fn fr_004_real_yunet_detects_sample_faces_and_crops_them() {
    let Some(detector) = detector() else { return };
    let Some(path) = std::env::var_os("FACERECOG_YUNET_SAMPLE_IMAGE") else {
        eprintln!("skipping: FACERECOG_YUNET_SAMPLE_IMAGE is not set");
        return;
    };
    let frame = decode_image_bytes(&std::fs::read(path).expect("read sample")).expect("decode");
    let detections = detector.detect_frame(&frame).expect("detect");
    assert!(detections.face_count() >= 1, "expected at least one face");
    let scores: Vec<f32> = detections.faces().iter().map(|f| f.score).collect();
    assert!(scores.windows(2).all(|w| w[0] >= w[1]), "{scores:?}");

    for face in detections.faces() {
        let b = face.bbox;
        let l = face.landmarks;
        println!(
            "face score={:.4} box=({:.1}, {:.1}, {:.1}, {:.1}) right_eye=({:.1}, {:.1}) left_eye=({:.1}, {:.1}) nose=({:.1}, {:.1}) right_mouth=({:.1}, {:.1}) left_mouth=({:.1}, {:.1})",
            face.score,
            b.x,
            b.y,
            b.width,
            b.height,
            l.right_eye.x,
            l.right_eye.y,
            l.left_eye.x,
            l.left_eye.y,
            l.nose_tip.x,
            l.nose_tip.y,
            l.right_mouth.x,
            l.right_mouth.y,
            l.left_mouth.x,
            l.left_mouth.y,
        );
        // On an unmirrored frame the subject's right eye is on image left.
        assert!(l.right_eye.x < l.left_eye.x);
        assert!(l.nose_tip.y > l.right_eye.y);

        let aligned = align_detection_112(&frame, face).expect("align 112");
        assert_eq!(aligned.to_auraface_input().len(), 3 * 112 * 112);
        assert_eq!(AlignedCrop112::TENSOR_SHAPE, [1, 3, 112, 112]);
        let crop = crop_detection_128(&frame, face).expect("crop 128");
        assert_eq!(crop.to_facenox_input().len(), 3 * 128 * 128);
        assert_eq!(AlignedCrop128::TENSOR_SHAPE, [1, 3, 128, 128]);
    }

    // Same frame, same answer.
    assert_eq!(detector.detect_frame(&frame).expect("detect"), detections);
}
