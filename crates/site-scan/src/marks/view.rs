//! One photo tied to the floor, and things placed by the pixels someone tapped.
//!
//! Every number found here keeps a list of how far each independent error, taken at
//! one standard deviation, would have moved it. Seven of them belong to the camera
//! and are shared by everything read from the photo, so a gap between two things in
//! one photo doesn't count the camera's error twice.

use super::{Lens, MarkError, Photo};
use crate::camera::{Intrinsics, Pose};
use crate::math::{self, V3};
use crate::metrology::{self, CalibrationError, FloorCalibration};
use crate::session::TAPE_SIGMA_M;

/// Turn (3), place (3) and the logarithm of the focal length.
pub(super) const CAMERA: usize = 7;

/// A careful tap misses by this many pixels in a picture this wide, along each axis,
/// one standard deviation.
const TAP_SIGMA_PX: f64 = 2.0;
const TAP_WIDTH_PX: f64 = 1280.0;
/// A lens angle from a data sheet, and one from a proper calibration, relative.
const TYPED_LENS_SIGMA: f64 = 0.03;
const KNOWN_LENS_SIGMA: f64 = 0.005;
/// Beyond this the lens worked out from the marks is a guess, relative.
const MAX_LENS_SIGMA: f64 = 0.2;
/// Phones and ordinary cameras see between these angles, degrees across.
const LENS_DEG: std::ops::Range<f64> = 15.0..140.0;
/// Start for the search when the marks alone give no start.
const USUAL_LENS_DEG: f64 = 68.0;

#[derive(Debug, Clone, Copy)]
struct Camera {
    k: Intrinsics,
    pose: Pose,
}

impl Camera {
    fn nudged(&self, d: &[f64; CAMERA]) -> Self {
        let mut k = self.k;
        k.fx *= d[6].exp();
        k.fy *= d[6].exp();
        let [a, b, c, x, y, z, _] = *d;
        Self {
            k,
            pose: metrology::nudged(&self.pose, &[a, b, c, x, y, z]),
        }
    }

    fn see(&self, p: V3) -> Option<[f64; 2]> {
        self.k.project(self.pose.to_camera(p))
    }
}

/// How one number moves with every independent error.
#[derive(Debug, Clone)]
pub(super) struct Doubt {
    cameras: Vec<(usize, [f64; CAMERA])>,
    /// Variance from errors nothing else shares.
    own: f64,
}

impl Doubt {
    pub(super) fn own(sigma: f64) -> Self {
        Self {
            cameras: Vec::new(),
            own: sigma * sigma,
        }
    }

    /// Doubt of the difference of two numbers. What moves both alike cancels.
    pub(super) fn minus(mut self, other: Self) -> Self {
        for (photo, moves) in other.cameras {
            match self.cameras.iter_mut().find(|c| c.0 == photo) {
                Some((_, sum)) => sum.iter_mut().zip(moves).for_each(|(s, m)| *s -= m),
                None => self.cameras.push((photo, moves)),
            }
        }
        self.own += other.own;
        self
    }

    pub(super) fn sigma(&self) -> f64 {
        let cameras: f64 = self.cameras.iter().flat_map(|c| c.1).map(|m| m * m).sum();
        (cameras + self.own).sqrt()
    }
}

/// `N` numbers read from one photo.
#[derive(Debug, Clone)]
pub(super) struct Placed<const N: usize> {
    pub(super) x: [f64; N],
    photo: usize,
    by_camera: [[f64; N]; CAMERA],
    by_taps: Vec<[f64; N]>,
    /// Sum of squared misses, in standard deviations of a tap.
    pub(super) chi2: f64,
}

impl<const N: usize> Placed<N> {
    /// Doubt of a number that changes by `slope` with each of the `N`.
    pub(super) fn doubt(&self, slope: &[f64; N]) -> Doubt {
        let along = |m: &[f64; N]| m.iter().zip(slope).map(|(a, b)| a * b).sum::<f64>();
        Doubt {
            cameras: vec![(
                self.photo,
                std::array::from_fn(|k| along(&self.by_camera[k])),
            )],
            own: self.by_taps.iter().map(|m| along(m).powi(2)).sum(),
        }
    }

    /// The same place described by `M` numbers that depend on these in a straight
    /// line: `rows[i]` holds the slopes of the i-th.
    pub(super) fn turned_into<const M: usize>(
        &self,
        x: [f64; M],
        rows: &[[f64; N]; M],
    ) -> Placed<M> {
        let along = |m: &[f64; N]| rows.map(|r| m.iter().zip(r).map(|(a, b)| a * b).sum::<f64>());
        Placed {
            x,
            photo: self.photo,
            by_camera: self.by_camera.map(|m| along(&m)),
            by_taps: self.by_taps.iter().map(along).collect(),
            chi2: self.chi2,
        }
    }
}

/// A photo whose camera is known.
#[derive(Debug, Clone)]
pub(super) struct View {
    photo: usize,
    camera: Camera,
    floor: FloorCalibration,
    tap_px: f64,
    /// Seven independent errors of the camera, each at one standard deviation.
    errors: [[f64; CAMERA]; CAMERA],
}

impl View {
    /// Works out the camera from the floor marks. `photo` is its place in the scan.
    ///
    /// Four marks give eight numbers and the camera takes seven, lens included. The
    /// lens shows in how fast the floor shrinks with distance, so it can't be read
    /// from a picture taken straight down. The search weighs each mark by a tapping
    /// error and a tape error of one centimetre.
    pub(super) fn new(photo: usize, p: &Photo) -> Result<Self, MarkError> {
        let name = || p.id.clone();
        if p.floor_marks.len() < 4 {
            return Err(MarkError::TooFewFloorMarks {
                photo: name(),
                got: p.floor_marks.len(),
            });
        }
        let floor: Vec<[f64; 2]> = p.floor_marks.iter().map(|m| m.floor_m).collect();
        if on_one_line(&floor) {
            return Err(MarkError::MarksOnOneLine { photo: name() });
        }
        let refused = |e| match e {
            CalibrationError::Mirrored => MarkError::MirroredMarks { photo: name() },
            _ => MarkError::MarksOnOneLine { photo: name() },
        };
        let (width, height) = (p.width as usize, p.height as usize);
        let from_deg = |deg: f64| Intrinsics::from_hfov(width, height, deg.to_radians());
        let (start, lens_sigma) = match p.lens {
            Lens::Unknown => {
                let k = lens_from_marks(p).filter(|k| LENS_DEG.contains(&hfov_deg(k)));
                (k.unwrap_or_else(|| from_deg(USUAL_LENS_DEG)), None)
            }
            Lens::HorizontalFovDeg(deg) => (from_deg(deg), Some(TYPED_LENS_SIGMA)),
            Lens::Known(k) => (k, Some(KNOWN_LENS_SIGMA)),
        };
        let rays: Vec<[f64; 2]> = p
            .floor_marks
            .iter()
            .map(|m| {
                let r = start.unproject(m.pixel, 1.0);
                [r[0], r[1]]
            })
            .collect();
        let h = metrology::homography(&floor, &rays)
            .ok_or_else(|| MarkError::MarksOnOneLine { photo: name() })?;
        let pose = metrology::pose_from_homography(&h, &floor).map_err(refused)?;
        let first = Camera { k: start, pose };
        let tap_px = TAP_SIGMA_PX * p.width as f64 / TAP_WIDTH_PX;
        let sigmas: Vec<f64> = floor
            .iter()
            .map(|m| {
                let depth = first.pose.to_camera([m[0], m[1], 0.0])[2];
                tap_px.hypot(TAPE_SIGMA_M * start.fx / depth)
            })
            .collect();
        let misses = |c: &Camera| {
            let mut out = Vec::with_capacity(2 * floor.len() + 1);
            for ((mark, at), sigma) in p.floor_marks.iter().zip(&floor).zip(&sigmas) {
                let q = c.see([at[0], at[1], 0.0])?;
                out.push((q[0] - mark.pixel[0]) / sigma);
                out.push((q[1] - mark.pixel[1]) / sigma);
            }
            if let Some(s) = lens_sigma {
                out.push((c.k.fx / start.fx).ln() / s);
            }
            Some(out)
        };
        let camera = math::least_squares(first, Camera::nudged, misses);
        let (now, rows) = math::slopes(&camera, &Camera::nudged, &misses)
            .ok_or_else(|| MarkError::MarksOnOneLine { photo: name() })?;
        let (normal, _) = math::normal_equations(&rows, &now);
        let (values, vectors) = math::symmetric_eigen(normal);
        let spare = now.len() as f64 - CAMERA as f64;
        let chi2: f64 = now.iter().map(|m| m * m).sum();
        // Marks that miss by more than taps and tape explain hold some other slip, such
        // as a side written down wrong, so everything read from them is less sure.
        let worse = (chi2 / spare).sqrt().max(1.0);
        let errors: [[f64; CAMERA]; CAMERA] =
            std::array::from_fn(|i| vectors[i].map(|v| worse * v / values[i].max(1e-12).sqrt()));
        let view = Self {
            photo,
            camera,
            floor: FloorCalibration::from_parts(camera.k, camera.pose, 0.0),
            tap_px,
            errors,
        };
        let unclear = lens_sigma.is_none()
            && (view.lens_sigma() > MAX_LENS_SIGMA || !LENS_DEG.contains(&view.hfov_deg()));
        let misfit = chi2.is_nan() || chi2 > 16.0 + 3.0 * spare;
        // A lens that nobody uses, or that can't be told, often hides a slip in the
        // marks. Then the misses are larger than shaky taps explain.
        if camera.pose.t[2] <= 0.0 || misfit || (unclear && worse > 2.0) {
            return Err(MarkError::MarksDontFit {
                photo: name(),
                miss_px: view.marks_rms_px(p),
            });
        }
        if unclear {
            return Err(MarkError::LensUnclear { photo: name() });
        }
        Ok(view)
    }

    /// How far the floor marks land from where they were tapped, root mean square.
    pub(super) fn marks_rms_px(&self, p: &Photo) -> f64 {
        let sum: f64 = p
            .floor_marks
            .iter()
            .filter_map(|m| {
                let q = self.camera.see([m.floor_m[0], m.floor_m[1], 0.0])?;
                Some((q[0] - m.pixel[0]).powi(2) + (q[1] - m.pixel[1]).powi(2))
            })
            .sum();
        (sum / p.floor_marks.len() as f64).sqrt()
    }

    pub(super) fn hfov_deg(&self) -> f64 {
        hfov_deg(&self.camera.k)
    }

    /// Relative error of the focal length.
    pub(super) fn lens_sigma(&self) -> f64 {
        self.errors.iter().map(|e| e[6] * e[6]).sum::<f64>().sqrt()
    }

    /// Where the camera hangs, and the error of its height.
    pub(super) fn eye(&self) -> (V3, f64) {
        let sigma = self.errors.iter().map(|e| e[5] * e[5]).sum::<f64>().sqrt();
        (self.camera.pose.t, sigma)
    }

    pub(super) fn tap_px(&self) -> f64 {
        self.tap_px
    }

    pub(super) fn see(&self, p: V3) -> Option<[f64; 2]> {
        self.camera.see(p)
    }

    pub(super) fn floor_point(&self, pixel: [f64; 2]) -> Option<[f64; 2]> {
        self.floor.floor_point(pixel)
    }

    pub(super) fn height_above(&self, base: [f64; 2], top: [f64; 2]) -> Option<f64> {
        self.floor.height_above(base, top)
    }

    /// Finds the `N` numbers whose `points` land closest to the taps, starting from
    /// a rough guess, and what every error would do to them.
    pub(super) fn place<const N: usize>(
        &self,
        guess: [f64; N],
        points: impl Fn(&[f64; N]) -> Vec<V3>,
        taps: &[[f64; 2]],
    ) -> Option<Placed<N>> {
        let misses = |camera: &Camera, x: &[f64; N]| -> Option<Vec<f64>> {
            let mut out = Vec::with_capacity(2 * taps.len());
            for (p, tap) in points(x).into_iter().zip(taps) {
                let q = camera.see(p)?;
                out.push((q[0] - tap[0]) / self.tap_px);
                out.push((q[1] - tap[1]) / self.tap_px);
            }
            Some(out)
        };
        let step = |x: &[f64; N], d: &[f64; N]| std::array::from_fn(|i| x[i] + d[i]);
        let here = |x: &[f64; N]| misses(&self.camera, x);
        let x = math::least_squares(guess, step, here);
        let (now, rows) = math::slopes(&x, &step, &here)?;
        let (normal, _) = math::normal_equations(&rows, &now);
        let mut by_camera = [[0.0; N]; CAMERA];
        for (out, e) in by_camera.iter_mut().zip(&self.errors) {
            let more = misses(&self.camera.nudged(e), &x)?;
            let less = misses(&self.camera.nudged(&e.map(|v| -v)), &x)?;
            let moved: Vec<f64> = more.iter().zip(&less).map(|(a, b)| (a - b) / 2.0).collect();
            let (_, pull) = math::normal_equations(&rows, &moved);
            *out = math::solve(normal, pull)?;
        }
        let (values, vectors) = math::symmetric_eigen(normal);
        let by_taps = values
            .iter()
            .zip(vectors)
            .map(|(value, vector)| vector.map(|v| v / value.max(1e-12).sqrt()))
            .collect();
        x.iter().all(|v| v.is_finite()).then(|| Placed {
            x,
            photo: self.photo,
            by_camera,
            by_taps,
            chi2: now.iter().map(|m| m * m).sum(),
        })
    }
}

fn hfov_deg(k: &Intrinsics) -> f64 {
    2.0 * (k.width as f64 / (2.0 * k.fx)).atan().to_degrees()
}

/// Whether the marks are too close to one line to hold a floor in place.
fn on_one_line(floor: &[[f64; 2]]) -> bool {
    let n = floor.len() as f64;
    let mean = [0, 1].map(|i| floor.iter().map(|p| p[i]).sum::<f64>() / n);
    let mut spread = [[0.0; 2]; 2];
    for p in floor {
        let d = [p[0] - mean[0], p[1] - mean[1]];
        for i in 0..2 {
            for j in 0..2 {
                spread[i][j] += d[i] * d[j];
            }
        }
    }
    let ([least, most], _) = math::symmetric_eigen(spread);
    !(least > 0.0025 * most && most > 0.0)
}

/// Focal length from the two rules a floor picture obeys: directions at right angles
/// on the floor must be at right angles in space, and a metre must be a metre along
/// both. Assumes square pixels and a picture that wasn't cropped off centre.
fn lens_from_marks(p: &Photo) -> Option<Intrinsics> {
    let mut k = Intrinsics::from_hfov(
        p.width as usize,
        p.height as usize,
        USUAL_LENS_DEG.to_radians(),
    );
    let size = p.width as f64;
    let seen: Vec<[f64; 2]> = p
        .floor_marks
        .iter()
        .map(|m| [(m.pixel[0] - k.cx) / size, (m.pixel[1] - k.cy) / size])
        .collect();
    let floor: Vec<[f64; 2]> = p.floor_marks.iter().map(|m| m.floor_m).collect();
    let h = metrology::homography(&floor, &seen)?;
    let [a, b, _] = math::transpose(&h);
    let flat = [
        a[0] * b[0] + a[1] * b[1],
        a[0] * a[0] + a[1] * a[1] - b[0] * b[0] - b[1] * b[1],
    ];
    let deep = [a[2] * b[2], a[2] * a[2] - b[2] * b[2]];
    let one_over_f2 =
        -(flat[0] * deep[0] + flat[1] * deep[1]) / (flat[0] * flat[0] + flat[1] * flat[1]);
    let f = size / one_over_f2.sqrt();
    (one_over_f2 > 0.0 && f.is_finite()).then(|| {
        k.fx = f;
        k.fy = f;
        k
    })
}
