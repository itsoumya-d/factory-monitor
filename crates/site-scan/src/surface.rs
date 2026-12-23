//! Smooths a depth image without rounding off machine edges.
//!
//! A flat surface seen by a pinhole camera has inverse depth that is exactly linear
//! in the pixel coordinates. So a small plane is fitted to the inverse depth around
//! each pixel, and pixels that belong to another surface are left out of the fit.
//!
//! That removes noise. Learned depth is also off by whole regions, and no averaging
//! removes that, but the floor is known to be flat and shows it.

use crate::camera::{Intrinsics, Pose};
use crate::depth::DepthView;
use crate::math::{self, median, quantile, solve};

/// Half-width of the fitting window, pixels.
const REACH: usize = 3;
/// Pixels further from the plane than this many sigmas are on another surface.
const SAME_SURFACE: f32 = 3.0;

/// Inverse depth, its slope per pixel and its relative error, at every pixel.
/// `inv` is 0 where nothing is known.
pub(crate) struct Surface {
    pub width: usize,
    pub height: usize,
    pub inv: Vec<f32>,
    pub du: Vec<f32>,
    pub dv: Vec<f32>,
    pub rel: Vec<f32>,
}

impl Surface {
    /// Whether two neighbouring pixels lie on one unbroken surface.
    /// `du`, `dv` lead from pixel `i` to pixel `j`.
    pub fn joined(&self, i: usize, j: usize, du: f32, dv: f32) -> bool {
        let (a, b) = (self.inv[i], self.inv[j]);
        if a <= 0.0 || b <= 0.0 {
            return false;
        }
        let slope = 0.5 * (du * (self.du[i] + self.du[j]) + dv * (self.dv[i] + self.dv[j]));
        (b - a - slope).abs() <= (0.003 + 2.5 * self.rel[i].hypot(self.rel[j])) * a.min(b)
    }
}

/// Terms of the correction surface: all products of two coordinates up to degree 4.
const BEND_TERMS: usize = 15;
/// Floor pixels needed to fit it.
const MIN_FLOOR_PIXELS: usize = 500;

fn bend_terms(x: f64, y: f64) -> [f64; BEND_TERMS] {
    let mut out = [0.0; BEND_TERMS];
    let powers = (0..5).flat_map(|n| (0..=n).map(move |k| (n - k, k)));
    for (t, (i, j)) in out.iter_mut().zip(powers) {
        *t = x.powi(i) * y.powi(j);
    }
    out
}

fn bend_at(fit: &[f64; BEND_TERMS], x: f64, y: f64) -> f64 {
    fit.iter().zip(bend_terms(x, y)).map(|(a, b)| a * b).sum()
}

impl Surface {
    /// Reads the view's slowly changing error off the floor (`z = 0`, seen from
    /// `pose`) and takes a smooth surface through it out of the whole picture.
    pub fn unbend(&mut self, k: &Intrinsics, pose: &Pose) {
        let (w, h) = (self.width as f64, self.height as f64);
        let width = self.width;
        let place = |i: usize| {
            let (u, v) = ((i % width) as f64, (i / width) as f64);
            (2.0 * u / w - 1.0, 2.0 * v / h - 1.0)
        };
        // Image place, and how much nearer than the floor the pixel is (log).
        let mut near: Vec<(f64, f64, f64)> = Vec::new();
        for i in (0..self.inv.len())
            .step_by(7)
            .filter(|&i| self.inv[i] > 0.0)
        {
            let px = [(i % width) as f64, (i / width) as f64];
            let ray = math::mat_vec(&pose.r, k.unproject(px, 1.0));
            if ray[2] < -0.1 * math::norm(ray) {
                let off = (-pose.t[2] / ray[2] * f64::from(self.inv[i])).ln();
                if off.abs() < 0.12 {
                    let (x, y) = place(i);
                    near.push((x, y, off));
                }
            }
        }
        let mut fit = [0.0; BEND_TERMS];
        let mut used = Vec::new();
        for cut in [0.1, 0.07, 0.05, 0.035, 0.025, 0.02, 0.02] {
            // Things on the floor are nearer than it and nothing is farther, so the
            // near side is cut tighter.
            used = near
                .iter()
                .filter(|(x, y, off)| (-cut..0.6 * cut).contains(&(off - bend_at(&fit, *x, *y))))
                .copied()
                .collect();
            if used.len() < MIN_FLOOR_PIXELS {
                return;
            }
            let (mut a, mut b) = ([[0.0; BEND_TERMS]; BEND_TERMS], [0.0; BEND_TERMS]);
            for (x, y, off) in &used {
                let t = bend_terms(*x, *y);
                for ((row, sum), ti) in a.iter_mut().zip(b.iter_mut()).zip(t) {
                    *sum += ti * off;
                    for (cell, tj) in row.iter_mut().zip(t) {
                        *cell += ti * tj;
                    }
                }
            }
            for (i, row) in a.iter_mut().enumerate().skip(1) {
                row[i] += 1e-3 * used.len() as f64;
            }
            match solve(a, b) {
                Some(next) => fit = next,
                None => return,
            }
        }
        // Beyond the seen floor the surface would run wild, so hold its edge value.
        let range = |f: fn(&(f64, f64, f64)) -> f64| {
            let mut v: Vec<f64> = used.iter().map(f).collect();
            Some((quantile(&mut v, 0.01)?, quantile(&mut v, 0.99)?))
        };
        let (Some((x0, x1)), Some((y0, y1))) = (range(|p| p.0), range(|p| p.1)) else {
            return;
        };
        for i in 0..self.inv.len() {
            let (x, y) = place(i);
            let f = (-bend_at(&fit, x.clamp(x0, x1), y.clamp(y0, y1))).exp() as f32;
            self.inv[i] *= f;
            self.du[i] *= f;
            self.dv[i] *= f;
        }
    }
}

/// Relative noise of single pixels. On flat surfaces the second difference of the
/// inverse depth is zero, so whatever is left there is noise.
fn pixel_noise(inv: &[f32], width: usize) -> f32 {
    let mut left: Vec<f64> = inv
        .chunks_exact(width)
        .step_by(2)
        .flat_map(|row| row.windows(3).step_by(3))
        .filter(|w| w.iter().all(|x| *x > 0.0))
        .map(|w| f64::from(((w[0] - 2.0 * w[1] + w[2]) / w[1]).abs()))
        .collect();
    let mad = median(&mut left).unwrap_or(0.0);
    (1.4826 * mad / 6.0_f64.sqrt()).clamp(0.001, 0.05) as f32
}

/// Fits the local planes for a whole view.
pub(crate) fn fit(view: &DepthView) -> Surface {
    let (w, h) = (view.intrinsics.width, view.intrinsics.height);
    let raw: Vec<f32> = view
        .depth_m
        .iter()
        .map(|d| {
            if *d > 0.0 && d.is_finite() {
                1.0 / d
            } else {
                0.0
            }
        })
        .collect();
    let sigma = pixel_noise(&raw, w);
    let mut out = Surface {
        width: w,
        height: h,
        inv: vec![0.0; w * h],
        du: vec![0.0; w * h],
        dv: vec![0.0; w * h],
        rel: vec![0.0; w * h],
    };
    for v in 1..h.saturating_sub(1) {
        for u in 1..w.saturating_sub(1) {
            if let Some([c, du, dv, rel]) = fit_pixel(&raw, w, h, u, v, sigma) {
                let i = v * w + u;
                (out.inv[i], out.du[i], out.dv[i], out.rel[i]) = (c, du, dv, rel);
            }
        }
    }
    out
}

fn fit_pixel(raw: &[f32], w: usize, h: usize, u: usize, v: usize, sigma: f32) -> Option<[f32; 4]> {
    // Start from the middle value of the 3x3 around the pixel, which ignores holes
    // and single wild pixels.
    let mut near = [0.0_f32; 9];
    let mut n = 0;
    for row in v - 1..=v + 1 {
        for &x in &raw[row * w + u - 1..=row * w + u + 1] {
            if x > 0.0 {
                near[n] = x;
                n += 1;
            }
        }
    }
    if n < 4 {
        return None;
    }
    let near = &mut near[..n];
    near.sort_unstable_by(f32::total_cmp);
    let start = near[n / 2];

    let rows = v.saturating_sub(REACH)..(v + REACH + 1).min(h);
    let cols = u.saturating_sub(REACH)..(u + REACH + 1).min(w);
    let mut plane = [0.0_f32; 3];
    let mut limit = (5.0 * sigma).max(0.03);
    let mut spread = 0.0;
    for pass in 0..3 {
        let (mut a, mut b, mut count) = ([[0.0_f64; 3]; 3], [0.0_f64; 3], 0u32);
        for row in rows.clone() {
            let y = row as f32 - v as f32;
            for (col, &value) in cols
                .clone()
                .zip(&raw[row * w + cols.start..row * w + cols.end])
            {
                if value <= 0.0 {
                    continue;
                }
                let x = col as f32 - u as f32;
                let rel = value / start - 1.0;
                if (rel - plane[0] - plane[1] * x - plane[2] * y).abs() > limit {
                    continue;
                }
                let (x, y, rel) = (f64::from(x), f64::from(y), f64::from(rel));
                count += 1;
                a[0][1] += x;
                a[0][2] += y;
                a[1][1] += x * x;
                a[1][2] += x * y;
                a[2][2] += y * y;
                b[0] += rel;
                b[1] += x * rel;
                b[2] += y * rel;
            }
        }
        if count < 12 {
            return None;
        }
        a[0][0] = f64::from(count);
        a[1][0] = a[0][1];
        a[2][0] = a[0][2];
        a[2][1] = a[1][2];
        plane = solve(a, b)?.map(|x| x as f32);
        limit = SAME_SURFACE * sigma;
        if pass == 2 {
            // Error of the fitted value at the pixel itself.
            spread = solve(a, [1.0, 0.0, 0.0])?[0].max(0.0).sqrt() as f32;
        }
    }
    let inv = start * (1.0 + plane[0]);
    (inv > 0.0).then_some([inv, start * plane[1], start * plane[2], sigma * spread])
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::camera::{Intrinsics, Pose};
    use crate::math::Rng;
    use crate::types::Provenance;

    fn view(depth: impl Fn(f64, f64) -> f64, noise: f64) -> DepthView {
        let k = Intrinsics::from_hfov(80, 60, 1.2);
        let mut rng = Rng::new(3);
        DepthView {
            camera_id: "t".into(),
            intrinsics: k,
            pose: Pose::look_at([0.0; 3], [1.0, 0.0, 0.0]).unwrap(),
            depth_m: (0..80 * 60)
                .map(|i| {
                    let d = depth(f64::from(i % 80), f64::from(i / 80));
                    (d * (1.0 + noise * rng.normal())) as f32
                })
                .collect(),
            provenance: Provenance::Imported { source: "t".into() },
        }
    }

    #[test]
    fn noise_on_a_slanted_wall_drops_about_sevenfold() {
        // 1 / depth = 0.1 + 0.001 u - 0.0005 v is a flat wall.
        let truth = |u: f64, v: f64| 1.0 / (0.1 + 0.001 * u - 0.0005 * v);
        let s = fit(&view(truth, 0.015));
        let mut sum = 0.0;
        for v in 5..55 {
            for u in 5..75 {
                let i = v * 80 + u;
                sum += (truth(u as f64, v as f64) * f64::from(s.inv[i]) - 1.0).powi(2);
                assert!((s.rel[i] - 0.015 / 7.0).abs() < 0.0015);
            }
        }
        let rms = (sum / 3500.0).sqrt();
        assert!(rms < 0.015 / 5.5, "{rms}");
    }

    #[test]
    fn an_edge_stays_sharp() {
        let truth = |u: f64, _: f64| if u < 40.0 { 5.0 } else { 7.0 };
        let s = fit(&view(truth, 0.015));
        for v in 5..55 {
            let row = v * 80;
            assert!((1.0 / s.inv[row + 39] - 5.0).abs() < 0.1);
            assert!((1.0 / s.inv[row + 40] - 7.0).abs() < 0.15);
            assert!(!s.joined(row + 39, row + 40, 1.0, 0.0));
            assert!(s.joined(row + 20, row + 21, 1.0, 0.0));
        }
    }

    #[test]
    fn a_bent_floor_is_made_flat_and_a_step_on_it_is_kept() {
        let k = Intrinsics::from_hfov(320, 180, 1.4);
        let pose = Pose::look_at([0.0, 0.0, 5.0], [6.0, 0.0, 0.0]).unwrap();
        // Floor, with a 0.4 m high platform in the middle of the view.
        let truth = |i: usize| {
            let px = [(i % 320) as f64, (i / 320) as f64];
            let ray = math::mat_vec(&pose.r, k.unproject(px, 1.0));
            let step = (120..200).contains(&(i % 320)) && (90..130).contains(&(i / 320));
            let z = if step { 0.4 } else { 0.0 };
            (z - pose.t[2]) / ray[2]
        };
        let bend = |i: usize| {
            let (x, y) = ((i % 320) as f64 / 320.0, (i / 320) as f64 / 180.0);
            1.0 + 0.03 * (3.0 * x + 2.0 * y).sin()
        };
        let n = 320 * 180;
        let mut s = Surface {
            width: 320,
            height: 180,
            inv: (0..n)
                .map(|i| match truth(i) {
                    d if d > 0.0 && d < 40.0 => (1.0 / (d * bend(i))) as f32,
                    _ => 0.0,
                })
                .collect(),
            du: vec![0.0; n],
            dv: vec![0.0; n],
            rel: vec![0.001; n],
        };
        s.unbend(&k, &pose);
        for i in (0..n).filter(|&i| s.inv[i] > 0.0) {
            let off = 1.0 / (f64::from(s.inv[i]) * truth(i)) - 1.0;
            // Up to 3 % before. A platform is 8 % nearer than the floor.
            assert!(off.abs() < 0.006, "pixel {i}: {off}");
        }
    }

    #[test]
    fn no_data_stays_no_data() {
        let s = fit(&view(|u, _| if u < 30.0 { 5.0 } else { f64::NAN }, 0.0));
        assert!(s.inv[30 * 80 + 20] > 0.0);
        assert_eq!(s.inv[30 * 80 + 40], 0.0);
    }
}
