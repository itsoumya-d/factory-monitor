//! Depth images, and fixing their scale from the floor.

use crate::camera::{Intrinsics, Pose};
use crate::math::{self, Rng, solve};
use crate::types::Provenance;

/// One depth image with the camera that took it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DepthView {
    pub camera_id: String,
    /// Pinhole. Undistort wide frames before estimating depth.
    pub intrinsics: Intrinsics,
    pub pose: Pose,
    /// Depth along the optical axis, row by row, metres. Zero, negative or NaN
    /// means no data.
    pub depth_m: Vec<f32>,
    pub provenance: Provenance,
}

impl DepthView {
    /// Depth at a pixel, or `None` where the camera gave nothing.
    pub fn depth(&self, u: usize, v: usize) -> Option<f64> {
        let d = f64::from(*self.depth_m.get(v * self.intrinsics.width + u)?);
        (d.is_finite() && d > 0.0).then_some(d)
    }
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DepthError {
    /// The depth image or mask does not have width x height values.
    WrongSize { expected: usize, got: usize },
    /// Too few pixels behave like a floor.
    FloorNotFound { inlier_share: f64 },
}

impl std::fmt::Display for DepthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongSize { expected, got } => {
                write!(f, "Expected {expected} depth values but got {got}.")
            }
            Self::FloorNotFound { inlier_share } => write!(
                f,
                "Only {:.0} percent of the picture looks like floor. The camera needs to see more of it.",
                inlier_share * 100.0
            ),
        }
    }
}

impl std::error::Error for DepthError {}

/// A depth image brought to metric scale by the floor.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Anchored {
    pub view: DepthView,
    /// `metric = scale * raw + shift_m`.
    pub scale: f64,
    pub shift_m: f64,
    /// Share of the usable pixels that lie on the floor after the fit.
    pub inlier_share: f64,
}

const ANCHOR_SAMPLES: usize = 4000;
const ANCHOR_TRIALS: usize = 400;
/// On the floor within this share of the distance.
const ON_FLOOR: f64 = 0.03;
/// Farther than the floor by this share. A camera can't see through a floor.
const BEHIND_FLOOR: f64 = 0.08;
/// Beyond this the floor is too flat to the view to anchor on.
const MAX_FLOOR_RANGE_M: f64 = 60.0;

/// Learned depth gives shape but not size. The camera's calibrated pose says how
/// far the floor is at every pixel, so the floor pixels give the scale, and with
/// `fit_shift` an offset as well.
///
/// Without a mask the floor is found by itself: it is the surface that nothing
/// lies behind.
pub fn anchor_to_floor(
    view: &DepthView,
    floor_mask: Option<&[bool]>,
    fit_shift: bool,
) -> Result<Anchored, DepthError> {
    let k = &view.intrinsics;
    let expected = k.width * k.height;
    for got in [Some(view.depth_m.len()), floor_mask.map(<[bool]>::len)]
        .into_iter()
        .flatten()
    {
        if got != expected {
            return Err(DepthError::WrongSize { expected, got });
        }
    }
    // Pairs of (raw depth, depth of the floor along the same ray).
    let mut pairs = Vec::new();
    let stride = expected.div_ceil(ANCHOR_SAMPLES * 4).max(1);
    for i in (0..expected).step_by(stride) {
        if floor_mask.is_some_and(|m| !m[i]) {
            continue;
        }
        let (u, v) = (i % k.width, i / k.width);
        let ray = math::mat_vec(&view.pose.r, k.unproject([u as f64, v as f64], 1.0));
        let floor = -view.pose.t[2] / ray[2];
        if let Some(raw) = view.depth(u, v)
            && floor > 0.0
            && floor < MAX_FLOOR_RANGE_M
        {
            pairs.push((raw, floor));
        }
    }
    let not_found = |inlier_share| DepthError::FloorNotFound { inlier_share };
    if pairs.len() < 50 {
        return Err(not_found(0.0));
    }
    let on_floor = |(s, b): (f64, f64), (raw, floor): (f64, f64)| {
        (s * raw + b - floor).abs() < ON_FLOOR * floor
    };
    let mut rng = Rng::new(0x000f_1008);
    let mut best = (f64::NEG_INFINITY, (1.0, 0.0));
    for _ in 0..ANCHOR_TRIALS {
        let p = pairs[rng.below(pairs.len())];
        let model = if fit_shift {
            let q = pairs[rng.below(pairs.len())];
            if (p.0 - q.0).abs() < 0.1 * p.0 {
                continue;
            }
            let s = (p.1 - q.1) / (p.0 - q.0);
            (s, p.1 - s * p.0)
        } else {
            (p.1 / p.0, 0.0)
        };
        if model.0 <= 0.0 {
            continue;
        }
        let score: f64 = pairs
            .iter()
            .step_by(4)
            .map(|&(raw, floor)| {
                let off = (model.0 * raw + model.1) / floor - 1.0;
                if off > BEHIND_FLOOR {
                    -3.0
                } else {
                    f64::from(u8::from(off.abs() < ON_FLOOR))
                }
            })
            .sum();
        if score > best.0 {
            best = (score, model);
        }
    }
    let mut model = best.1;
    for _ in 0..10 {
        // Depth noise grows with distance, so weigh by 1 / distance squared.
        let (mut a, mut b) = ([[0.0; 2]; 2], [0.0; 2]);
        for &(raw, floor) in pairs.iter().filter(|p| on_floor(model, **p)) {
            let w = 1.0 / (floor * floor);
            a[0][0] += w * raw * raw;
            a[0][1] += w * raw;
            a[1][1] += w;
            b[0] += w * raw * floor;
            b[1] += w * floor;
        }
        a[1][0] = a[0][1];
        model = if fit_shift {
            match solve(a, b) {
                Some([s, shift]) => (s, shift),
                None => return Err(not_found(0.0)),
            }
        } else if a[0][0] > 0.0 {
            (b[0] / a[0][0], 0.0)
        } else {
            return Err(not_found(0.0));
        };
    }
    let inliers = pairs.iter().filter(|p| on_floor(model, **p)).count();
    let inlier_share = inliers as f64 / pairs.len() as f64;
    if inlier_share < 0.1 || model.0 <= 0.0 {
        return Err(not_found(inlier_share));
    }
    let mut out = view.clone();
    for d in &mut out.depth_m {
        if d.is_finite() && *d > 0.0 {
            *d = (model.0 * f64::from(*d) + model.1).max(0.0) as f32;
        }
    }
    Ok(Anchored {
        view: out,
        scale: model.0,
        shift_m: model.1,
        inlier_share,
    })
}
