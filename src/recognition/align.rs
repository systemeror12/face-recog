//! Face crops for the recognition models (ADR 0001, ADR 0003).
//!
//! Two crops come out of every locked face, each matching what its model
//! was trained on:
//!
//! - [`align_auraface_112`] warps the face onto the standard ArcFace
//!   `112x112` five-point template with a least-squares similarity transform
//!   (rotation, uniform scale, translation), bilinear sampling, and black
//!   borders. This is InsightFace's `norm_crop`, which `AuraFace glintr100`
//!   expects.
//! - [`crop_facenox_128`] cuts a square around the `YuNet` box, `1.5x` its
//!   longer side, mirrors pixels past the frame edge (`BORDER_REFLECT_101`),
//!   and resizes to `128x128`. This is the `facenox` upstream crop. It uses
//!   the box rather than the landmarks on purpose: the anti-spoofing model
//!   learned from unrotated, padded crops that keep hair, ears, and the face
//!   edge in view.
//!
//! Both crops are deterministic: the same frame and detection always give
//! the same bytes. [`AlignedCrop`] holds the result as interleaved RGB bytes
//! and converts it into the planar `[1, 3, N, N]` float tensor each model
//! takes, so `T12` can feed it straight into ONNX Runtime.

use super::yunet::{BoundingBox, FaceDetection, Landmarks5, Point2, RgbFrame};

/// `AuraFace` input edge length, in pixels.
pub const AURAFACE_INPUT_SIZE: usize = 112;

/// `facenox` input edge length, in pixels.
pub const FACENOX_INPUT_SIZE: usize = 128;

/// How much the `facenox` crop enlarges the longer side of the face box.
pub const FACENOX_BOX_EXPANSION: f32 = 1.5;

/// The ArcFace `112x112` landmark template (InsightFace `arcface_dst`), in
/// [`Landmarks5`] order: right eye, left eye, nose tip, right mouth corner,
/// left mouth corner.
pub const ARCFACE_TEMPLATE_112: [Point2; 5] = [
    Point2::new(38.2946, 51.6963),
    Point2::new(73.5318, 51.5014),
    Point2::new(56.0252, 71.7366),
    Point2::new(41.5493, 92.3655),
    Point2::new(70.7299, 92.2041),
];

/// Why a crop could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AlignError {
    /// A landmark coordinate is NaN or infinite.
    #[error("face landmarks contain non-finite coordinates")]
    NonFiniteLandmarks,
    /// The landmarks collapse onto one point, so no transform fits.
    #[error("face landmarks are degenerate")]
    DegenerateLandmarks,
    /// The face box is non-finite or too small to crop.
    #[error("face box is invalid or too small to crop")]
    InvalidBox,
}

// ---------------------------------------------------------------------------
// Similarity transform
// ---------------------------------------------------------------------------

/// A 2D similarity transform mapping `(x, y)` to
/// `(a*x - b*y + tx, b*x + a*y + ty)`: uniform scale `sqrt(a^2 + b^2)`,
/// rotation `atan2(b, a)`, and a translation. Never a reflection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimilarityTransform {
    /// `scale * cos(rotation)`.
    pub a: f64,
    /// `scale * sin(rotation)`.
    pub b: f64,
    /// Horizontal translation.
    pub tx: f64,
    /// Vertical translation.
    pub ty: f64,
}

impl SimilarityTransform {
    /// The least-squares similarity transform taking `src` onto `dst`
    /// (Umeyama's method without reflection, as scikit-image's
    /// `SimilarityTransform.estimate` and InsightFace's `estimate_norm`).
    pub fn estimate(src: &[Point2; 5], dst: &[Point2; 5]) -> Result<Self, AlignError> {
        let all_finite = src
            .iter()
            .chain(dst)
            .all(|p| p.x.is_finite() && p.y.is_finite());
        if !all_finite {
            return Err(AlignError::NonFiniteLandmarks);
        }
        let n = src.len() as f64;
        let mean = |points: &[Point2; 5]| {
            let (sx, sy) = points.iter().fold((0.0f64, 0.0f64), |(sx, sy), p| {
                (sx + f64::from(p.x), sy + f64::from(p.y))
            });
            (sx / n, sy / n)
        };
        let (mx, my) = mean(src);
        let (mu, mv) = mean(dst);

        let (mut variance, mut dot, mut cross) = (0.0f64, 0.0f64, 0.0f64);
        for (s, d) in src.iter().zip(dst) {
            let (x, y) = (f64::from(s.x) - mx, f64::from(s.y) - my);
            let (u, v) = (f64::from(d.x) - mu, f64::from(d.y) - mv);
            variance += x * x + y * y;
            dot += x * u + y * v;
            cross += x * v - y * u;
        }
        if variance < 1e-6 {
            return Err(AlignError::DegenerateLandmarks);
        }
        let a = dot / variance;
        let b = cross / variance;
        if a.hypot(b) < 1e-9 {
            return Err(AlignError::DegenerateLandmarks);
        }
        Ok(Self {
            a,
            b,
            tx: mu - (a * mx - b * my),
            ty: mv - (b * mx + a * my),
        })
    }

    /// Maps a point.
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x - self.b * y + self.tx,
            self.b * x + self.a * y + self.ty,
        )
    }

    /// The inverse transform.
    pub fn inverse(&self) -> Self {
        let det = self.a * self.a + self.b * self.b;
        let a = self.a / det;
        let b = -self.b / det;
        Self {
            a,
            b,
            tx: -(a * self.tx - b * self.ty),
            ty: -(b * self.tx + a * self.ty),
        }
    }

    /// Uniform scale factor.
    pub fn scale(&self) -> f64 {
        self.a.hypot(self.b)
    }

    /// Rotation in radians, counterclockwise in image coordinates.
    pub fn rotation(&self) -> f64 {
        self.b.atan2(self.a)
    }
}

/// The transform taking `landmarks` (frame pixels) onto
/// [`ARCFACE_TEMPLATE_112`].
pub fn estimate_arcface_transform(
    landmarks: &Landmarks5,
) -> Result<SimilarityTransform, AlignError> {
    SimilarityTransform::estimate(&landmarks.to_array(), &ARCFACE_TEMPLATE_112)
}

// ---------------------------------------------------------------------------
// Crops
// ---------------------------------------------------------------------------

/// A square `SIZE x SIZE` RGB face crop, stored as interleaved row-major
/// bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct AlignedCrop<const SIZE: usize> {
    rgb: Vec<u8>,
}

/// `112x112` ArcFace-aligned crop for `AuraFace`.
pub type AlignedCrop112 = AlignedCrop<AURAFACE_INPUT_SIZE>;

/// `128x128` padded square crop for `facenox`.
pub type AlignedCrop128 = AlignedCrop<FACENOX_INPUT_SIZE>;

impl<const SIZE: usize> AlignedCrop<SIZE> {
    /// Edge length in pixels.
    pub const SIZE: usize = SIZE;

    /// ONNX input shape `[1, 3, SIZE, SIZE]` (NCHW).
    pub const TENSOR_SHAPE: [usize; 4] = [1, 3, SIZE, SIZE];

    /// Interleaved RGB bytes, row-major, `SIZE * SIZE * 3` long.
    pub fn as_rgb_bytes(&self) -> &[u8] {
        &self.rgb
    }

    /// The `[r, g, b]` value at `(x, y)`, or `None` outside the crop.
    pub fn pixel(&self, x: usize, y: usize) -> Option<[u8; 3]> {
        if x >= SIZE || y >= SIZE {
            return None;
        }
        let i = (y * SIZE + x) * 3;
        Some([self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]])
    }

    /// Planar RGB floats in [`Self::TENSOR_SHAPE`] order, each value
    /// `(byte - mean) / std`. Channel 0 is red.
    pub fn to_nchw_f32(&self, mean: f32, std: f32) -> Vec<f32> {
        let plane = SIZE * SIZE;
        let mut out = vec![0.0f32; plane * 3];
        for (i, pixel) in self.rgb.as_chunks::<3>().0.iter().enumerate() {
            for (channel, &value) in pixel.iter().enumerate() {
                out[channel * plane + i] = (f32::from(value) - mean) / std;
            }
        }
        out
    }

    /// Wraps `SIZE * SIZE * 3` interleaved RGB bytes, or returns `None`
    /// for any other length. Useful for fakes in downstream tests.
    pub fn from_rgb_bytes(rgb: Vec<u8>) -> Option<Self> {
        (rgb.len() == SIZE * SIZE * 3).then_some(Self { rgb })
    }

    fn from_rgb(rgb: Vec<u8>) -> Self {
        debug_assert_eq!(rgb.len(), SIZE * SIZE * 3);
        Self { rgb }
    }
}

impl AlignedCrop112 {
    /// `AuraFace` input: planar RGB, `(byte - 127.5) / 127.5`, shape
    /// `[1, 3, 112, 112]`. This is InsightFace's default ArcFace
    /// normalization for graphs without a built-in normalization step.
    pub fn to_auraface_input(&self) -> Vec<f32> {
        self.to_nchw_f32(127.5, 127.5)
    }
}

impl AlignedCrop128 {
    /// `facenox` input: planar RGB, `byte / 255`, shape `[1, 3, 128, 128]`,
    /// as upstream `preprocess` does.
    pub fn to_facenox_input(&self) -> Vec<f32> {
        self.to_nchw_f32(0.0, 255.0)
    }
}

impl<const SIZE: usize> std::fmt::Debug for AlignedCrop<SIZE> {
    // Never dump face pixels into logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlignedCrop")
            .field("size", &SIZE)
            .finish_non_exhaustive()
    }
}

/// Warps the face onto the ArcFace `112x112` template for `AuraFace`.
///
/// Matches InsightFace `norm_crop`: each output pixel center is mapped back
/// into the frame through the inverse transform and sampled bilinearly.
/// Samples outside the frame are black.
pub fn align_auraface_112(
    frame: &RgbFrame,
    landmarks: &Landmarks5,
) -> Result<AlignedCrop112, AlignError> {
    let inverse = estimate_arcface_transform(landmarks)?.inverse();
    let mut rgb = Vec::with_capacity(AURAFACE_INPUT_SIZE * AURAFACE_INPUT_SIZE * 3);
    for y in 0..AURAFACE_INPUT_SIZE {
        for x in 0..AURAFACE_INPUT_SIZE {
            let (sx, sy) = inverse.apply(x as f64, y as f64);
            rgb.extend(sample_bilinear_black(frame, sx, sy).map(round_to_u8));
        }
    }
    Ok(AlignedCrop112::from_rgb(rgb))
}

/// [`align_auraface_112`] for a detection.
pub fn align_detection_112(
    frame: &RgbFrame,
    face: &FaceDetection,
) -> Result<AlignedCrop112, AlignError> {
    align_auraface_112(frame, &face.landmarks)
}

/// Cuts the `facenox` anti-spoofing crop around a face box.
///
/// Follows upstream `crop` and `preprocess`: a square of side
/// `trunc(max(w, h) * 1.5)` centered on the box, with its corner truncated
/// toward zero; pixels past the frame edge mirrored (`BORDER_REFLECT_101`);
/// then resized to `128x128` by area averaging when shrinking. Upstream
/// enlarges with Lanczos; this uses bilinear sampling, which only matters
/// for faces smaller than about 85 pixels, already below the 64-pixel
/// minimum upstream recommends after expansion.
pub fn crop_facenox_128(
    frame: &RgbFrame,
    bbox: &BoundingBox,
) -> Result<AlignedCrop128, AlignError> {
    let values = [bbox.x, bbox.y, bbox.width, bbox.height];
    if values.iter().any(|v| !v.is_finite()) || bbox.width <= 0.0 || bbox.height <= 0.0 {
        return Err(AlignError::InvalidBox);
    }
    let max_dim = f64::from(bbox.width.max(bbox.height));
    let expanded = max_dim * f64::from(FACENOX_BOX_EXPANSION);
    let center_x = f64::from(bbox.x) + f64::from(bbox.width) / 2.0;
    let center_y = f64::from(bbox.y) + f64::from(bbox.height) / 2.0;
    // `as` truncates toward zero, like Python's `int()` upstream.
    let side = expanded as i64;
    let left = (center_x - expanded / 2.0) as i64;
    let top = (center_y - expanded / 2.0) as i64;
    // Far larger than any real frame; also keeps the loops bounded.
    let limit = i64::from(super::yunet::MAX_FRAME_DIMENSION) * 4;
    if side < 1 || side > limit || left.abs() > limit || top.abs() > limit {
        return Err(AlignError::InvalidBox);
    }
    let region = SquareRegion {
        left,
        top,
        side: side as usize,
    };
    Ok(AlignedCrop128::from_rgb(
        region.resize(frame, FACENOX_INPUT_SIZE),
    ))
}

/// [`crop_facenox_128`] for a detection.
pub fn crop_detection_128(
    frame: &RgbFrame,
    face: &FaceDetection,
) -> Result<AlignedCrop128, AlignError> {
    crop_facenox_128(frame, &face.bbox)
}

// ---------------------------------------------------------------------------
// Sampling
// ---------------------------------------------------------------------------

fn round_to_u8(value: f64) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

fn rgb_at(frame: &RgbFrame, x: usize, y: usize) -> [u8; 3] {
    let i = (y * frame.width() as usize + x) * 3;
    let data = frame.as_rgb_bytes();
    [data[i], data[i + 1], data[i + 2]]
}

/// Bilinear sample with coordinates clamped to the frame (edge pixels
/// repeat), as OpenCV `resize` treats the border.
pub(crate) fn sample_bilinear_clamped(frame: &RgbFrame, x: f32, y: f32) -> [f32; 3] {
    let max_x = (frame.width() - 1) as f32;
    let max_y = (frame.height() - 1) as f32;
    let x = x.clamp(0.0, max_x);
    let y = y.clamp(0.0, max_y);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as usize, y0 as usize);
    let x1 = (x0 + 1).min(frame.width() as usize - 1);
    let y1 = (y0 + 1).min(frame.height() as usize - 1);
    let (p00, p10, p01, p11) = (
        rgb_at(frame, x0, y0),
        rgb_at(frame, x1, y0),
        rgb_at(frame, x0, y1),
        rgb_at(frame, x1, y1),
    );
    std::array::from_fn(|c| {
        let top = f32::from(p00[c]) * (1.0 - fx) + f32::from(p10[c]) * fx;
        let bottom = f32::from(p01[c]) * (1.0 - fx) + f32::from(p11[c]) * fx;
        top * (1.0 - fy) + bottom * fy
    })
}

/// Bilinear sample where taps outside the frame are black, as OpenCV
/// `warpAffine` with a constant 0 border.
fn sample_bilinear_black(frame: &RgbFrame, x: f64, y: f64) -> [f64; 3] {
    if !x.is_finite() || !y.is_finite() {
        return [0.0; 3];
    }
    let (w, h) = (i64::from(frame.width()), i64::from(frame.height()));
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    // Saturating casts keep wildly out-of-range points black, not wrapped.
    let (x0, y0) = (x0 as i64, y0 as i64);
    let mut out = [0.0f64; 3];
    for (dx, dy, weight) in [
        (0, 0, (1.0 - fx) * (1.0 - fy)),
        (1, 0, fx * (1.0 - fy)),
        (0, 1, (1.0 - fx) * fy),
        (1, 1, fx * fy),
    ] {
        let (px, py) = (x0.saturating_add(dx), y0.saturating_add(dy));
        if weight == 0.0 || px < 0 || py < 0 || px >= w || py >= h {
            continue;
        }
        let pixel = rgb_at(frame, px as usize, py as usize);
        for c in 0..3 {
            out[c] += f64::from(pixel[c]) * weight;
        }
    }
    out
}

/// Maps any integer coordinate into `0..len` by mirroring without repeating
/// the edge pixel (`gfedcb|abcdefgh|gfedcba`), as OpenCV
/// `BORDER_REFLECT_101`.
fn reflect_101(position: i64, len: usize) -> usize {
    let len = len as i64;
    if len == 1 {
        return 0;
    }
    let period = 2 * (len - 1);
    let folded = position.rem_euclid(period);
    (if folded >= len {
        period - folded
    } else {
        folded
    }) as usize
}

/// A square region of the frame, possibly extending past its edges, whose
/// out-of-frame pixels mirror the frame (`BORDER_REFLECT_101`).
struct SquareRegion {
    left: i64,
    top: i64,
    side: usize,
}

impl SquareRegion {
    /// Source frame column of region column `i`.
    fn column(&self, frame: &RgbFrame, i: usize) -> usize {
        reflect_101(self.left + i as i64, frame.width() as usize)
    }

    /// Source frame row of region row `j`.
    fn row(&self, frame: &RgbFrame, j: usize) -> usize {
        reflect_101(self.top + j as i64, frame.height() as usize)
    }

    /// Resizes the region to `size x size` RGB bytes.
    fn resize(&self, frame: &RgbFrame, size: usize) -> Vec<u8> {
        let weights = if self.side >= size {
            area_weights(self.side, size)
        } else {
            bilinear_weights(self.side, size)
        };
        let columns: Vec<usize> = (0..self.side).map(|i| self.column(frame, i)).collect();

        // Horizontal pass over every source row the vertical pass touches.
        let mut needed_rows = vec![false; self.side];
        for taps in &weights {
            for &(j, _) in taps {
                needed_rows[j] = true;
            }
        }
        let mut horizontal = vec![[0.0f64; 3]; self.side * size];
        for (j, _) in needed_rows
            .iter()
            .enumerate()
            .filter(|(_, needed)| **needed)
        {
            let row = self.row(frame, j);
            for (x, taps) in weights.iter().enumerate() {
                let mut acc = [0.0f64; 3];
                for &(i, weight) in taps {
                    let pixel = rgb_at(frame, columns[i], row);
                    for c in 0..3 {
                        acc[c] += f64::from(pixel[c]) * weight;
                    }
                }
                horizontal[j * size + x] = acc;
            }
        }

        let mut out = Vec::with_capacity(size * size * 3);
        for taps in &weights {
            for x in 0..size {
                let mut acc = [0.0f64; 3];
                for &(j, weight) in taps {
                    let value = horizontal[j * size + x];
                    for c in 0..3 {
                        acc[c] += value[c] * weight;
                    }
                }
                out.extend(acc.map(round_to_u8));
            }
        }
        out
    }
}

/// Per output index, the source indices and weights that average the
/// source span it covers (OpenCV `INTER_AREA` when shrinking).
fn area_weights(src: usize, dst: usize) -> Vec<Vec<(usize, f64)>> {
    let scale = src as f64 / dst as f64;
    (0..dst)
        .map(|d| {
            let start = d as f64 * scale;
            let end = (d + 1) as f64 * scale;
            let first = start.floor() as usize;
            let last = (end.ceil() as usize).min(src);
            (first..last)
                .filter_map(|s| {
                    let overlap = end.min((s + 1) as f64) - start.max(s as f64);
                    (overlap > 1e-12).then_some((s, overlap / scale))
                })
                .collect()
        })
        .collect()
}

/// Per output index, the two source taps of pixel-center aligned bilinear
/// interpolation, clamped at the edges (OpenCV `INTER_LINEAR`).
fn bilinear_weights(src: usize, dst: usize) -> Vec<Vec<(usize, f64)>> {
    let scale = src as f64 / dst as f64;
    let max = (src - 1) as f64;
    (0..dst)
        .map(|d| {
            let s = ((d as f64 + 0.5) * scale - 0.5).clamp(0.0, max);
            let s0 = s.floor();
            let frac = s - s0;
            let s0 = s0 as usize;
            let s1 = (s0 + 1).min(src - 1);
            if frac == 0.0 || s1 == s0 {
                vec![(s0, 1.0)]
            } else {
                vec![(s0, 1.0 - frac), (s1, frac)]
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn template_landmarks() -> Landmarks5 {
        Landmarks5::from_array(ARCFACE_TEMPLATE_112)
    }

    /// A frame where each pixel encodes its own position, so crops can be
    /// checked against the exact source pixel they came from.
    fn coordinate_frame(width: u32, height: u32) -> RgbFrame {
        let mut data = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                data.extend([
                    (x % 256) as u8,
                    (y % 256) as u8,
                    ((x / 256) * 16 + y / 256) as u8,
                ]);
            }
        }
        RgbFrame::from_raw(width, height, data).unwrap()
    }

    fn transform_landmarks(landmarks: &Landmarks5, t: &SimilarityTransform) -> Landmarks5 {
        Landmarks5::from_array(landmarks.to_array().map(|p| {
            let (x, y) = t.apply(f64::from(p.x), f64::from(p.y));
            Point2::new(x as f32, y as f32)
        }))
    }

    fn assert_close(actual: f64, expected: f64, tolerance: f64) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn fr_004_template_landmarks_give_identity_transform() {
        let t = estimate_arcface_transform(&template_landmarks()).unwrap();
        assert_close(t.a, 1.0, 1e-9);
        assert_close(t.b, 0.0, 1e-9);
        assert_close(t.tx, 0.0, 1e-5);
        assert_close(t.ty, 0.0, 1e-5);
    }

    #[test]
    fn fr_004_estimate_recovers_known_similarity_exactly() {
        // A face at 2.5x scale, rotated 20 degrees, shifted into a frame.
        let angle = 20f64.to_radians();
        let truth = SimilarityTransform {
            a: 2.5 * angle.cos(),
            b: 2.5 * angle.sin(),
            tx: 300.0,
            ty: 140.0,
        };
        let frame_landmarks = transform_landmarks(&template_landmarks(), &truth);
        let estimated = estimate_arcface_transform(&frame_landmarks).unwrap();
        let expected = truth.inverse();
        assert_close(estimated.a, expected.a, 1e-6);
        assert_close(estimated.b, expected.b, 1e-6);
        assert_close(estimated.tx, expected.tx, 1e-3);
        assert_close(estimated.ty, expected.ty, 1e-3);
        assert_close(estimated.scale(), 0.4, 1e-6);
        assert_close(estimated.rotation(), -angle, 1e-6);

        // Each frame landmark lands on its template point.
        for (p, target) in frame_landmarks.to_array().iter().zip(ARCFACE_TEMPLATE_112) {
            let (x, y) = estimated.apply(f64::from(p.x), f64::from(p.y));
            assert_close(x, f64::from(target.x), 1e-3);
            assert_close(y, f64::from(target.y), 1e-3);
        }
    }

    #[test]
    fn fr_004_inverse_round_trips() {
        let t = SimilarityTransform {
            a: 0.8,
            b: -0.3,
            tx: 12.0,
            ty: -7.5,
        };
        let (x, y) = t
            .inverse()
            .apply(t.apply(41.0, 93.0).0, t.apply(41.0, 93.0).1);
        assert_close(x, 41.0, 1e-9);
        assert_close(y, 93.0, 1e-9);
    }

    #[test]
    fn fr_004_estimate_rejects_degenerate_and_non_finite_landmarks() {
        let collapsed = Landmarks5::from_array([Point2::new(50.0, 50.0); 5]);
        assert_eq!(
            estimate_arcface_transform(&collapsed),
            Err(AlignError::DegenerateLandmarks)
        );
        let mut broken = template_landmarks();
        broken.nose_tip.x = f32::NAN;
        assert_eq!(
            estimate_arcface_transform(&broken),
            Err(AlignError::NonFiniteLandmarks)
        );
        let frame = coordinate_frame(4, 4);
        assert_eq!(
            align_auraface_112(&frame, &collapsed),
            Err(AlignError::DegenerateLandmarks)
        );
    }

    #[test]
    fn fr_004_align_112_with_template_landmarks_copies_pixels() {
        let frame = coordinate_frame(160, 120);
        let crop = align_auraface_112(&frame, &template_landmarks()).unwrap();
        assert_eq!(crop.as_rgb_bytes().len(), 112 * 112 * 3);
        // Up to float rounding the transform is the identity, so each crop
        // pixel is the frame pixel at the same position.
        for (x, y) in [(0, 0), (37, 51), (111, 0), (56, 72), (111, 111)] {
            assert_eq!(
                crop.pixel(x, y),
                frame.pixel(x as u32, y as u32),
                "at ({x}, {y})"
            );
        }
    }

    #[test]
    fn fr_004_align_112_undoes_scale_and_translation() {
        // The face is 2x larger and offset by (100, 50): crop pixel (x, y)
        // must come from frame pixel (2x + 100, 2y + 50).
        let truth = SimilarityTransform {
            a: 2.0,
            b: 0.0,
            tx: 100.0,
            ty: 50.0,
        };
        let frame = coordinate_frame(400, 300);
        let landmarks = transform_landmarks(&template_landmarks(), &truth);
        let crop = align_auraface_112(&frame, &landmarks).unwrap();
        for (x, y) in [(0u32, 0u32), (10, 20), (56, 56), (111, 111)] {
            assert_eq!(
                crop.pixel(x as usize, y as usize),
                frame.pixel(2 * x + 100, 2 * y + 50),
                "at ({x}, {y})"
            );
        }
    }

    #[test]
    fn fr_004_align_112_fills_outside_frame_with_black() {
        // Template landmarks shifted 60 px left: the crop's left part maps
        // outside the frame.
        let shift = SimilarityTransform {
            a: 1.0,
            b: 0.0,
            tx: -60.0,
            ty: 0.0,
        };
        let frame = RgbFrame::from_raw(120, 120, vec![200; 120 * 120 * 3]).unwrap();
        let landmarks = transform_landmarks(&template_landmarks(), &shift);
        let crop = align_auraface_112(&frame, &landmarks).unwrap();
        assert_eq!(crop.pixel(0, 50), Some([0, 0, 0]));
        assert_eq!(crop.pixel(59, 50), Some([0, 0, 0]));
        assert_eq!(crop.pixel(60, 50), Some([200, 200, 200]));
        assert_eq!(crop.pixel(111, 50), Some([200, 200, 200]));
    }

    #[test]
    fn fr_004_align_112_is_deterministic_under_rotation() {
        let angle = (-12f64).to_radians();
        let truth = SimilarityTransform {
            a: 1.7 * angle.cos(),
            b: 1.7 * angle.sin(),
            tx: 90.0,
            ty: 60.0,
        };
        let frame = coordinate_frame(320, 240);
        let landmarks = transform_landmarks(&template_landmarks(), &truth);
        let first = align_auraface_112(&frame, &landmarks).unwrap();
        let second = align_auraface_112(&frame, &landmarks).unwrap();
        assert_eq!(first, second);
        // Golden pixel: crop center maps to truth.apply(56, 56).
        let (sx, sy) = truth.apply(56.0, 56.0);
        let center = first.pixel(56, 56).unwrap();
        assert!(
            (f64::from(center[0]) - sx).abs() <= 1.0,
            "{center:?} vs {sx}"
        );
        assert!(
            (f64::from(center[1]) - sy).abs() <= 1.0,
            "{center:?} vs {sy}"
        );
    }

    #[test]
    fn fr_004_auraface_tensor_is_planar_rgb_normalized() {
        let mut rgb = vec![0u8; 112 * 112 * 3];
        rgb[0..3].copy_from_slice(&[255, 127, 0]);
        let crop = AlignedCrop112::from_rgb(rgb);
        let tensor = crop.to_auraface_input();
        let plane = 112 * 112;
        assert_eq!(AlignedCrop112::TENSOR_SHAPE, [1, 3, 112, 112]);
        assert_eq!(tensor.len(), 3 * plane);
        assert_eq!(tensor[0], 1.0);
        assert_eq!(tensor[plane], (127.0 - 127.5) / 127.5);
        assert_eq!(tensor[2 * plane], -1.0);
        assert_eq!(tensor[1], -1.0);
    }

    #[test]
    fn fr_004_facenox_tensor_is_planar_rgb_unit_range() {
        let mut rgb = vec![0u8; 128 * 128 * 3];
        let last = rgb.len() - 3;
        rgb[last..].copy_from_slice(&[255, 51, 0]);
        let crop = AlignedCrop128::from_rgb(rgb);
        let tensor = crop.to_facenox_input();
        let plane = 128 * 128;
        assert_eq!(AlignedCrop128::TENSOR_SHAPE, [1, 3, 128, 128]);
        assert_eq!(tensor[plane - 1], 1.0);
        assert_eq!(tensor[2 * plane - 1], 0.2);
        assert_eq!(tensor[3 * plane - 1], 0.0);
        assert_eq!(format!("{crop:?}"), "AlignedCrop { size: 128, .. }");
        assert!(AlignedCrop128::from_rgb_bytes(vec![0; 128 * 128 * 3]).is_some());
        assert!(AlignedCrop128::from_rgb_bytes(vec![0; 112 * 112 * 3]).is_none());
    }

    #[test]
    fn fr_004_reflect_101_mirrors_without_repeating_edges() {
        // abcdef -> fedcb|abcdef|edcba (indices 0..6).
        let left: Vec<usize> = (-5..0).map(|p| reflect_101(p, 6)).collect();
        assert_eq!(left, vec![5, 4, 3, 2, 1]);
        let right: Vec<usize> = (6..11).map(|p| reflect_101(p, 6)).collect();
        assert_eq!(right, vec![4, 3, 2, 1, 0]);
        assert_eq!(reflect_101(-1000, 1), 0);
        assert_eq!(reflect_101(13, 6), 3);
    }

    #[test]
    fn fr_004_facenox_crop_at_exact_size_copies_region() {
        // An 85.5 px box expands to a 128.25 px square, truncated to 128, so
        // the resize is a straight copy.
        let frame = coordinate_frame(400, 300);
        let bbox = BoundingBox::new(200.0 - 42.75, 150.0 - 34.2, 85.5, 68.4);
        let crop = crop_facenox_128(&frame, &bbox).unwrap();
        // The square starts at (trunc(200 - 64.125), trunc(150 - 64.125)).
        let (left, top) = (135, 85);
        for (x, y) in [(0u32, 0u32), (5, 70), (127, 127)] {
            assert_eq!(
                crop.pixel(x as usize, y as usize),
                frame.pixel(left + x, top + y),
                "at ({x}, {y})"
            );
        }
    }

    #[test]
    fn fr_004_facenox_crop_downscales_by_area_averaging() {
        // 2x2 checkerboard tiles average to flat grey at exactly 2x shrink.
        let mut data = Vec::new();
        for y in 0..400u32 {
            for x in 0..400u32 {
                let v = if (x + y) % 2 == 0 { 0 } else { 200 };
                data.extend([v, v, v]);
            }
        }
        let frame = RgbFrame::from_raw(400, 400, data).unwrap();
        // 171 px expands to 256.5, truncated to 256: an exact 2x shrink.
        let bbox = BoundingBox::new(200.0 - 85.5, 200.0 - 85.5, 171.0, 171.0);
        let crop = crop_facenox_128(&frame, &bbox).unwrap();
        assert!(crop.as_rgb_bytes().iter().all(|&v| v == 100));
    }

    #[test]
    fn fr_004_facenox_crop_mirrors_past_frame_edges() {
        // A face at the top-left corner: the square starts at negative
        // coordinates and must mirror the frame (no black, no smear).
        let frame = coordinate_frame(200, 200);
        let side = 128.0 / 1.5;
        let bbox = BoundingBox::new(-10.0, -20.0, side, side);
        let crop = crop_facenox_128(&frame, &bbox).unwrap();
        // Square starts at trunc(-10 + side/2 - 64) = trunc(-31.33) = -31.
        let left: i64 = -31;
        let top: i64 = (-20.0 + side / 2.0 - 64.0) as i64;
        for (x, y) in [(0i64, 0i64), (30, 40), (31, 41), (127, 127)] {
            let fx = reflect_101(left + x, 200) as u32;
            let fy = reflect_101(top + y, 200) as u32;
            assert_eq!(
                crop.pixel(x as usize, y as usize),
                frame.pixel(fx, fy),
                "at ({x}, {y})"
            );
        }
    }

    #[test]
    fn fr_004_facenox_crop_upscales_small_faces_deterministically() {
        let frame = coordinate_frame(64, 64);
        let bbox = BoundingBox::new(20.0, 20.0, 20.0, 20.0);
        let first = crop_facenox_128(&frame, &bbox).unwrap();
        assert_eq!(first, crop_facenox_128(&frame, &bbox).unwrap());
        // Side 30 from (15, 15): the first crop pixel samples the region's
        // first pixel, the last samples its last.
        assert_eq!(first.pixel(0, 0), frame.pixel(15, 15));
        assert_eq!(first.pixel(127, 127), frame.pixel(44, 44));
    }

    #[test]
    fn fr_004_facenox_crop_rejects_invalid_boxes() {
        let frame = coordinate_frame(32, 32);
        for bbox in [
            BoundingBox::new(0.0, 0.0, 0.0, 10.0),
            BoundingBox::new(0.0, 0.0, -5.0, 10.0),
            BoundingBox::new(f32::NAN, 0.0, 10.0, 10.0),
            BoundingBox::new(0.0, 0.0, 0.5, 0.5),
            BoundingBox::new(0.0, 0.0, 1e9, 1e9),
        ] {
            assert_eq!(
                crop_facenox_128(&frame, &bbox),
                Err(AlignError::InvalidBox),
                "{bbox:?}"
            );
        }
    }

    #[test]
    fn fr_004_crops_from_one_detection_are_deterministic() {
        let frame = coordinate_frame(320, 240);
        let truth = SimilarityTransform {
            a: 1.2,
            b: 0.1,
            tx: 100.0,
            ty: 40.0,
        };
        let face = FaceDetection {
            bbox: BoundingBox::new(130.0, 80.0, 110.0, 130.0),
            score: 0.97,
            landmarks: transform_landmarks(&template_landmarks(), &truth),
        };
        assert_eq!(
            align_detection_112(&frame, &face).unwrap(),
            align_detection_112(&frame, &face).unwrap()
        );
        assert_eq!(
            crop_detection_128(&frame, &face).unwrap(),
            crop_detection_128(&frame, &face).unwrap()
        );
    }
}
