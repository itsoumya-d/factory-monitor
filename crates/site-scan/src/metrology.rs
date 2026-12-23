//! Measuring from a single fixed camera, without any depth model.
//!
//! Four or more floor marks with known positions pin the camera to the floor. From
//! then on a pixel on the floor is a place, and a pixel straight above a known
//! place is a height. This is the path for ordinary CCTV.

use crate::camera::{Intrinsics, Pose};
use crate::math::{self, M3, V3, solve, symmetric_eigen};

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CalibrationError {
    /// At least four marks are needed.
    TooFewPoints { got: usize },
    /// The marks lie on or near one line, or on top of each other.
    Degenerate,
    /// The marks only fit a camera below the floor. Two of them are swapped, or the
    /// floor plan is mirrored.
    Mirrored,
    /// The marks do not fit any camera with this lens well.
    PoorFit { rms_px: f64 },
}

impl std::fmt::Display for CalibrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooFewPoints { got } => {
                write!(f, "At least 4 floor marks are needed, but there are {got}.")
            }
            Self::Degenerate => {
                write!(
                    f,
                    "The floor marks lie on one line. Spread them over the floor."
                )
            }
            Self::Mirrored => write!(f, "The floor marks are mirrored. Check their order."),
            Self::PoorFit { rms_px } => write!(
                f,
                "The floor marks miss by {rms_px:.0} pixels. Check their positions and the lens data."
            ),
        }
    }
}

impl std::error::Error for CalibrationError {}

/// Marks that miss by more than this, on average, were entered wrongly.
const MAX_RMS_PX: f64 = 15.0;

/// A fixed camera whose place above the floor is known.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FloorCalibration {
    intrinsics: Intrinsics,
    pose: Pose,
    rms_px: f64,
}

impl FloorCalibration {
    /// Works out the camera pose from floor marks given as `(pixel, floor metres)`.
    /// Pixels must be free of lens distortion, see [`Intrinsics::undistort_point`].
    pub fn from_floor_points(
        marks: &[([f64; 2], [f64; 2])],
        intrinsics: &Intrinsics,
    ) -> Result<Self, CalibrationError> {
        if marks.len() < 4 {
            return Err(CalibrationError::TooFewPoints { got: marks.len() });
        }
        let rays: Vec<[f64; 2]> = marks
            .iter()
            .map(|(px, _)| {
                let r = intrinsics.unproject(*px, 1.0);
                [r[0], r[1]]
            })
            .collect();
        let floor: Vec<[f64; 2]> = marks.iter().map(|m| m.1).collect();
        let h = homography(&floor, &rays).ok_or(CalibrationError::Degenerate)?;
        let start = pose_from_homography(&h, &floor)?;
        let pose = refine(start, marks, intrinsics);
        let rms_px = rms(&pose, marks, intrinsics);
        if !rms_px.is_finite() || rms_px > MAX_RMS_PX {
            return Err(CalibrationError::PoorFit { rms_px });
        }
        Ok(Self {
            intrinsics: *intrinsics,
            pose,
            rms_px,
        })
    }

    pub fn pose(&self) -> &Pose {
        &self.pose
    }

    /// How far the marks land from where they were clicked, root mean square. With
    /// only four marks this is always small and proves little.
    pub fn reprojection_rms_px(&self) -> f64 {
        self.rms_px
    }

    fn ray(&self, pixel: [f64; 2]) -> V3 {
        math::mat_vec(&self.pose.r, self.intrinsics.unproject(pixel, 1.0))
    }

    /// Place on the floor seen at a pixel, or `None` at or above the horizon.
    pub fn floor_point(&self, pixel: [f64; 2]) -> Option<[f64; 2]> {
        let ray = self.ray(pixel);
        if ray[2] > -1e-6 * math::norm(ray) {
            return None;
        }
        let p = math::add(self.pose.t, math::scale(ray, -self.pose.t[2] / ray[2]));
        Some([p[0], p[1]])
    }

    /// Height of an upright thing from the pixel where it meets the floor and the
    /// pixel at its top. `None` when the base is not on the floor, or the camera
    /// looks straight down on it.
    pub fn height_above(&self, base_px: [f64; 2], top_px: [f64; 2]) -> Option<f64> {
        let base = self.floor_point(base_px)?;
        let ray = math::unit(self.ray(top_px))?;
        // Closest approach of the view ray to the upright line through the base.
        let flat = ray[0] * ray[0] + ray[1] * ray[1];
        if flat < 1e-6 {
            return None;
        }
        let along =
            ((base[0] - self.pose.t[0]) * ray[0] + (base[1] - self.pose.t[1]) * ray[1]) / flat;
        (along > 0.0).then(|| self.pose.t[2] + along * ray[2])
    }
}

/// Moves points to mean zero and mean distance sqrt(2), which keeps the solve stable.
fn normalise(pts: &[[f64; 2]]) -> Option<(Vec<[f64; 2]>, f64, [f64; 2])> {
    let n = pts.len() as f64;
    let mean = [0, 1].map(|i| pts.iter().map(|p| p[i]).sum::<f64>() / n);
    let spread = pts
        .iter()
        .map(|p| (p[0] - mean[0]).hypot(p[1] - mean[1]))
        .sum::<f64>()
        / n;
    let s = std::f64::consts::SQRT_2 / spread;
    s.is_finite().then(|| {
        let moved = pts
            .iter()
            .map(|p| [(p[0] - mean[0]) * s, (p[1] - mean[1]) * s])
            .collect();
        (moved, s, mean)
    })
}

/// Homography taking `from` to `to` (normalised direct linear transform). `None`
/// when the points do not determine it.
fn homography(from: &[[f64; 2]], to: &[[f64; 2]]) -> Option<M3> {
    let (a, sa, ma) = normalise(from)?;
    let (b, sb, mb) = normalise(to)?;
    let mut ata = [[0.0; 9]; 9];
    for (p, q) in a.iter().zip(&b) {
        let ([x, y], [u, v]) = (*p, *q);
        for row in [
            [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, -u],
            [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, -v],
        ] {
            for (out, r) in ata.iter_mut().zip(row) {
                for (o, c) in out.iter_mut().zip(row) {
                    *o += r * c;
                }
            }
        }
    }
    let (values, vectors) = symmetric_eigen(ata);
    // A second near-zero value means a whole family of answers fits.
    if values[1] <= 1e-7 * values[8] {
        return None;
    }
    let h = vectors[0];
    let h = [[h[0], h[1], h[2]], [h[3], h[4], h[5]], [h[6], h[7], h[8]]];
    let undo_b = [
        [1.0 / sb, 0.0, mb[0]],
        [0.0, 1.0 / sb, mb[1]],
        [0.0, 0.0, 1.0],
    ];
    let do_a = [
        [sa, 0.0, -sa * ma[0]],
        [0.0, sa, -sa * ma[1]],
        [0.0, 0.0, 1.0],
    ];
    Some(math::mat_mul(&undo_b, &math::mat_mul(&h, &do_a)))
}

/// Splits the homography into the camera's turn and place. Of the two signs, the one
/// with the camera above the floor is kept, and the marks must then be in front.
fn pose_from_homography(h: &M3, floor: &[[f64; 2]]) -> Result<Pose, CalibrationError> {
    let columns = math::transpose(h);
    let size = 0.5 * (math::norm(columns[0]) + math::norm(columns[1]));
    if size <= 0.0 || !size.is_finite() {
        return Err(CalibrationError::Degenerate);
    }
    for sign in [1.0, -1.0] {
        let [a, b, t] = columns.map(|c| math::scale(c, sign / size));
        // World to camera, and from it the camera to world.
        let world_to_cam = math::transpose(&[a, b, math::cross(a, b)]);
        let r = math::nearest_rotation(&world_to_cam).ok_or(CalibrationError::Degenerate)?;
        let back = math::transpose(&r);
        let pose = Pose {
            r: back,
            t: math::scale(math::mat_vec(&back, t), -1.0),
        };
        if pose.t[2] > 0.0 {
            let in_front = floor
                .iter()
                .all(|p| pose.to_camera([p[0], p[1], 0.0])[2] > 0.0);
            return if in_front {
                Ok(pose)
            } else {
                Err(CalibrationError::Mirrored)
            };
        }
    }
    Err(CalibrationError::Degenerate)
}

/// Pixel errors of all marks, one pair per mark.
fn misses(pose: &Pose, marks: &[([f64; 2], [f64; 2])], k: &Intrinsics) -> Option<Vec<[f64; 2]>> {
    marks
        .iter()
        .map(|(px, p)| {
            let q = k.project(pose.to_camera([p[0], p[1], 0.0]))?;
            Some([q[0] - px[0], q[1] - px[1]])
        })
        .collect()
}

fn rms(pose: &Pose, marks: &[([f64; 2], [f64; 2])], k: &Intrinsics) -> f64 {
    misses(pose, marks, k).map_or(f64::INFINITY, |m| {
        (m.iter().map(|e| e[0] * e[0] + e[1] * e[1]).sum::<f64>() / m.len() as f64).sqrt()
    })
}

/// The pose after a small turn (rotation vector) and a small step.
fn nudged(pose: &Pose, d: [f64; 6]) -> Pose {
    let w = [d[0], d[1], d[2]];
    let angle = math::norm(w);
    let turn = match math::unit(w) {
        Some([x, y, z]) => {
            let (s, c) = angle.sin_cos();
            let v = 1.0 - c;
            [
                [c + x * x * v, x * y * v - z * s, x * z * v + y * s],
                [y * x * v + z * s, c + y * y * v, y * z * v - x * s],
                [z * x * v - y * s, z * y * v + x * s, c + z * z * v],
            ]
        }
        None => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    };
    Pose {
        r: math::mat_mul(&turn, &pose.r),
        t: math::add(pose.t, [d[3], d[4], d[5]]),
    }
}

/// Moves the pose until the marks land as close to their pixels as they can
/// (Levenberg-Marquardt). The direct solution above balances the wrong error.
fn refine(start: Pose, marks: &[([f64; 2], [f64; 2])], k: &Intrinsics) -> Pose {
    const STEP: f64 = 1e-6;
    let mut pose = start;
    let mut damping = 1e-3;
    for _ in 0..50 {
        let Some(now) = misses(&pose, marks, k) else {
            break;
        };
        let mut slopes = Vec::new();
        for i in 0..6 {
            let mut d = [0.0; 6];
            d[i] = STEP;
            match misses(&nudged(&pose, d), marks, k) {
                Some(moved) => slopes.push(moved),
                None => return pose,
            }
        }
        let (mut a, mut b) = ([[0.0; 6]; 6], [0.0; 6]);
        for (m, e) in now.iter().enumerate() {
            for (axis, miss) in e.iter().enumerate() {
                let g: [f64; 6] = std::array::from_fn(|i| (slopes[i][m][axis] - miss) / STEP);
                for i in 0..6 {
                    b[i] -= g[i] * miss;
                    for j in 0..6 {
                        a[i][j] += g[i] * g[j];
                    }
                }
            }
        }
        for (i, row) in a.iter_mut().enumerate() {
            row[i] *= 1.0 + damping;
        }
        let Some(d) = solve(a, b) else { break };
        let next = nudged(&pose, d);
        if rms(&next, marks, k) < rms(&pose, marks, k) {
            pose = next;
            damping *= 0.2;
            if d.iter().all(|x| x.abs() < 1e-10) {
                break;
            }
        } else {
            damping *= 10.0;
            if damping > 1e9 {
                break;
            }
        }
    }
    pose
}
