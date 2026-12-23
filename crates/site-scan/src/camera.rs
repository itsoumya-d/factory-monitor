//! Pinhole camera, Brown lens distortion and camera poses.
//!
//! Camera frame: `x` right, `y` down, `z` forward. Pixel `(0, 0)` is the centre of
//! the top-left pixel.

use crate::math::{self, M3, V3};

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Intrinsics {
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    pub width: usize,
    pub height: usize,
}

impl Intrinsics {
    /// Square pixels, optical axis through the image centre.
    pub fn from_hfov(width: usize, height: usize, hfov_rad: f64) -> Self {
        let f = width as f64 / (2.0 * (hfov_rad / 2.0).tan());
        Self {
            fx: f,
            fy: f,
            cx: (width as f64 - 1.0) / 2.0,
            cy: (height as f64 - 1.0) / 2.0,
            width,
            height,
        }
    }

    /// Pixel of a point in the camera frame. `None` behind the camera; the pixel
    /// may lie outside the image.
    pub fn project(&self, p: V3) -> Option<[f64; 2]> {
        (p[2] > 1e-9).then(|| {
            [
                self.fx * p[0] / p[2] + self.cx,
                self.fy * p[1] / p[2] + self.cy,
            ]
        })
    }

    /// Point in the camera frame at a depth along `z`.
    pub fn unproject(&self, px: [f64; 2], z_depth: f64) -> V3 {
        [
            (px[0] - self.cx) / self.fx * z_depth,
            (px[1] - self.cy) / self.fy * z_depth,
            z_depth,
        ]
    }

    /// Where a pinhole camera would have seen a pixel of the distorted image.
    pub fn undistort_point(&self, px: [f64; 2], lens: &Distortion) -> [f64; 2] {
        let xd = (px[0] - self.cx) / self.fx;
        let yd = (px[1] - self.cy) / self.fy;
        let (mut x, mut y) = (xd, yd);
        for _ in 0..50 {
            let (ex, ey) = lens.apply(x, y);
            let (dx, dy) = (xd - ex, yd - ey);
            x += dx;
            y += dy;
            if dx.abs().max(dy.abs()) < 1e-12 {
                break;
            }
        }
        [x * self.fx + self.cx, y * self.fy + self.cy]
    }

    /// Inverse of [`Self::undistort_point`].
    pub fn distort_point(&self, px: [f64; 2], lens: &Distortion) -> [f64; 2] {
        let (x, y) = lens.apply((px[0] - self.cx) / self.fx, (px[1] - self.cy) / self.fy);
        [x * self.fx + self.cx, y * self.fy + self.cy]
    }
}

/// Brown lens model, coefficients in OpenCV order.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Distortion {
    pub k1: f64,
    pub k2: f64,
    pub p1: f64,
    pub p2: f64,
    pub k3: f64,
}

impl Distortion {
    fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let r2 = x * x + y * y;
        let radial = 1.0 + r2 * (self.k1 + r2 * (self.k2 + r2 * self.k3));
        (
            x * radial + 2.0 * self.p1 * x * y + self.p2 * (r2 + 2.0 * x * x),
            y * radial + self.p1 * (r2 + 2.0 * y * y) + 2.0 * self.p2 * x * y,
        )
    }
}

/// Maps the camera frame to the world: `world = r * cam + t`, so `t` is where the
/// camera stands.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Pose {
    pub r: M3,
    pub t: V3,
}

impl Pose {
    /// Camera at `eye` looking at `target`, image upright. `None` when it looks
    /// straight up or down, where "upright" has no meaning.
    pub fn look_at(eye: V3, target: V3) -> Option<Self> {
        let z = math::unit(math::sub(target, eye))?;
        let x = math::unit(math::cross(z, [0.0, 0.0, 1.0]))?;
        let y = math::cross(z, x);
        Some(Self {
            r: math::transpose(&[x, y, z]),
            t: eye,
        })
    }

    pub fn to_world(&self, cam: V3) -> V3 {
        math::add(math::mat_vec(&self.r, cam), self.t)
    }

    pub fn to_camera(&self, world: V3) -> V3 {
        math::mat_vec(&math::transpose(&self.r), math::sub(world, self.t))
    }

    /// The same camera after the world is turned by `r` and then moved by `t`.
    pub fn moved(&self, r: &M3, t: V3) -> Self {
        Self {
            r: math::mat_mul(r, &self.r),
            t: math::add(math::mat_vec(r, self.t), t),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_looking_along_x_sees_left_and_right_the_right_way_round() {
        let k = Intrinsics::from_hfov(641, 361, std::f64::consts::FRAC_PI_2);
        assert!((k.fx - 320.5).abs() < 1e-9);
        let pose = Pose::look_at([0.0, 0.0, 2.0], [10.0, 0.0, 2.0]).unwrap();
        let px = |p| k.project(pose.to_camera(p)).unwrap();
        let ahead = px([10.0, 0.0, 2.0]);
        assert!((ahead[0] - 320.0).abs() < 1e-9 && (ahead[1] - 180.0).abs() < 1e-9);
        // World +y is to the left of a viewer facing +x, and up is a smaller row.
        // 10 m off axis at 10 m is 45 degrees: 320.5 pixels.
        assert!((px([10.0, 10.0, 2.0])[0] - (320.0 - 320.5)).abs() < 1e-9);
        assert!((px([10.0, 0.0, 3.0])[1] - (180.0 - 32.05)).abs() < 1e-9);
        assert_eq!(k.project(pose.to_camera([-1.0, 0.0, 2.0])), None);
    }

    #[test]
    fn unproject_undoes_project() {
        let k = Intrinsics::from_hfov(640, 360, 1.4);
        let pose = Pose::look_at([1.0, 2.0, 4.0], [7.0, 5.0, 0.5]).unwrap();
        let p = [6.0, 4.0, 1.2];
        let cam = pose.to_camera(p);
        let back = pose.to_world(k.unproject(k.project(cam).unwrap(), cam[2]));
        assert!(math::norm(math::sub(back, p)) < 1e-9);
        assert!(Pose::look_at([0.0; 3], [0.0, 0.0, -1.0]).is_none());
    }

    #[test]
    fn undistort_inverts_a_strong_wide_lens() {
        let k = Intrinsics::from_hfov(1920, 1080, 1.6);
        let lens = Distortion {
            k1: -0.28,
            k2: 0.07,
            p1: 0.0006,
            p2: -0.0004,
            k3: -0.006,
        };
        for px in [[960.0, 540.0], [200.0, 150.0], [1700.0, 900.0]] {
            let seen = k.distort_point(px, &lens);
            let back = k.undistort_point(seen, &lens);
            assert!((back[0] - px[0]).abs() < 1e-6 && (back[1] - px[1]).abs() < 1e-6);
        }
        // Barrel distortion pulls the corners in by many pixels here.
        assert!(k.distort_point([200.0, 150.0], &lens)[0] > 230.0);
    }
}
