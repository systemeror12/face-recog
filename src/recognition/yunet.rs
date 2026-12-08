//! `YuNet 2023mar` face detection with 5-point landmarks (`FR-004`,
//! ADR 0003).
//!
//! The pipeline has three steps, and only the middle one needs the ONNX
//! weights:
//!
//! 1. [`decode_image_bytes`] turns JPEG or PNG bytes into an [`RgbFrame`],
//!    returning a typed [`ImageDecodeError`] for empty, corrupt, unsupported,
//!    or oversized input instead of panicking.
//! 2. [`YuNetDetector`] letterboxes the frame into the model's fixed
//!    `1x3x640x640` input (BGR, `0..=255` floats, zero padding at the right
//!    and bottom, as OpenCV's `FaceDetectorYN` feeds it) and runs it through
//!    ONNX Runtime on the CPU.
//! 3. The raw stride-8/16/32 outputs are decoded the way OpenCV's
//!    `FaceDetectorYN` does it (score is `sqrt(cls * obj)`, boxes and
//!    landmarks are anchor offsets scaled by the stride), filtered by the
//!    score threshold, reduced with non-maximum suppression, and mapped back
//!    into frame pixels.
//!
//! [`FaceDetections`] always lists faces sorted by descending score, so the
//! first face is the best one and `face_count` drives the Kiosk multi-face
//! guard (`FR-004`). Code that only needs detections, such as the `T24`
//! stability tracker, can depend on the [`FaceDetector`] trait and swap in a
//! fake in tests.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;

use super::YUNET_2023MAR;
use super::align::sample_bilinear_clamped;

/// Largest accepted frame width or height, in pixels. Kiosk frames are far
/// smaller. The cap stops a hostile upload from forcing a huge allocation.
pub const MAX_FRAME_DIMENSION: u32 = 8192;

/// Largest decoder allocation, in bytes.
const MAX_DECODE_ALLOC_BYTES: u64 = 256 * 1024 * 1024;

/// Feature map strides of the `YuNet` heads, in output order.
const STRIDES: [usize; 3] = [8, 16, 32];

/// Fallback input size for a `YuNet` build with dynamic input dimensions.
const DEFAULT_INPUT_SIZE: usize = 640;

// ---------------------------------------------------------------------------
// Frames and decoding
// ---------------------------------------------------------------------------

/// A decoded camera frame or photo: 8-bit RGB, row-major, no padding
/// (`width * height * 3` bytes).
#[derive(Clone, PartialEq, Eq)]
pub struct RgbFrame {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl RgbFrame {
    /// Wraps raw interleaved RGB bytes. Fails when either dimension is zero
    /// or larger than [`MAX_FRAME_DIMENSION`], or when `data` is not exactly
    /// `width * height * 3` bytes long.
    pub fn from_raw(width: u32, height: u32, data: Vec<u8>) -> Result<Self, ImageDecodeError> {
        if width == 0 || height == 0 {
            return Err(ImageDecodeError::EmptyImage);
        }
        if width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION {
            return Err(ImageDecodeError::TooLarge { width, height });
        }
        let expected = width as usize * height as usize * 3;
        if data.len() != expected {
            return Err(ImageDecodeError::BufferSize {
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// Frame width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Frame height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Interleaved RGB bytes, row-major.
    pub fn as_rgb_bytes(&self) -> &[u8] {
        &self.data
    }

    /// Consumes the frame and returns its RGB bytes.
    pub fn into_rgb_bytes(self) -> Vec<u8> {
        self.data
    }

    /// The `[r, g, b]` value at `(x, y)`, or `None` outside the frame.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 3;
        Some([self.data[i], self.data[i + 1], self.data[i + 2]])
    }
}

impl std::fmt::Debug for RgbFrame {
    // Never dump pixel data into logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RgbFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// Why image bytes could not become an [`RgbFrame`].
#[derive(Debug, thiserror::Error)]
pub enum ImageDecodeError {
    /// No bytes, or an image with a zero dimension.
    #[error("image is empty")]
    EmptyImage,
    /// The bytes are not a JPEG or PNG image.
    #[error("unsupported or unrecognized image format")]
    UnsupportedFormat,
    /// The bytes look like a supported format but fail to decode.
    #[error("image data is corrupt: {0}")]
    Corrupt(String),
    /// The image exceeds [`MAX_FRAME_DIMENSION`] or the decoder memory cap.
    #[error("image is too large ({width}x{height})")]
    TooLarge {
        /// Reported width, or 0 when the decoder hit its memory cap first.
        width: u32,
        /// Reported height, or 0 when the decoder hit its memory cap first.
        height: u32,
    },
    /// A raw buffer has the wrong length for its dimensions.
    #[error("RGB buffer holds {actual} bytes, expected {expected}")]
    BufferSize {
        /// `width * height * 3`.
        expected: usize,
        /// Length of the buffer passed in.
        actual: usize,
    },
}

/// Decodes JPEG or PNG bytes into an [`RgbFrame`].
///
/// Applies the EXIF orientation, so phone photos come out upright, and drops
/// any alpha channel. Corrupt, truncated, unsupported, and oversized inputs
/// return an [`ImageDecodeError`] and never panic.
pub fn decode_image_bytes(bytes: &[u8]) -> Result<RgbFrame, ImageDecodeError> {
    if bytes.is_empty() {
        return Err(ImageDecodeError::EmptyImage);
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| ImageDecodeError::Corrupt(err.to_string()))?;
    if reader.format().is_none() {
        return Err(ImageDecodeError::UnsupportedFormat);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_FRAME_DIMENSION);
    limits.max_image_height = Some(MAX_FRAME_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);

    let mut decoder = reader.into_decoder().map_err(map_image_error)?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(ImageDecodeError::EmptyImage);
    }
    if width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION {
        return Err(ImageDecodeError::TooLarge { width, height });
    }
    let orientation = decoder.orientation().map_err(map_image_error)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(map_image_error)?;
    image.apply_orientation(orientation);

    let rgb = image.into_rgb8();
    let (width, height) = rgb.dimensions();
    RgbFrame::from_raw(width, height, rgb.into_raw())
}

fn map_image_error(err: image::ImageError) -> ImageDecodeError {
    use image::ImageError;
    match err {
        ImageError::Unsupported(_) => ImageDecodeError::UnsupportedFormat,
        // The decoder hit a dimension or memory cap before reporting a size.
        ImageError::Limits(_) => ImageDecodeError::TooLarge {
            width: 0,
            height: 0,
        },
        other => ImageDecodeError::Corrupt(other.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Detection types
// ---------------------------------------------------------------------------

/// A point in frame pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point2 {
    /// Horizontal position, pixels from the left edge.
    pub x: f32,
    /// Vertical position, pixels from the top edge.
    pub y: f32,
}

impl Point2 {
    /// Builds a point.
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// An axis-aligned face box in frame pixel coordinates. `YuNet` boxes may
/// extend past the frame edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundingBox {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl BoundingBox {
    /// Builds a box from its top-left corner and size.
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Center point.
    pub fn center(&self) -> Point2 {
        Point2::new(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// Area in square pixels (0 for an empty or inverted box).
    pub fn area(&self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    /// Intersection over union with `other`, in `0.0..=1.0`.
    pub fn iou(&self, other: &BoundingBox) -> f32 {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        let intersection = (right - left).max(0.0) * (bottom - top).max(0.0);
        let union = self.area() + other.area() - intersection;
        if union <= 0.0 {
            0.0
        } else {
            intersection / union
        }
    }

    fn scaled(&self, factor: f32) -> Self {
        Self::new(
            self.x * factor,
            self.y * factor,
            self.width * factor,
            self.height * factor,
        )
    }
}

/// The five `YuNet` landmarks, in frame pixel coordinates.
///
/// "Right" and "left" are the subject's own sides, as in OpenCV, so on an
/// unmirrored camera frame `right_eye` sits on the image's left. This is the
/// same order as the ArcFace alignment template.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Landmarks5 {
    /// Center of the subject's right eye.
    pub right_eye: Point2,
    /// Center of the subject's left eye.
    pub left_eye: Point2,
    /// Tip of the nose.
    pub nose_tip: Point2,
    /// Right corner of the mouth.
    pub right_mouth: Point2,
    /// Left corner of the mouth.
    pub left_mouth: Point2,
}

impl Landmarks5 {
    /// The landmarks in model order: right eye, left eye, nose tip, right
    /// mouth corner, left mouth corner.
    pub fn to_array(&self) -> [Point2; 5] {
        [
            self.right_eye,
            self.left_eye,
            self.nose_tip,
            self.right_mouth,
            self.left_mouth,
        ]
    }

    /// Builds landmarks from an array in model order.
    pub fn from_array(points: [Point2; 5]) -> Self {
        let [right_eye, left_eye, nose_tip, right_mouth, left_mouth] = points;
        Self {
            right_eye,
            left_eye,
            nose_tip,
            right_mouth,
            left_mouth,
        }
    }

    fn scaled(&self, factor: f32) -> Self {
        Self::from_array(
            self.to_array()
                .map(|p| Point2::new(p.x * factor, p.y * factor)),
        )
    }
}

/// One detected face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceDetection {
    /// Face box in frame pixels.
    pub bbox: BoundingBox,
    /// Detection confidence in `0.0..=1.0`.
    pub score: f32,
    /// Five facial landmarks in frame pixels.
    pub landmarks: Landmarks5,
}

/// All faces found in one frame, sorted by descending score.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceDetections {
    frame_width: u32,
    frame_height: u32,
    faces: Vec<FaceDetection>,
}

impl FaceDetections {
    /// Wraps detections for a `frame_width x frame_height` frame, sorting
    /// them by descending score. Useful for fakes of [`FaceDetector`].
    pub fn new(frame_width: u32, frame_height: u32, mut faces: Vec<FaceDetection>) -> Self {
        sort_by_score_desc(&mut faces);
        Self {
            frame_width,
            frame_height,
            faces,
        }
    }

    /// Width of the frame the faces were found in.
    pub fn frame_width(&self) -> u32 {
        self.frame_width
    }

    /// Height of the frame the faces were found in.
    pub fn frame_height(&self) -> u32 {
        self.frame_height
    }

    /// Faces sorted by descending score.
    pub fn faces(&self) -> &[FaceDetection] {
        &self.faces
    }

    /// Number of faces found (`FR-004` multi-face guard).
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// True when no face was found.
    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    /// The highest-scoring face, if any.
    pub fn best(&self) -> Option<&FaceDetection> {
        self.faces.first()
    }

    /// Consumes the set and returns the sorted faces.
    pub fn into_faces(self) -> Vec<FaceDetection> {
        self.faces
    }
}

/// Anything that finds faces in a frame. [`YuNetDetector`] is the production
/// implementation. Tests of downstream code can supply a fake.
pub trait FaceDetector: Send + Sync {
    /// Finds faces in `frame`, sorted by descending score.
    fn detect(&self, frame: &RgbFrame) -> Result<FaceDetections, DetectionError>;
}

// ---------------------------------------------------------------------------
// Detector
// ---------------------------------------------------------------------------

/// Tuning for [`YuNetDetector`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct YuNetConfig {
    /// ONNX Runtime intra-op CPU threads (ADR 0003 benchmarks use 4).
    pub intra_threads: usize,
    /// Minimum face score, in `0.0..=1.0`. OpenCV Zoo uses 0.9.
    pub score_threshold: f32,
    /// IoU above which a lower-scoring overlapping box is dropped, in
    /// `0.0..=1.0`. OpenCV Zoo uses 0.3.
    pub nms_threshold: f32,
    /// Most candidates kept, by score, before non-maximum suppression.
    pub top_k: usize,
}

impl Default for YuNetConfig {
    fn default() -> Self {
        Self {
            intra_threads: 4,
            score_threshold: 0.9,
            nms_threshold: 0.3,
            top_k: 5000,
        }
    }
}

impl YuNetConfig {
    fn validate(&self) -> Result<(), DetectionError> {
        if self.intra_threads == 0 {
            return Err(DetectionError::InvalidConfig(
                "intra_threads must be at least 1",
            ));
        }
        if !(0.0..=1.0).contains(&self.score_threshold) {
            return Err(DetectionError::InvalidConfig(
                "score_threshold must be within 0.0..=1.0",
            ));
        }
        if !(0.0..=1.0).contains(&self.nms_threshold) {
            return Err(DetectionError::InvalidConfig(
                "nms_threshold must be within 0.0..=1.0",
            ));
        }
        if self.top_k == 0 {
            return Err(DetectionError::InvalidConfig("top_k must be at least 1"));
        }
        Ok(())
    }
}

/// Why detection could not run.
#[derive(Debug, thiserror::Error)]
pub enum DetectionError {
    /// The model file is missing. Run `facerecog models download`.
    #[error("YuNet model not found at {path}; run `facerecog models download`")]
    ModelMissing {
        /// Expected model path.
        path: PathBuf,
    },
    /// A [`YuNetConfig`] value is out of range.
    #[error("invalid YuNet config: {0}")]
    InvalidConfig(&'static str),
    /// The ONNX file does not have the `YuNet 2023mar` inputs and outputs.
    #[error("unexpected YuNet model signature: {0}")]
    UnexpectedModel(String),
    /// ONNX Runtime failed to load or run the model.
    #[error("ONNX Runtime error: {0}")]
    Runtime(String),
}

fn runtime_error(err: impl std::fmt::Display) -> DetectionError {
    DetectionError::Runtime(err.to_string())
}

/// The `YuNet 2023mar` detector on ONNX Runtime's CPU execution provider.
///
/// One instance is safe to share across Kiosks (`Send + Sync`). Calls are
/// serialized on an internal lock, since an ONNX Runtime session runs one
/// inference at a time. Detection is CPU-bound (about 6 ms per frame on 4
/// threads, ADR 0003), so async callers should run it on a blocking thread.
pub struct YuNetDetector {
    session: Mutex<Session>,
    config: YuNetConfig,
    input_width: usize,
    input_height: usize,
}

impl std::fmt::Debug for YuNetDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("YuNetDetector")
            .field("config", &self.config)
            .field("input_width", &self.input_width)
            .field("input_height", &self.input_height)
            .finish_non_exhaustive()
    }
}

impl YuNetDetector {
    /// Loads `face_detection_yunet_2023mar.onnx` from `models_dir` (see
    /// [`ModelSpec::path_in`](super::ModelSpec::path_in)).
    pub fn from_models_dir(models_dir: &Path, config: YuNetConfig) -> Result<Self, DetectionError> {
        Self::from_file(&YUNET_2023MAR.path_in(models_dir), config)
    }

    /// Loads a `YuNet` ONNX file and checks its inputs and outputs.
    pub fn from_file(path: &Path, config: YuNetConfig) -> Result<Self, DetectionError> {
        config.validate()?;
        if !path.is_file() {
            return Err(DetectionError::ModelMissing {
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
        let (input_width, input_height) = check_signature(&session)?;
        Ok(Self {
            session: Mutex::new(session),
            config,
            input_width,
            input_height,
        })
    }

    /// The detector's settings.
    pub fn config(&self) -> &YuNetConfig {
        &self.config
    }

    /// Model input size as `(width, height)`; `(640, 640)` for 2023mar.
    pub fn input_size(&self) -> (usize, usize) {
        (self.input_width, self.input_height)
    }

    /// The `model_version` tag for Scan Events (`yunet-2023mar`).
    pub fn model_version(&self) -> &'static str {
        YUNET_2023MAR.model_version
    }

    /// Finds faces in `frame`, sorted by descending score.
    pub fn detect_frame(&self, frame: &RgbFrame) -> Result<FaceDetections, DetectionError> {
        let letterbox = Letterbox::fit(frame, self.input_width, self.input_height);
        let input = letterbox.to_bgr_nchw(frame);
        let tensor = Tensor::from_array(([1usize, 3, self.input_height, self.input_width], input))
            .map_err(runtime_error)?;

        let mut session = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        let outputs = session.run(ort::inputs![tensor]).map_err(runtime_error)?;

        let mut heads: Vec<&[f32]> = Vec::with_capacity(OUTPUT_NAMES.len());
        for name in OUTPUT_NAMES {
            let value = outputs.get(name).ok_or_else(|| {
                DetectionError::UnexpectedModel(format!("missing output `{name}`"))
            })?;
            let (_, data) = value.try_extract_tensor::<f32>().map_err(runtime_error)?;
            heads.push(data);
        }
        let raw = RawOutputs::from_heads(&heads)?;
        let candidates = decode_outputs(
            &raw,
            self.input_width,
            self.input_height,
            self.config.score_threshold,
        )?;
        let kept = non_max_suppression(candidates, self.config.nms_threshold, self.config.top_k);
        drop(outputs);
        drop(session);

        let faces = kept
            .into_iter()
            .map(|face| letterbox.to_frame(&face))
            .collect();
        Ok(FaceDetections::new(frame.width(), frame.height(), faces))
    }
}

impl FaceDetector for YuNetDetector {
    fn detect(&self, frame: &RgbFrame) -> Result<FaceDetections, DetectionError> {
        self.detect_frame(frame)
    }
}

/// Output names in the order [`RawOutputs::from_heads`] expects.
const OUTPUT_NAMES: [&str; 12] = [
    "cls_8", "cls_16", "cls_32", "obj_8", "obj_16", "obj_32", "bbox_8", "bbox_16", "bbox_32",
    "kps_8", "kps_16", "kps_32",
];

/// Checks the session has one `[1, 3, H, W]` float input and every `YuNet`
/// output, and returns the input `(width, height)`.
fn check_signature(session: &Session) -> Result<(usize, usize), DetectionError> {
    let [input] = session.inputs() else {
        return Err(DetectionError::UnexpectedModel(format!(
            "expected 1 input, found {}",
            session.inputs().len()
        )));
    };
    let shape = input
        .dtype()
        .tensor_shape()
        .ok_or_else(|| DetectionError::UnexpectedModel("input is not a tensor".to_string()))?;
    let dims: &[i64] = shape;
    let size = |dim: i64| -> Result<usize, DetectionError> {
        if dim <= 0 {
            return Ok(DEFAULT_INPUT_SIZE);
        }
        let dim = usize::try_from(dim).map_err(runtime_error)?;
        if dim % 32 != 0 {
            return Err(DetectionError::UnexpectedModel(format!(
                "input size {dim} is not a multiple of 32"
            )));
        }
        Ok(dim)
    };
    let (height, width) = match dims {
        [batch, 3, h, w] if *batch == 1 || *batch <= 0 => (size(*h)?, size(*w)?),
        other => {
            return Err(DetectionError::UnexpectedModel(format!(
                "expected input shape [1, 3, H, W], found {other:?}"
            )));
        }
    };
    for name in OUTPUT_NAMES {
        if !session.outputs().iter().any(|o| o.name() == name) {
            return Err(DetectionError::UnexpectedModel(format!(
                "missing output `{name}`"
            )));
        }
    }
    Ok((width, height))
}

// ---------------------------------------------------------------------------
// Preprocessing
// ---------------------------------------------------------------------------

/// How a frame maps into the model input: scaled by one factor to fit,
/// anchored at the top-left, with zero padding at the right and bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Letterbox {
    scale: f32,
    resized_width: usize,
    resized_height: usize,
    input_width: usize,
    input_height: usize,
}

impl Letterbox {
    fn fit(frame: &RgbFrame, input_width: usize, input_height: usize) -> Self {
        let scale = (input_width as f32 / frame.width() as f32)
            .min(input_height as f32 / frame.height() as f32);
        let resized_width = ((frame.width() as f32 * scale).round() as usize).clamp(1, input_width);
        let resized_height =
            ((frame.height() as f32 * scale).round() as usize).clamp(1, input_height);
        Self {
            scale,
            resized_width,
            resized_height,
            input_width,
            input_height,
        }
    }

    /// Resizes the frame with bilinear sampling (pixel-center aligned, as
    /// OpenCV `INTER_LINEAR`), rounds to 8 bits, and writes it as planar BGR
    /// floats in `0.0..=255.0`. Padding stays 0.
    fn to_bgr_nchw(self, frame: &RgbFrame) -> Vec<f32> {
        let plane = self.input_width * self.input_height;
        let mut out = vec![0.0f32; plane * 3];
        let sx = frame.width() as f32 / self.resized_width as f32;
        let sy = frame.height() as f32 / self.resized_height as f32;
        for y in 0..self.resized_height {
            let src_y = (y as f32 + 0.5) * sy - 0.5;
            for x in 0..self.resized_width {
                let src_x = (x as f32 + 0.5) * sx - 0.5;
                let [r, g, b] = sample_bilinear_clamped(frame, src_x, src_y);
                let i = y * self.input_width + x;
                out[i] = round_u8(b);
                out[plane + i] = round_u8(g);
                out[2 * plane + i] = round_u8(r);
            }
        }
        out
    }

    /// Maps a detection from model input pixels back to frame pixels.
    fn to_frame(self, face: &FaceDetection) -> FaceDetection {
        let inverse = 1.0 / self.scale;
        FaceDetection {
            bbox: face.bbox.scaled(inverse),
            score: face.score,
            landmarks: face.landmarks.scaled(inverse),
        }
    }
}

fn round_u8(value: f32) -> f32 {
    value.round().clamp(0.0, 255.0)
}

// ---------------------------------------------------------------------------
// Post-processing
// ---------------------------------------------------------------------------

/// Flat views of the twelve `YuNet` output tensors, indexed by stride
/// (8, 16, 32).
#[derive(Debug, Clone, Copy)]
struct RawOutputs<'a> {
    cls: [&'a [f32]; 3],
    obj: [&'a [f32]; 3],
    bbox: [&'a [f32]; 3],
    kps: [&'a [f32]; 3],
}

impl<'a> RawOutputs<'a> {
    /// Takes heads in [`OUTPUT_NAMES`] order.
    fn from_heads(heads: &[&'a [f32]]) -> Result<Self, DetectionError> {
        let [c8, c16, c32, o8, o16, o32, b8, b16, b32, k8, k16, k32] = heads else {
            return Err(DetectionError::UnexpectedModel(format!(
                "expected 12 outputs, found {}",
                heads.len()
            )));
        };
        Ok(Self {
            cls: [c8, c16, c32],
            obj: [o8, o16, o32],
            bbox: [b8, b16, b32],
            kps: [k8, k16, k32],
        })
    }
}

/// Decodes raw outputs for an `input_width x input_height` input into
/// candidate faces at or above `score_threshold`, in model input pixels and
/// in anchor order. Mirrors OpenCV `FaceDetectorYN::postProcess`.
fn decode_outputs(
    raw: &RawOutputs<'_>,
    input_width: usize,
    input_height: usize,
    score_threshold: f32,
) -> Result<Vec<FaceDetection>, DetectionError> {
    let mut faces = Vec::new();
    for (level, stride) in STRIDES.into_iter().enumerate() {
        let cols = input_width / stride;
        let rows = input_height / stride;
        let anchors = cols * rows;
        let (cls, obj, bbox, kps) = (
            raw.cls[level],
            raw.obj[level],
            raw.bbox[level],
            raw.kps[level],
        );
        if cls.len() != anchors
            || obj.len() != anchors
            || bbox.len() != anchors * 4
            || kps.len() != anchors * 10
        {
            return Err(DetectionError::UnexpectedModel(format!(
                "stride {stride} outputs do not match {anchors} anchors"
            )));
        }
        let s = stride as f32;
        for row in 0..rows {
            for col in 0..cols {
                let idx = row * cols + col;
                let score = (cls[idx].clamp(0.0, 1.0) * obj[idx].clamp(0.0, 1.0)).sqrt();
                if score.is_nan() || score < score_threshold {
                    continue;
                }
                let (c, r) = (col as f32, row as f32);
                let b = &bbox[idx * 4..idx * 4 + 4];
                let cx = (c + b[0]) * s;
                let cy = (r + b[1]) * s;
                let w = b[2].exp() * s;
                let h = b[3].exp() * s;
                let k = &kps[idx * 10..idx * 10 + 10];
                let point = |n: usize| Point2::new((k[2 * n] + c) * s, (k[2 * n + 1] + r) * s);
                let face = FaceDetection {
                    bbox: BoundingBox::new(cx - w / 2.0, cy - h / 2.0, w, h),
                    score,
                    landmarks: Landmarks5::from_array([
                        point(0),
                        point(1),
                        point(2),
                        point(3),
                        point(4),
                    ]),
                };
                if is_finite(&face) {
                    faces.push(face);
                }
            }
        }
    }
    Ok(faces)
}

fn is_finite(face: &FaceDetection) -> bool {
    let b = face.bbox;
    [b.x, b.y, b.width, b.height].iter().all(|v| v.is_finite())
        && face
            .landmarks
            .to_array()
            .iter()
            .all(|p| p.x.is_finite() && p.y.is_finite())
}

/// Sorts by descending score. Ties keep their input order, so results are
/// deterministic.
fn sort_by_score_desc(faces: &mut [FaceDetection]) {
    faces.sort_by(|a, b| b.score.total_cmp(&a.score));
}

/// Greedy non-maximum suppression: keeps the best `top_k` candidates by
/// score, then drops any box whose IoU with an already kept box exceeds
/// `nms_threshold`. Returns faces sorted by descending score.
fn non_max_suppression(
    mut candidates: Vec<FaceDetection>,
    nms_threshold: f32,
    top_k: usize,
) -> Vec<FaceDetection> {
    sort_by_score_desc(&mut candidates);
    candidates.truncate(top_k);
    let mut kept: Vec<FaceDetection> = Vec::new();
    for candidate in candidates {
        if kept
            .iter()
            .all(|k| k.bbox.iou(&candidate.bbox) <= nms_threshold)
        {
            kept.push(candidate);
        }
    }
    kept
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: usize = 640;

    /// Owned synthetic `YuNet` outputs for a 640x640 input, all anchors at
    /// score 0 until a face is planted.
    struct FakeOutputs {
        cls: [Vec<f32>; 3],
        obj: [Vec<f32>; 3],
        bbox: [Vec<f32>; 3],
        kps: [Vec<f32>; 3],
    }

    impl FakeOutputs {
        fn empty() -> Self {
            let anchors = STRIDES.map(|s| (INPUT / s) * (INPUT / s));
            Self {
                cls: anchors.map(|n| vec![0.0; n]),
                obj: anchors.map(|n| vec![0.0; n]),
                bbox: anchors.map(|n| vec![0.0; n * 4]),
                kps: anchors.map(|n| vec![0.0; n * 10]),
            }
        }

        /// Plants a face on one anchor. `bbox` is `[dx, dy, log_w, log_h]`
        /// and `kps` holds five `(dx, dy)` offsets, both in stride units.
        fn plant(
            &mut self,
            (level, row, col): (usize, usize, usize),
            cls: f32,
            obj: f32,
            bbox: [f32; 4],
            kps: [f32; 10],
        ) {
            let cols = INPUT / STRIDES[level];
            let idx = row * cols + col;
            self.cls[level][idx] = cls;
            self.obj[level][idx] = obj;
            self.bbox[level][idx * 4..idx * 4 + 4].copy_from_slice(&bbox);
            self.kps[level][idx * 10..idx * 10 + 10].copy_from_slice(&kps);
        }

        fn raw(&self) -> RawOutputs<'_> {
            RawOutputs {
                cls: [&self.cls[0], &self.cls[1], &self.cls[2]],
                obj: [&self.obj[0], &self.obj[1], &self.obj[2]],
                bbox: [&self.bbox[0], &self.bbox[1], &self.bbox[2]],
                kps: [&self.kps[0], &self.kps[1], &self.kps[2]],
            }
        }

        fn detect(&self, config: &YuNetConfig) -> Vec<FaceDetection> {
            let candidates =
                decode_outputs(&self.raw(), INPUT, INPUT, config.score_threshold).unwrap();
            non_max_suppression(candidates, config.nms_threshold, config.top_k)
        }
    }

    const KPS: [f32; 10] = [-0.5, -0.5, 0.5, -0.5, 0.0, 0.0, -0.4, 0.5, 0.4, 0.5];

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-4,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn fr_004_decode_zero_faces_when_all_scores_are_below_threshold() {
        let mut outputs = FakeOutputs::empty();
        // sqrt(0.8 * 0.9) = 0.849 < 0.9.
        outputs.plant((1, 10, 10), 0.8, 0.9, [0.0; 4], KPS);
        assert!(outputs.detect(&YuNetConfig::default()).is_empty());
    }

    #[test]
    fn fr_004_decode_single_face_golden_box_landmarks_and_score() {
        let mut outputs = FakeOutputs::empty();
        // Stride 16, row 12, col 20. ln(4) makes the box 64 px wide.
        let ln4 = 4.0f32.ln();
        outputs.plant((1, 12, 20), 0.98, 0.96, [0.25, -0.5, ln4, ln4 + 0.5], KPS);
        let faces = outputs.detect(&YuNetConfig::default());
        assert_eq!(faces.len(), 1);
        let face = faces[0];

        assert_close(face.score, (0.98f32 * 0.96).sqrt());
        // cx = (20 + 0.25) * 16 = 324, cy = (12 - 0.5) * 16 = 184.
        let w = 64.0;
        let h = 0.5f32.exp() * 64.0;
        assert_close(face.bbox.width, w);
        assert_close(face.bbox.height, h);
        assert_close(face.bbox.x, 324.0 - w / 2.0);
        assert_close(face.bbox.y, 184.0 - h / 2.0);
        // Landmarks are (offset + anchor) * stride.
        assert_close(face.landmarks.right_eye.x, (20.0 - 0.5) * 16.0);
        assert_close(face.landmarks.right_eye.y, (12.0 - 0.5) * 16.0);
        assert_close(face.landmarks.left_eye.x, (20.0 + 0.5) * 16.0);
        assert_close(face.landmarks.nose_tip.x, 320.0);
        assert_close(face.landmarks.nose_tip.y, 192.0);
        assert_close(face.landmarks.right_mouth.x, (20.0 - 0.4) * 16.0);
        assert_close(face.landmarks.left_mouth.y, (12.0 + 0.5) * 16.0);
    }

    #[test]
    fn fr_004_decode_clamps_scores_and_drops_non_finite_values() {
        let mut outputs = FakeOutputs::empty();
        // Scores above 1 clamp to 1.
        outputs.plant((0, 5, 5), 1.7, 2.0, [0.0; 4], KPS);
        // A NaN score and an infinite box never surface.
        outputs.plant((2, 3, 3), f32::NAN, 1.0, [0.0; 4], KPS);
        outputs.plant((2, 10, 10), 1.0, 1.0, [0.0, 0.0, f32::INFINITY, 0.0], KPS);
        let faces = outputs.detect(&YuNetConfig::default());
        assert_eq!(faces.len(), 1);
        assert_close(faces[0].score, 1.0);
    }

    #[test]
    fn fr_004_decode_multi_face_sorted_by_descending_score_with_nms() {
        let mut outputs = FakeOutputs::empty();
        let ln4 = 4.0f32.ln();
        // Two separate faces at stride 16.
        outputs.plant((1, 10, 8), 0.93, 0.93, [0.0, 0.0, ln4, ln4], KPS);
        outputs.plant((1, 10, 30), 0.99, 0.99, [0.0, 0.0, ln4, ln4], KPS);
        // A duplicate of the first face one anchor over (IoU 0.6), weaker.
        outputs.plant((1, 10, 9), 0.92, 0.92, [0.0, 0.0, ln4, ln4], KPS);
        // A third, small face at stride 8.
        outputs.plant((0, 70, 40), 0.95, 0.95, [0.0, 0.0, 0.0, 0.0], KPS);

        let faces = outputs.detect(&YuNetConfig::default());
        let scores: Vec<f32> = faces.iter().map(|f| f.score).collect();
        assert_eq!(
            faces.len(),
            3,
            "duplicate box should be suppressed: {scores:?}"
        );
        assert!(scores.windows(2).all(|w| w[0] >= w[1]), "{scores:?}");
        assert_close(scores[0], 0.99);
        assert_close(scores[1], 0.95);
        assert_close(scores[2], 0.93);
        assert_close(faces[2].bbox.center().x, 8.0 * 16.0);

        let detections = FaceDetections::new(640, 480, faces.clone());
        assert_eq!(detections.face_count(), 3);
        assert_eq!(detections.best(), Some(&faces[0]));
    }

    #[test]
    fn fr_004_nms_threshold_and_top_k_are_honored() {
        let mut outputs = FakeOutputs::empty();
        let ln4 = 4.0f32.ln();
        outputs.plant((1, 10, 8), 0.95, 0.95, [0.0, 0.0, ln4, ln4], KPS);
        outputs.plant((1, 10, 9), 0.94, 0.94, [0.0, 0.0, ln4, ln4], KPS);
        let loose = YuNetConfig {
            nms_threshold: 0.7,
            ..YuNetConfig::default()
        };
        assert_eq!(outputs.detect(&loose).len(), 2);
        let top_one = YuNetConfig {
            nms_threshold: 0.7,
            top_k: 1,
            ..YuNetConfig::default()
        };
        assert_eq!(outputs.detect(&top_one).len(), 1);
    }

    #[test]
    fn fr_004_decode_rejects_mismatched_output_lengths() {
        let mut outputs = FakeOutputs::empty();
        outputs.kps[2].pop();
        let err = decode_outputs(&outputs.raw(), INPUT, INPUT, 0.9).unwrap_err();
        assert!(matches!(err, DetectionError::UnexpectedModel(_)), "{err}");
        let short: [&[f32]; 3] = [&[], &[], &[]];
        assert!(RawOutputs::from_heads(&short).is_err());
    }

    #[test]
    fn fr_004_iou_golden_values() {
        let a = BoundingBox::new(0.0, 0.0, 10.0, 10.0);
        assert_close(a.iou(&a), 1.0);
        assert_close(a.iou(&BoundingBox::new(5.0, 0.0, 10.0, 10.0)), 50.0 / 150.0);
        assert_close(a.iou(&BoundingBox::new(20.0, 20.0, 5.0, 5.0)), 0.0);
        assert_close(a.iou(&BoundingBox::new(0.0, 0.0, 0.0, 0.0)), 0.0);
    }

    #[test]
    fn fr_004_letterbox_fits_frame_top_left_and_maps_back() {
        // 1280x720 halves into 640x360 with 280 rows of zero padding.
        let frame = RgbFrame::from_raw(1280, 720, vec![0; 1280 * 720 * 3]).unwrap();
        let letterbox = Letterbox::fit(&frame, 640, 640);
        assert_close(letterbox.scale, 0.5);
        assert_eq!(
            (letterbox.resized_width, letterbox.resized_height),
            (640, 360)
        );

        let model_face = FaceDetection {
            bbox: BoundingBox::new(100.0, 50.0, 60.0, 80.0),
            score: 0.95,
            landmarks: Landmarks5::from_array([Point2::new(110.0, 70.0); 5]),
        };
        let mapped = letterbox.to_frame(&model_face);
        assert_eq!(mapped.bbox, BoundingBox::new(200.0, 100.0, 120.0, 160.0));
        assert_eq!(mapped.landmarks.nose_tip, Point2::new(220.0, 140.0));
        assert_eq!(mapped.score, 0.95);
    }

    #[test]
    fn fr_004_preprocess_writes_planar_bgr_with_zero_padding() {
        // 2x1 frame: a red pixel then a blue pixel, upscaled into 64x64.
        let frame = RgbFrame::from_raw(2, 1, vec![255, 0, 0, 0, 0, 255]).unwrap();
        let letterbox = Letterbox::fit(&frame, 64, 64);
        assert_eq!(
            (letterbox.resized_width, letterbox.resized_height),
            (64, 32)
        );
        let tensor = letterbox.to_bgr_nchw(&frame);
        let plane = 64 * 64;
        assert_eq!(tensor.len(), 3 * plane);
        // Left edge is pure red: B=0, G=0, R=255.
        assert_eq!(
            [tensor[0], tensor[plane], tensor[2 * plane]],
            [0.0, 0.0, 255.0]
        );
        // Right edge is pure blue: B=255, R=0.
        assert_eq!([tensor[63], tensor[2 * plane + 63]], [255.0, 0.0]);
        // Rows below the resized image are zero padding.
        let padding_row = 40 * 64;
        assert!(
            tensor[padding_row..plane]
                .iter()
                .chain(&tensor[2 * plane + padding_row..])
                .all(|&v| v == 0.0)
        );
        // Same input, same tensor.
        assert_eq!(tensor, letterbox.to_bgr_nchw(&frame));
    }

    #[test]
    fn fr_004_config_validation_rejects_out_of_range_values() {
        assert!(YuNetConfig::default().validate().is_ok());
        assert_eq!(YuNetConfig::default().intra_threads, 4);
        for bad in [
            YuNetConfig {
                intra_threads: 0,
                ..YuNetConfig::default()
            },
            YuNetConfig {
                score_threshold: 1.5,
                ..YuNetConfig::default()
            },
            YuNetConfig {
                nms_threshold: f32::NAN,
                ..YuNetConfig::default()
            },
            YuNetConfig {
                top_k: 0,
                ..YuNetConfig::default()
            },
        ] {
            assert!(matches!(
                bad.validate(),
                Err(DetectionError::InvalidConfig(_))
            ));
        }
    }

    #[test]
    fn fr_004_missing_model_file_is_a_typed_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = YuNetDetector::from_models_dir(dir.path(), YuNetConfig::default()).unwrap_err();
        match err {
            DetectionError::ModelMissing { path } => {
                assert!(path.ends_with(YUNET_2023MAR.file_name));
            }
            other => panic!("expected ModelMissing, got {other}"),
        }
    }

    #[test]
    fn fr_004_garbage_model_file_is_a_typed_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = YUNET_2023MAR.path_in(dir.path());
        std::fs::write(&path, b"not an onnx model").unwrap();
        let err = YuNetDetector::from_file(&path, YuNetConfig::default()).unwrap_err();
        assert!(matches!(err, DetectionError::Runtime(_)), "{err}");
    }

    // --- Image decoding --------------------------------------------------

    fn encode(image: DynamicImage, format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    fn gradient(width: u32, height: u32) -> image::RgbImage {
        image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x * 7) as u8, (y * 11) as u8, ((x + y) * 3) as u8])
        })
    }

    #[test]
    fn fr_004_decode_png_round_trips_exact_rgb() {
        let source = gradient(13, 9);
        let png = encode(
            DynamicImage::ImageRgb8(source.clone()),
            image::ImageFormat::Png,
        );
        let frame = decode_image_bytes(&png).unwrap();
        assert_eq!((frame.width(), frame.height()), (13, 9));
        assert_eq!(frame.as_rgb_bytes(), source.as_raw().as_slice());
        assert_eq!(frame.pixel(12, 8), Some([84, 88, 60]));
        assert_eq!(frame.pixel(13, 0), None);
    }

    #[test]
    fn fr_004_decode_rgba_png_and_jpeg_into_rgb() {
        let rgba = image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 0]));
        let frame = decode_image_bytes(&encode(
            DynamicImage::ImageRgba8(rgba),
            image::ImageFormat::Png,
        ))
        .unwrap();
        assert_eq!(frame.as_rgb_bytes(), [10u8, 20, 30].repeat(12).as_slice());

        let jpeg = encode(
            DynamicImage::ImageRgb8(gradient(32, 24)),
            image::ImageFormat::Jpeg,
        );
        let frame = decode_image_bytes(&jpeg).unwrap();
        assert_eq!((frame.width(), frame.height()), (32, 24));
        assert_eq!(frame.as_rgb_bytes().len(), 32 * 24 * 3);
    }

    #[test]
    fn fr_004_decode_corrupt_inputs_return_typed_errors_without_panicking() {
        assert!(matches!(
            decode_image_bytes(&[]),
            Err(ImageDecodeError::EmptyImage)
        ));
        assert!(matches!(
            decode_image_bytes(b"definitely not an image"),
            Err(ImageDecodeError::UnsupportedFormat)
        ));

        let png = encode(
            DynamicImage::ImageRgb8(gradient(40, 30)),
            image::ImageFormat::Png,
        );
        let jpeg = encode(
            DynamicImage::ImageRgb8(gradient(40, 30)),
            image::ImageFormat::Jpeg,
        );
        // Truncated files at several cut points, and a PNG with its pixel
        // data zeroed out, must all fail cleanly.
        let mut corrupted_png = png.clone();
        let mid = corrupted_png.len() / 2;
        corrupted_png[mid..mid + 8].fill(0);
        let mut cases = vec![corrupted_png];
        for cut in [8, 20, png.len() / 2, png.len() - 16] {
            cases.push(png[..cut].to_vec());
        }
        for cut in [4, 30, jpeg.len() / 3] {
            cases.push(jpeg[..cut].to_vec());
        }
        for (index, case) in cases.iter().enumerate() {
            match decode_image_bytes(case) {
                Err(
                    ImageDecodeError::Corrupt(_)
                    | ImageDecodeError::UnsupportedFormat
                    | ImageDecodeError::EmptyImage,
                ) => {}
                other => panic!("case {index}: expected a decode error, got {other:?}"),
            }
        }
    }

    #[test]
    fn fr_004_decode_rejects_oversized_dimensions() {
        // A valid PNG header that claims 10000x10000 pixels.
        let mut header = Vec::new();
        header.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&10_000u32.to_be_bytes());
        ihdr.extend_from_slice(&10_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        header.extend_from_slice(&13u32.to_be_bytes());
        header.extend_from_slice(&ihdr);
        header.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        assert!(matches!(
            decode_image_bytes(&header),
            Err(ImageDecodeError::TooLarge { .. })
        ));
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn fr_004_raw_frame_validates_dimensions_and_buffer() {
        assert!(matches!(
            RgbFrame::from_raw(0, 4, vec![]),
            Err(ImageDecodeError::EmptyImage)
        ));
        assert!(matches!(
            RgbFrame::from_raw(2, 2, vec![0; 11]),
            Err(ImageDecodeError::BufferSize {
                expected: 12,
                actual: 11
            })
        ));
        assert!(matches!(
            RgbFrame::from_raw(MAX_FRAME_DIMENSION + 1, 1, vec![]),
            Err(ImageDecodeError::TooLarge { .. })
        ));
        let frame = RgbFrame::from_raw(1, 1, vec![1, 2, 3]).unwrap();
        // Debug output never includes pixel bytes.
        assert_eq!(format!("{frame:?}"), "RgbFrame { width: 1, height: 1, .. }");
    }
}
