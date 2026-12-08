//! `YuNet` stability lock and multi-face guard for one `Kiosk` stream
//! (`T24`, `FR-004`).
//!
//! [`StabilityTracker`] is a pure state machine. It sees each frame's
//! [`FaceDetections`] with the time the frame arrived and decides whether
//! recognition may run:
//!
//! - No face inside the alignment zone: the timer resets to zero
//!   ([`StabilityStatus::AlignFace`]).
//! - One face inside the zone but too small: the timer resets to zero
//!   ([`StabilityStatus::MoveCloser`]).
//! - Two or more faces inside the zone: locking pauses with
//!   [`ONE_PERSON_PROMPT`] and the timer resets to zero, so a lock always
//!   covers one person holding still on their own
//!   ([`StabilityStatus::MultiFace`]).
//! - One steady face inside the zone: progress climbs from `0.0` to `1.0`
//!   over the configured lock duration ([`StabilityStatus::Steadying`]), then
//!   the tracker emits [`StabilityStatus::Locked`] exactly once.
//!
//! After a lock the tracker waits ([`StabilityStatus::Cooldown`]) until the
//! zone empties or [`StabilityConfig::rearm_after`] passes, so a person who
//! keeps standing still does not trigger a verification on every frame.
//!
//! The tracker never reads the clock. Callers pass the arrival time of each
//! frame, which keeps every rule testable without sleeping.

use std::time::{Duration, Instant};

use serde::Serialize;

use super::yunet::{FaceDetection, FaceDetections};
use crate::settings::kiosk_settings::{KioskSettings, STABILITY_LOCK_MS};

/// Default stability lock duration, inside the `500..=1000` ms settings
/// range.
pub const DEFAULT_STABILITY_LOCK: Duration = Duration::from_millis(750);
/// Default wait after a lock before another lock may start, unless the zone
/// empties first.
pub const DEFAULT_REARM_AFTER: Duration = Duration::from_secs(3);
/// Default longest gap between two frames that still counts as one steady
/// hold.
pub const DEFAULT_MAX_FRAME_GAP: Duration = Duration::from_secs(1);

/// `Kiosk` prompt when no face is inside the alignment zone.
pub const ALIGN_FACE_PROMPT: &str = "Center your face in the guide";
/// `Kiosk` prompt when the face in the zone is too small.
pub const MOVE_CLOSER_PROMPT: &str = "Move closer";
/// `Kiosk` prompt while one face holds still toward the lock.
pub const HOLD_STILL_PROMPT: &str = "Hold still";
/// `Kiosk` prompt when two or more faces are inside the zone. The text
/// matches the FR-004 acceptance criteria exactly.
pub const ONE_PERSON_PROMPT: &str = "One person at a time";

/// The guided alignment zone as fractions of the frame, `0.0` at the left
/// or top edge and `1.0` at the right or bottom edge. A face is inside the
/// zone when its box center is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct AlignmentZone {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Default for AlignmentZone {
    /// The middle 60% of the width and 80% of the height.
    fn default() -> Self {
        Self {
            left: 0.2,
            top: 0.1,
            right: 0.8,
            bottom: 0.9,
        }
    }
}

impl AlignmentZone {
    /// Whether the face's box center lies inside the zone of a
    /// `frame_width x frame_height` frame.
    pub fn contains(&self, face: &FaceDetection, frame_width: u32, frame_height: u32) -> bool {
        if frame_width == 0 || frame_height == 0 {
            return false;
        }
        let center = face.bbox.center();
        let x = center.x / frame_width as f32;
        let y = center.y / frame_height as f32;
        x.is_finite()
            && y.is_finite()
            && (self.left..=self.right).contains(&x)
            && (self.top..=self.bottom).contains(&y)
    }
}

/// Tuning for [`StabilityTracker`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StabilityConfig {
    /// How long one face must hold steady inside the zone before the lock.
    pub lock_duration: Duration,
    /// The guided alignment zone.
    pub zone: AlignmentZone,
    /// Smallest face box width, as a fraction of the frame width, that may
    /// lock.
    pub min_face_width: f32,
    /// Largest move of the face box center between two frames, as a
    /// fraction of the frame width, that still counts as steady.
    pub max_center_drift: f32,
    /// Largest relative change of the face box width between two frames
    /// that still counts as steady.
    pub max_size_drift: f32,
    /// Longest gap between two frames that still counts as one hold. A
    /// longer gap restarts the timer.
    pub max_frame_gap: Duration,
    /// After a lock, how long to wait before another lock may start when the
    /// face never leaves the zone.
    pub rearm_after: Duration,
}

impl Default for StabilityConfig {
    fn default() -> Self {
        Self {
            lock_duration: DEFAULT_STABILITY_LOCK,
            zone: AlignmentZone::default(),
            min_face_width: 0.15,
            max_center_drift: 0.06,
            max_size_drift: 0.2,
            max_frame_gap: DEFAULT_MAX_FRAME_GAP,
            rearm_after: DEFAULT_REARM_AFTER,
        }
    }
}

impl StabilityConfig {
    /// The defaults with the `Admin`-configured stability lock duration,
    /// clamped to the allowed `500..=1000` ms.
    pub fn from_settings(settings: &KioskSettings) -> Self {
        Self::default().with_lock_ms(settings.stability_lock_ms)
    }

    /// Sets the lock duration in milliseconds, clamped to `500..=1000`.
    pub fn with_lock_ms(mut self, lock_ms: i32) -> Self {
        let ms = lock_ms.clamp(*STABILITY_LOCK_MS.start(), *STABILITY_LOCK_MS.end());
        self.lock_duration = Duration::from_millis(u64::try_from(ms).unwrap_or(750));
        self
    }

    /// Whether `next` is close enough to `previous` to continue a hold.
    fn is_steady(&self, previous: &FaceDetection, next: &FaceDetection, frame_width: u32) -> bool {
        let width = frame_width as f32;
        let (a, b) = (previous.bbox.center(), next.bbox.center());
        let drift = (a.x - b.x).hypot(a.y - b.y) / width;
        let size_drift = if previous.bbox.width > 0.0 {
            (next.bbox.width - previous.bbox.width).abs() / previous.bbox.width
        } else {
            f32::INFINITY
        };
        drift.is_finite()
            && drift <= self.max_center_drift
            && size_drift.is_finite()
            && size_drift <= self.max_size_drift
    }
}

/// What the tracker decided about one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StabilityStatus {
    /// No face inside the zone. The timer is at zero.
    AlignFace,
    /// One face inside the zone, but too small. The timer is at zero.
    MoveCloser,
    /// Two or more faces inside the zone. Locking is paused and the timer is
    /// at zero.
    MultiFace {
        /// Faces inside the zone.
        faces: usize,
    },
    /// One face is holding steady inside the zone.
    Steadying {
        /// Share of the lock duration held so far, in `0.0..1.0`.
        progress: f32,
    },
    /// The lock completed on this face. Verify it once.
    Locked(FaceDetection),
    /// A lock already fired. Waiting for the zone to empty or for
    /// [`StabilityConfig::rearm_after`] to pass.
    Cooldown,
}

impl StabilityStatus {
    /// Stable snake-case name for the `Kiosk` client.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::AlignFace => "align_face",
            Self::MoveCloser => "move_closer",
            Self::MultiFace { .. } => "multi_face",
            Self::Steadying { .. } => "steadying",
            Self::Locked(_) => "locked",
            Self::Cooldown => "cooldown",
        }
    }

    /// The `Kiosk` prompt, if this status shows one.
    pub const fn prompt(&self) -> Option<&'static str> {
        match self {
            Self::AlignFace => Some(ALIGN_FACE_PROMPT),
            Self::MoveCloser => Some(MOVE_CLOSER_PROMPT),
            Self::MultiFace { .. } => Some(ONE_PERSON_PROMPT),
            Self::Steadying { .. } => Some(HOLD_STILL_PROMPT),
            Self::Locked(_) | Self::Cooldown => None,
        }
    }

    /// Lock progress in `0.0..=1.0`.
    pub fn progress(&self) -> f32 {
        match self {
            Self::Steadying { progress } => *progress,
            Self::Locked(_) => 1.0,
            Self::AlignFace | Self::MoveCloser | Self::MultiFace { .. } | Self::Cooldown => 0.0,
        }
    }

    /// The locked face, if the lock completed on this frame.
    pub fn locked(&self) -> Option<&FaceDetection> {
        match self {
            Self::Locked(face) => Some(face),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Steadying {
        started: Instant,
        last_seen: Instant,
        last_face: FaceDetection,
    },
    Locked {
        at: Instant,
    },
}

/// Per-stream stability state. One per `Kiosk` WebSocket.
#[derive(Debug, Clone)]
pub struct StabilityTracker {
    config: StabilityConfig,
    phase: Phase,
}

impl StabilityTracker {
    pub fn new(config: StabilityConfig) -> Self {
        Self {
            config,
            phase: Phase::Idle,
        }
    }

    pub fn config(&self) -> &StabilityConfig {
        &self.config
    }

    /// Replaces the tuning, for example after the `Admin` changed the lock
    /// duration. A hold in progress keeps its start time.
    pub fn set_config(&mut self, config: StabilityConfig) {
        self.config = config;
    }

    /// Drops any hold or post-lock wait. The next frame starts from zero.
    pub fn reset(&mut self) {
        self.phase = Phase::Idle;
    }

    /// Feeds one frame's detections, received at `now`.
    pub fn observe(&mut self, detections: &FaceDetections, now: Instant) -> StabilityStatus {
        let (width, height) = (detections.frame_width(), detections.frame_height());
        let mut in_zone = detections
            .faces()
            .iter()
            .filter(|face| self.config.zone.contains(face, width, height));
        let first = in_zone.next().copied();
        let extra = in_zone.count();

        if let Phase::Locked { at } = self.phase {
            let rearmed = now.saturating_duration_since(at) >= self.config.rearm_after;
            if first.is_some() && !rearmed {
                return StabilityStatus::Cooldown;
            }
            self.phase = Phase::Idle;
        }

        let face = match (first, extra) {
            (None, _) => {
                self.phase = Phase::Idle;
                return StabilityStatus::AlignFace;
            }
            (Some(_), extra) if extra > 0 => {
                self.phase = Phase::Idle;
                return StabilityStatus::MultiFace { faces: extra + 1 };
            }
            (Some(face), _) => face,
        };

        if face.bbox.width / (width as f32) < self.config.min_face_width {
            self.phase = Phase::Idle;
            return StabilityStatus::MoveCloser;
        }

        let started = match self.phase {
            Phase::Steadying {
                started,
                last_seen,
                last_face,
            } if now.saturating_duration_since(last_seen) <= self.config.max_frame_gap
                && self.config.is_steady(&last_face, &face, width) =>
            {
                started
            }
            _ => now,
        };

        let held = now.saturating_duration_since(started);
        if held >= self.config.lock_duration {
            self.phase = Phase::Locked { at: now };
            return StabilityStatus::Locked(face);
        }
        self.phase = Phase::Steadying {
            started,
            last_seen: now,
            last_face: face,
        };
        let progress = held.as_secs_f32() / self.config.lock_duration.as_secs_f32();
        StabilityStatus::Steadying {
            progress: progress.clamp(0.0, 1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recognition::{BoundingBox, Landmarks5, Point2};

    const W: u32 = 320;
    const H: u32 = 240;

    fn face(x: f32, y: f32, width: f32) -> FaceDetection {
        let height = width * 1.2;
        let p = |dx: f32, dy: f32| Point2::new(x + width * dx, y + height * dy);
        FaceDetection {
            bbox: BoundingBox::new(x, y, width, height),
            score: 0.9,
            landmarks: Landmarks5::from_array([
                p(0.3, 0.35),
                p(0.7, 0.35),
                p(0.5, 0.55),
                p(0.35, 0.75),
                p(0.65, 0.75),
            ]),
        }
    }

    fn centered() -> FaceDetection {
        face(110.0, 60.0, 100.0)
    }

    fn frame(faces: Vec<FaceDetection>) -> FaceDetections {
        FaceDetections::new(W, H, faces)
    }

    fn config(lock_ms: u64) -> StabilityConfig {
        StabilityConfig {
            lock_duration: Duration::from_millis(lock_ms),
            ..StabilityConfig::default()
        }
    }

    fn ms(start: Instant, offset: u64) -> Instant {
        start + Duration::from_millis(offset)
    }

    #[test]
    fn fr_004_steady_face_locks_only_after_the_lock_duration() {
        let t0 = Instant::now();
        let mut tracker = StabilityTracker::new(config(750));
        let one = frame(vec![centered()]);

        assert_eq!(
            tracker.observe(&one, t0),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        for offset in (100..750).step_by(100) {
            let status = tracker.observe(&one, ms(t0, offset));
            let StabilityStatus::Steadying { progress } = status else {
                panic!("locked early at {offset} ms: {status:?}");
            };
            assert!((progress - offset as f32 / 750.0).abs() < 1e-3);
            assert_eq!(status.prompt(), Some(HOLD_STILL_PROMPT));
        }
        let locked = tracker.observe(&one, ms(t0, 750));
        assert_eq!(locked, StabilityStatus::Locked(centered()));
        assert_eq!(locked.progress(), 1.0);
    }

    #[test]
    fn fr_004_lock_fires_once_then_waits_for_rearm() {
        let t0 = Instant::now();
        let mut tracker = StabilityTracker::new(config(500));
        let one = frame(vec![centered()]);
        tracker.observe(&one, t0);
        assert!(tracker.observe(&one, ms(t0, 500)).locked().is_some());

        // Holding still keeps the tracker waiting, with no second lock.
        for offset in (600..3500).step_by(100) {
            assert_eq!(
                tracker.observe(&one, ms(t0, offset)),
                StabilityStatus::Cooldown
            );
        }
        // After `rearm_after` a new hold starts from zero.
        assert_eq!(
            tracker.observe(&one, ms(t0, 3500)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        assert!(tracker.observe(&one, ms(t0, 4000)).locked().is_some());
    }

    #[test]
    fn fr_004_empty_zone_rearms_immediately_after_a_lock() {
        let t0 = Instant::now();
        let mut tracker = StabilityTracker::new(config(500));
        let one = frame(vec![centered()]);
        tracker.observe(&one, t0);
        assert!(tracker.observe(&one, ms(t0, 500)).locked().is_some());
        assert_eq!(
            tracker.observe(&frame(vec![]), ms(t0, 600)),
            StabilityStatus::AlignFace
        );
        assert_eq!(
            tracker.observe(&one, ms(t0, 700)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        assert!(tracker.observe(&one, ms(t0, 1200)).locked().is_some());
    }

    #[test]
    fn fr_004_two_faces_in_zone_pause_with_one_person_at_a_time() {
        let t0 = Instant::now();
        let mut tracker = StabilityTracker::new(config(500));
        let one = frame(vec![centered()]);
        let two = frame(vec![centered(), face(60.0, 40.0, 80.0)]);

        tracker.observe(&one, t0);
        tracker.observe(&one, ms(t0, 400));
        let paused = tracker.observe(&two, ms(t0, 450));
        assert_eq!(paused, StabilityStatus::MultiFace { faces: 2 });
        assert_eq!(paused.prompt(), Some("One person at a time"));
        assert_eq!(paused.progress(), 0.0);
        // Two faces never lock, however long they stay.
        for offset in (500..2000).step_by(100) {
            assert_eq!(
                tracker.observe(&two, ms(t0, offset)),
                StabilityStatus::MultiFace { faces: 2 }
            );
        }
        // One face remains: the hold starts again from zero.
        assert_eq!(
            tracker.observe(&one, ms(t0, 2000)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        assert!(tracker.observe(&one, ms(t0, 2499)).locked().is_none());
        assert!(tracker.observe(&one, ms(t0, 2500)).locked().is_some());
    }

    #[test]
    fn fr_004_faces_outside_the_zone_are_ignored() {
        let t0 = Instant::now();
        let mut tracker = StabilityTracker::new(config(500));
        // A passer-by at the frame edge does not pause the guided face.
        let with_edge = frame(vec![centered(), face(0.0, 60.0, 50.0)]);
        assert_eq!(
            tracker.observe(&with_edge, t0),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        assert_eq!(
            tracker.observe(&with_edge, ms(t0, 500)),
            StabilityStatus::Locked(centered())
        );
        // Only an edge face means nobody is in the zone.
        let mut tracker = StabilityTracker::new(config(500));
        assert_eq!(
            tracker.observe(&frame(vec![face(0.0, 60.0, 50.0)]), t0),
            StabilityStatus::AlignFace
        );
    }

    #[test]
    fn fr_004_leaving_the_zone_resets_the_timer_to_zero() {
        let t0 = Instant::now();
        let mut tracker = StabilityTracker::new(config(500));
        let one = frame(vec![centered()]);
        tracker.observe(&one, t0);
        assert_eq!(
            tracker.observe(&one, ms(t0, 400)),
            StabilityStatus::Steadying { progress: 0.8 }
        );
        let left = tracker.observe(&frame(vec![face(0.0, 60.0, 50.0)]), ms(t0, 450));
        assert_eq!(left, StabilityStatus::AlignFace);
        assert_eq!(left.progress(), 0.0);
        assert_eq!(
            tracker.observe(&one, ms(t0, 500)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        assert!(tracker.observe(&one, ms(t0, 900)).locked().is_none());
        assert!(tracker.observe(&one, ms(t0, 1000)).locked().is_some());
    }

    #[test]
    fn fr_004_small_face_asks_to_move_closer_and_resets() {
        let t0 = Instant::now();
        let mut tracker = StabilityTracker::new(config(500));
        tracker.observe(&frame(vec![centered()]), t0);
        let small = tracker.observe(&frame(vec![face(145.0, 100.0, 30.0)]), ms(t0, 300));
        assert_eq!(small, StabilityStatus::MoveCloser);
        assert_eq!(small.prompt(), Some(MOVE_CLOSER_PROMPT));
        assert_eq!(
            tracker.observe(&frame(vec![centered()]), ms(t0, 500)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
    }

    #[test]
    fn fr_004_movement_and_frame_gaps_restart_the_hold() {
        let t0 = Instant::now();
        let mut tracker = StabilityTracker::new(config(500));
        let one = frame(vec![centered()]);
        tracker.observe(&one, t0);
        // Small jitter keeps the hold.
        let jitter = frame(vec![face(113.0, 62.0, 102.0)]);
        assert_eq!(
            tracker.observe(&jitter, ms(t0, 250)),
            StabilityStatus::Steadying { progress: 0.5 }
        );
        // A big jump inside the zone restarts it.
        let moved = frame(vec![face(140.0, 60.0, 100.0)]);
        assert_eq!(
            tracker.observe(&moved, ms(t0, 300)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        // So does a big size change.
        let closer = frame(vec![face(130.0, 50.0, 140.0)]);
        assert_eq!(
            tracker.observe(&closer, ms(t0, 350)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        // And a long gap between frames.
        assert_eq!(
            tracker.observe(&closer, ms(t0, 1400)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        assert!(tracker.observe(&closer, ms(t0, 1900)).locked().is_some());
    }

    #[test]
    fn fr_004_reset_drops_a_hold_and_a_cooldown() {
        let t0 = Instant::now();
        let mut tracker = StabilityTracker::new(config(500));
        let one = frame(vec![centered()]);
        tracker.observe(&one, t0);
        tracker.reset();
        assert_eq!(
            tracker.observe(&one, ms(t0, 400)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
        assert!(tracker.observe(&one, ms(t0, 900)).locked().is_some());
        tracker.reset();
        assert_eq!(
            tracker.observe(&one, ms(t0, 1000)),
            StabilityStatus::Steadying { progress: 0.0 }
        );
    }

    #[test]
    fn fr_004_lock_duration_follows_settings_within_the_allowed_range() {
        assert_eq!(
            StabilityConfig::default().lock_duration,
            Duration::from_millis(750)
        );
        for (setting, expected) in [(500, 500), (900, 900), (100, 500), (5000, 1000)] {
            assert_eq!(
                StabilityConfig::default()
                    .with_lock_ms(setting)
                    .lock_duration,
                Duration::from_millis(expected)
            );
        }
    }

    #[test]
    fn fr_004_zone_rejects_empty_frames_and_non_finite_boxes() {
        let zone = AlignmentZone::default();
        assert!(zone.contains(&centered(), W, H));
        assert!(!zone.contains(&centered(), 0, H));
        assert!(!zone.contains(&face(f32::NAN, 60.0, 100.0), W, H));
        let mut tracker = StabilityTracker::new(config(500));
        assert_eq!(
            tracker.observe(&FaceDetections::new(0, 0, vec![centered()]), Instant::now()),
            StabilityStatus::AlignFace
        );
    }

    #[test]
    fn fr_004_status_names_are_stable_snake_case() {
        let names = [
            StabilityStatus::AlignFace.name(),
            StabilityStatus::MoveCloser.name(),
            StabilityStatus::MultiFace { faces: 2 }.name(),
            StabilityStatus::Steadying { progress: 0.5 }.name(),
            StabilityStatus::Locked(centered()).name(),
            StabilityStatus::Cooldown.name(),
        ];
        assert_eq!(
            names,
            [
                "align_face",
                "move_closer",
                "multi_face",
                "steadying",
                "locked",
                "cooldown"
            ]
        );
    }
}
