//! From depth images to a floor map: walls, things that stand on the floor, doors,
//! ceiling and the passages between them.
//!
//! Floor that no camera saw stays [`Cell::Unknown`]. It is never filled in.

use std::collections::HashMap;

use crate::camera::{Intrinsics, Pose};
use crate::depth::DepthView;
use crate::footprint::{MIN_CELLS, Spot, fit_footprint};
use crate::layout::find_gaps;
use crate::math::{self, M3, Rng, V3, median, quantile, weighted_median};
use crate::surface::{self, Surface};
use crate::types::{Cell, Door, FloorGrid, Layout, Provenance, Rect, Station, StationKind};

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ScanOptions {
    /// Name of the site, copied into the layout.
    pub site: String,
    /// Side of a floor cell, metres.
    pub cell_m: f64,
    /// Anything lower than this is taken for floor. A flat pallet or a fork on the
    /// ground is below it and will not show.
    pub min_height_m: f64,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            site: "site".into(),
            cell_m: 0.05,
            min_height_m: 0.15,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ScanError {
    NoViews,
    /// This camera's depth image does not match its size.
    WrongSize {
        camera_id: String,
    },
    /// Real and simulated views, or views from different sources, in one scan.
    MixedSources,
    /// No flat floor below the cameras.
    NoFloor,
    /// The mapped area is empty or far too large to be one hall.
    BadExtent {
        size_m: [f64; 2],
    },
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoViews => write!(f, "There are no camera views to work from."),
            Self::WrongSize { camera_id } => {
                write!(
                    f,
                    "The depth image of camera {camera_id} has the wrong size."
                )
            }
            Self::MixedSources => {
                write!(f, "All views in one scan must come from the same source.")
            }
            Self::NoFloor => write!(f, "No floor was found below the cameras."),
            Self::BadExtent { size_m } => write!(
                f,
                "The mapped area is {:.1} by {:.1} metres, which can't be one hall.",
                size_m[0], size_m[1]
            ),
        }
    }
}

impl std::error::Error for ScanError {}

/// Points with a larger expected error along the ray are not used.
const MAX_POINT_SIGMA_M: f64 = 0.12;
/// Strip along a wall in which the wall itself can't be told from things on it.
const WALL_STRIP_M: f64 = 0.15;
/// Anything flat against a wall and thinner than this counts as part of the wall.
const WALL_LAYER_M: f64 = 0.35;
/// Evidence for something standing must be this many times the evidence for bare
/// floor. Below 1, because floor can also be seen under a table.
const STANDS_OVER_FLOOR: f32 = 0.5;
/// Where blur is likely, it must be this many times as much.
const CLEARLY: f32 = 4.0;
/// Patches below this size are looked at twice before they are called a thing.
const SMALL_M2: f64 = 0.25;
/// Points used per station. More only cost time.
const MAX_SPOTS: usize = 40_000;
/// Largest mapped side, metres.
const MAX_SIDE_M: f64 = 400.0;
/// Unknown cells added where no wall was found, so that nothing measures up to it.
const OPEN_EDGE_CELLS: usize = 4;

/// The smoothed views with poses that are straightened step by step.
struct Rig {
    surfaces: Vec<Surface>,
    views: Vec<(Intrinsics, Pose)>,
}

/// One seen point.
#[derive(Clone, Copy)]
struct Seen {
    p: [f32; 3],
    /// Expected error along the ray, metres.
    sigma: f32,
    /// The camera looked upwards at it.
    from_below: bool,
}

impl Seen {
    fn at(&self, axis: usize) -> f64 {
        f64::from(self.p[axis])
    }

    fn weight(&self) -> f64 {
        1.0 / f64::from(self.sigma * self.sigma)
    }
}

/// Browsers give this code one thread only.
#[cfg(target_family = "wasm")]
fn fit_all(views: &[DepthView]) -> Vec<Surface> {
    views.iter().map(surface::fit).collect()
}

#[cfg(not(target_family = "wasm"))]
fn fit_all(views: &[DepthView]) -> Vec<Surface> {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let share = views.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = views
            .chunks(share)
            .map(|part| scope.spawn(|| part.iter().map(surface::fit).collect::<Vec<_>>()))
            .collect();
        jobs.into_iter()
            .flat_map(|job| match job.join() {
                Ok(done) => done,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    })
}

impl Rig {
    fn new(views: &[DepthView]) -> Self {
        let surfaces = fit_all(views);
        let mut rig = Self {
            surfaces,
            views: views.iter().map(|v| (v.intrinsics, v.pose)).collect(),
        };
        // Site coordinates can be huge. Work close to zero.
        if let Some((_, pose)) = rig.views.first() {
            let t = pose.t;
            rig.turn_and_move(&turn_z(0.0), [-t[0], -t[1], 0.0]);
        }
        rig
    }

    fn turn_and_move(&mut self, r: &M3, t: V3) {
        for (_, pose) in &mut self.views {
            *pose = pose.moved(r, t);
        }
    }

    /// World point behind a pixel; `None` where nothing usable was seen.
    fn point(&self, view: usize, i: usize) -> Option<Seen> {
        let s = &self.surfaces[view];
        if s.inv[i] <= 0.0 {
            return None;
        }
        let (k, pose) = &self.views[view];
        let px = [(i % s.width) as f64, (i / s.width) as f64];
        let ray = math::mat_vec(&pose.r, k.unproject(px, 1.0 / f64::from(s.inv[i])));
        let sigma = f64::from(s.rel[i]) * math::norm(ray);
        (sigma < MAX_POINT_SIGMA_M).then(|| Seen {
            p: math::add(pose.t, ray).map(|x| x as f32),
            sigma: sigma.max(1e-3) as f32,
            from_below: ray[2] > 0.0,
        })
    }

    /// Every `stride`-th point of all views.
    fn points(&self, stride: usize) -> Vec<Seen> {
        (0..self.views.len())
            .flat_map(|v| {
                // Starting each view elsewhere keeps the samples off one image column.
                (v % stride..self.surfaces[v].inv.len())
                    .step_by(stride)
                    .filter_map(move |i| self.point(v, i))
            })
            .collect()
    }

    /// All points of one view, row by row.
    fn view_points(&self, view: usize) -> Vec<Option<Seen>> {
        (0..self.surfaces[view].inv.len())
            .map(|i| self.point(view, i))
            .collect()
    }
}

/// Builds the floor map from depth images whose poses are known up to a common
/// scale, and roughly upright (within 15 degrees). The hall must be rectangular.
///
/// The result starts at the low corner of the hall with the walls along `x` and
/// `y`. Stations come out unnamed, and only doors that stood open are found.
pub fn reconstruct(views: &[DepthView], options: &ScanOptions) -> Result<Layout, ScanError> {
    let first = views.first().ok_or(ScanError::NoViews)?;
    for v in views {
        if v.depth_m.len() != v.intrinsics.width * v.intrinsics.height {
            return Err(ScanError::WrongSize {
                camera_id: v.camera_id.clone(),
            });
        }
        if v.provenance != first.provenance {
            return Err(ScanError::MixedSources);
        }
    }
    let mut rig = Rig::new(views);
    level_floor(&mut rig)?;
    for (s, (k, pose)) in rig.surfaces.iter_mut().zip(&rig.views) {
        s.unbend(k, pose);
    }
    level_floor(&mut rig)?;
    let bounds = square_to_walls(&mut rig, options)?;
    let sample = rig.points(3);
    let ceiling_m = ceiling(&sample, &bounds.rect);
    let map = Map::new(&rig, &bounds, ceiling_m, options);
    Ok(map.into_layout(&rig, &bounds, options, first.provenance.clone(), ceiling_m))
}

/// Finds the floor plane and turns the world so that it is `z = 0`.
fn level_floor(rig: &mut Rig) -> Result<(), ScanError> {
    let pixels: usize = rig.surfaces.iter().map(|s| s.inv.len()).sum();
    let pts: Vec<V3> = rig
        .points((pixels / 20_000).max(1))
        .iter()
        .map(|s| s.p.map(f64::from))
        .collect();
    if pts.len() < 100 {
        return Err(ScanError::NoFloor);
    }
    const NEAR: f64 = 0.05;
    const BELOW: f64 = 0.25;
    let eyes: Vec<V3> = rig.views.iter().map(|(_, p)| p.t).collect();
    let mut rng = Rng::new(0x51_7e);
    let mut best = (0.0_f64, [0.0, 0.0, 1.0], 0.0);
    for _ in 0..400 {
        let [a, b, c] = std::array::from_fn(|_| pts[rng.below(pts.len())]);
        let Some(mut n) = math::unit(math::cross(math::sub(b, a), math::sub(c, a))) else {
            continue;
        };
        if n[2] < 0.0 {
            n = math::scale(n, -1.0);
        }
        let d = math::dot(n, a);
        // Upright within 15 degrees, and every camera hangs above it.
        if n[2] < 0.966 || eyes.iter().any(|e| math::dot(n, *e) - d < 0.5) {
            continue;
        }
        // The floor has nothing under it. A table top or a roof does.
        let score: f64 = pts
            .iter()
            .step_by(4)
            .map(|p| match math::dot(n, *p) - d {
                h if h.abs() < NEAR => 1.0,
                h if h < -BELOW => -3.0,
                _ => 0.0,
            })
            .sum();
        if score > best.0 {
            best = (score, n, d);
        }
    }
    let (score, mut n, mut d) = best;
    if score < 0.05 * (pts.len() / 4) as f64 {
        return Err(ScanError::NoFloor);
    }
    for _ in 0..5 {
        let on: Vec<V3> = pts
            .iter()
            .filter(|p| (math::dot(n, **p) - d).abs() < NEAR)
            .copied()
            .collect();
        let mean = math::scale(
            on.iter().fold([0.0; 3], |m, p| math::add(m, *p)),
            1.0 / on.len() as f64,
        );
        let mut cov = [[0.0; 3]; 3];
        for p in &on {
            let q = math::sub(*p, mean);
            for (row, x) in cov.iter_mut().zip(q) {
                for (c, y) in row.iter_mut().zip(q) {
                    *c += x * y;
                }
            }
        }
        let (_, axes) = math::symmetric_eigen(cov);
        n = math::scale(axes[0], axes[0][2].signum());
        d = math::dot(n, mean);
    }
    // Shortest turn that brings `n` to straight up.
    let k = 1.0 / (1.0 + n[2]);
    let r = [
        [1.0 - k * n[0] * n[0], -k * n[0] * n[1], -n[0]],
        [-k * n[0] * n[1], 1.0 - k * n[1] * n[1], -n[1]],
        n,
    ];
    rig.turn_and_move(&r, [0.0, 0.0, -d]);
    Ok(())
}

/// The mapped rectangle and which of its sides are real walls.
struct Bounds {
    rect: Rect,
    /// west, east, south, north
    wall: [bool; 4],
}

impl Bounds {
    /// Distance to the nearest wall that was found.
    fn to_wall(&self, p: [f64; 2]) -> f64 {
        let (lo, hi) = (self.rect.min, self.rect.max);
        [p[0] - lo[0], hi[0] - p[0], p[1] - lo[1], hi[1] - p[1]]
            .into_iter()
            .zip(self.wall)
            .filter_map(|(d, wall)| wall.then_some(d))
            .fold(f64::INFINITY, f64::min)
    }
}

fn turn_z(angle: f64) -> M3 {
    let (s, c) = angle.sin_cos();
    [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
}

/// Turns the world until the walls run along the axes and moves the low corner to
/// the origin.
fn square_to_walls(rig: &mut Rig, options: &ScanOptions) -> Result<Bounds, ScanError> {
    let pixels: usize = rig.surfaces.iter().map(|s| s.inv.len()).sum();
    let stride = (pixels / 200_000).max(1);
    let yaw = main_direction(&upright(&rig.points(stride)));
    rig.turn_and_move(&turn_z(-yaw), [0.0; 3]);
    let mut sides = [None; 4];
    // The first pass finds the walls well enough to read off the last bit of turn.
    for pass in 0..3 {
        let pts = rig.points(stride);
        let found = [(0, -1.0), (0, 1.0), (1, -1.0), (1, 1.0)]
            .map(|(axis, sign)| wall(&pts, axis, sign).filter(|w| rig.is_closed(w, axis, sign)));
        sides = found.each_ref().map(|w| w.as_ref().map(|w| w.at));
        if pass < 2 {
            let (num, den) = found
                .iter()
                .flatten()
                .fold((0.0, 0.0), |m, w| (m.0 + w.turn * w.sure, m.1 + w.sure));
            if den > 0.0 {
                rig.turn_and_move(&turn_z(-num / den), [0.0; 3]);
            }
        }
    }
    // Where there is no wall, the map ends where the seen floor ends.
    let floor: Vec<Seen> = rig
        .points(stride)
        .into_iter()
        .filter(|s| s.at(2).abs() < 0.5 * options.min_height_m)
        .collect();
    let pad = OPEN_EDGE_CELLS as f64 * options.cell_m;
    let edge = |i: usize| {
        sides[i].or_else(|| {
            let mut along: Vec<f64> = floor.iter().map(|s| s.at(i / 2)).collect();
            Some(if i % 2 == 0 {
                quantile(&mut along, 0.005)? - pad
            } else {
                quantile(&mut along, 0.995)? + pad
            })
        })
    };
    let [Some(x0), Some(x1), Some(y0), Some(y1)] = [edge(0), edge(1), edge(2), edge(3)] else {
        return Err(ScanError::NoFloor);
    };
    let size = [x1 - x0, y1 - y0];
    if size.iter().any(|s| !(1.0..=MAX_SIDE_M).contains(s)) {
        return Err(ScanError::BadExtent { size_m: size });
    }
    rig.turn_and_move(&turn_z(0.0), [-x0, -y0, 0.0]);
    Ok(Bounds {
        rect: Rect {
            min: [0.0; 2],
            max: size,
        },
        wall: sides.map(|s| s.is_some()),
    })
}

/// Keeps points on upright surfaces: small floor patches whose points span a good
/// height.
fn upright(pts: &[Seen]) -> Vec<Seen> {
    const PATCH_M: f64 = 0.1;
    let patch = |s: &Seen| {
        (
            (s.at(0) / PATCH_M).floor() as i32,
            (s.at(1) / PATCH_M).floor() as i32,
        )
    };
    let mut span: HashMap<(i32, i32), (f32, f32)> = HashMap::new();
    for s in pts {
        let e = span.entry(patch(s)).or_insert((s.p[2], s.p[2]));
        *e = (e.0.min(s.p[2]), e.1.max(s.p[2]));
    }
    pts.iter()
        .filter(|s| span.get(&patch(s)).is_some_and(|(lo, hi)| hi - lo > 0.5))
        .copied()
        .collect()
}

/// Direction most walls and machines follow, within +-45 degrees. Looking along
/// it, their points pile up in a few thin lines.
fn main_direction(pts: &[Seen]) -> f64 {
    const BIN_M: f64 = 0.05;
    let step = pts.len().div_ceil(20_000).max(1);
    let pts: Vec<[f64; 2]> = pts
        .iter()
        .step_by(step)
        .map(|s| [s.at(0), s.at(1)])
        .collect();
    let far = pts.iter().map(|p| p[0].hypot(p[1])).fold(1.0, f64::max);
    let bins = (2.0 * far / BIN_M) as usize + 2;
    let pile = |angle: f64| {
        let (s, c) = angle.sin_cos();
        let mut count = vec![0u32; 2 * bins];
        for p in &pts {
            let x = (p[0] * c + p[1] * s + far) / BIN_M;
            let y = (p[1] * c - p[0] * s + far) / BIN_M;
            count[x as usize] += 1;
            count[bins + y as usize] += 1;
        }
        count
            .iter()
            .map(|&n| f64::from(n) * f64::from(n))
            .sum::<f64>()
    };
    let mut best = 0.0;
    for (range, step) in [(45.0_f64, 1.0_f64), (1.0, 0.1), (0.1, 0.02)] {
        let n = (range / step).round() as i32;
        let around = best;
        let mut top = f64::NEG_INFINITY;
        // From the middle outwards, so a tie keeps the smaller turn.
        for i in (0..=n).flat_map(|i| [i, -i]).filter(|i| *i > -n) {
            let angle = around + (f64::from(i) * step).to_radians();
            let score = pile(angle);
            if score > top {
                (top, best) = (score, angle);
            }
        }
    }
    best
}

struct Wall {
    /// Position on its axis.
    at: f64,
    /// Stretch along which it was looked for.
    span: [f64; 2],
    /// Turn still left in it, radians, and how well it is known.
    turn: f64,
    sure: f64,
}

/// Outermost upright plane on one side of the hall that spans a good part of it.
/// `sign` is -1 for the low side of the axis and 1 for the high side.
fn wall(pts: &[Seen], axis: usize, sign: f64) -> Option<Wall> {
    const BIN_M: f64 = 0.05;
    const ALONG_M: f64 = 0.25;
    /// A row of racks covers less of the hall than this.
    const COVER: f64 = 0.35;
    let out = |s: &Seen| sign * s.at(axis);
    let along = |s: &Seen| s.at(1 - axis);
    // Above head height machines hide less of the wall.
    let high: Vec<&Seen> = pts.iter().filter(|s| s.p[2] > 1.5).collect();
    let mut spread: Vec<f64> = high.iter().map(|s| along(s)).collect();
    let lo = quantile(&mut spread, 0.01)?;
    let hi = quantile(&mut spread, 0.99)?;
    let edge = high
        .iter()
        .map(|s| out(s))
        .fold(f64::NEG_INFINITY, f64::max);
    let cells = ((hi - lo) / ALONG_M).ceil().max(1.0) as usize;
    let depth_bins = (MAX_SIDE_M / BIN_M) as usize;
    let mut seen: Vec<Vec<bool>> = Vec::new();
    for s in &high {
        let bin = ((edge - out(s)) / BIN_M) as usize;
        let cell = ((along(s) - lo) / ALONG_M).floor();
        if bin < depth_bins && cell >= 0.0 && (cell as usize) < cells {
            if seen.len() <= bin {
                seen.resize(bin + 1, Vec::new());
            }
            seen[bin].resize(cells, false);
            seen[bin][cell as usize] = true;
        }
    }
    let covers = |b: usize| {
        let near = &seen[b.saturating_sub(1)..(b + 2).min(seen.len())];
        let covered = (0..cells)
            .filter(|&c| near.iter().any(|row| row.get(c).copied().unwrap_or(false)))
            .count();
        covered as f64 >= COVER * cells as f64
    };
    let first = (0..seen.len()).find(|&b| covers(b))?;
    // Views that disagree a little show the wall in several layers. Take the layer
    // with the most evidence within a metre of the outermost one.
    let layers = first..(first + (1.0 / BIN_M) as usize).min(seen.len());
    let mut evidence = vec![0.0_f64; layers.end + 2];
    for s in &high {
        if let Some(sum) = evidence.get_mut(((edge - out(s)) / BIN_M) as usize) {
            *sum += s.weight();
        }
    }
    let around = |b: usize| -> f64 { evidence[b.saturating_sub(1)..b + 2].iter().sum() };
    let bin = layers
        .filter(|&b| covers(b))
        .max_by(|&a, &b| around(a).total_cmp(&around(b)))?;
    let mut at = edge - (bin as f64 + 0.5) * BIN_M;
    for reach in [0.2, 0.15, 0.1, 0.1] {
        let mut close: Vec<(f64, f64)> = high
            .iter()
            .filter(|s| (out(s) - at).abs() < reach)
            .map(|s| (out(s), s.weight()))
            .collect();
        at = weighted_median(&mut close)?;
    }
    let (mut w, mut wa, mut wo, mut waa, mut wao) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for s in high.iter().filter(|s| (out(s) - at).abs() < 0.1) {
        let (g, a, o) = (s.weight(), along(s), out(s) * sign);
        w += g;
        wa += g * a;
        wo += g * o;
        waa += g * a * a;
        wao += g * a * o;
    }
    let sure = waa - wa * wa / w;
    let slope = (wao - wa * wo / w) / sure;
    Some(Wall {
        at: sign * at,
        span: [lo, hi],
        turn: if axis == 0 { -slope } else { slope },
        sure: if sure.is_finite() && slope.is_finite() {
            sure
        } else {
            0.0
        },
    })
}

/// Lowest substantial surface seen from below: the roof, or a beam or duct under it.
fn ceiling(pts: &[Seen], hall: &Rect) -> Option<f64> {
    const PATCH_M: f64 = 0.25;
    const NEED_M2: f64 = 1.0;
    let mut patches: HashMap<(i32, i32), Vec<f64>> = HashMap::new();
    for s in pts.iter().filter(|s| s.from_below) {
        let inside = (0..2).all(|a| s.at(a) > hall.min[a] + 0.3 && s.at(a) < hall.max[a] - 0.3);
        if inside {
            let key = ((s.at(0) / PATCH_M) as i32, (s.at(1) / PATCH_M) as i32);
            patches.entry(key).or_default().push(s.at(2));
        }
    }
    let mut levels: Vec<f64> = patches
        .into_values()
        .filter_map(|mut z| {
            if z.len() < 3 {
                return None;
            }
            let spread = quantile(&mut z, 0.9)? - quantile(&mut z, 0.1)?;
            // A tall machine side fills a patch from bottom to top. A roof does not.
            (spread < 0.12).then(|| median(&mut z))?
        })
        .collect();
    levels.sort_by(f64::total_cmp);
    let need = (NEED_M2 / (PATCH_M * PATCH_M)) as usize;
    let start = (0..levels.len()).find(|&i| {
        levels
            .get(i + need)
            .is_some_and(|top| top - levels[i] < 0.12)
    })?;
    let low = levels[start];
    let mut level: Vec<f64> = levels[start..]
        .iter()
        .copied()
        .take_while(|z| z - low < 0.15)
        .collect();
    median(&mut level)
}

/// What a patch of solid cells is taken for.
#[derive(Clone, Copy, PartialEq)]
enum Patch {
    /// A thing with an outline and a height.
    Station,
    /// A few single cells: noise unless the evidence is clear.
    Speck,
    /// Too small and too faint to call a thing, or a bump on a wall. It is not
    /// listed, but its floor is not called free either.
    Doubtful,
}

/// What the cameras say about each floor cell.
struct Map {
    grid: FloorGrid,
    /// Evidence for bare floor and for something standing, in pixels weighted by
    /// their precision. A far, blurred view can't outvote a near one.
    floor: Vec<f32>,
    solid: Vec<f32>,
    /// Points above this belong to the roof and what hangs from it.
    under_m: f64,
}

impl Map {
    fn new(rig: &Rig, bounds: &Bounds, ceiling_m: Option<f64>, options: &ScanOptions) -> Self {
        let size = bounds.rect.size();
        let nx = (size[0] / options.cell_m).round().max(1.0) as usize;
        let ny = (size[1] / options.cell_m).round().max(1.0) as usize;
        let mut map = Self {
            grid: FloorGrid {
                cell_m: options.cell_m,
                origin: [0.0; 2],
                nx,
                ny,
                cells: vec![Cell::Unknown; nx * ny],
                top_m: vec![0.0; nx * ny],
            },
            floor: vec![0.0; nx * ny],
            solid: vec![0.0; nx * ny],
            under_m: ceiling_m.map_or(f64::INFINITY, |h| h - 0.1),
        };
        for view in 0..rig.views.len() {
            map.add_view(rig, view, bounds, options.min_height_m);
        }
        map
    }

    /// Lays the seen surfaces onto the grid. Neighbouring pixels on one surface are
    /// joined, so far floor has no gaps between pixels, but nothing is spanned
    /// across an edge where the view jumps to something behind.
    fn add_view(&mut self, rig: &Rig, view: usize, bounds: &Bounds, min_height: f64) {
        let s = &rig.surfaces[view];
        let pts = rig.view_points(view);
        let half_cell = 0.5 * self.grid.cell_m as f32;
        let floor_top = 0.5 * min_height as f32;
        for v in 0..s.height - 1 {
            for u in 0..s.width - 1 {
                let i = v * s.width + u;
                let (j, k, l) = (i + 1, i + s.width, i + s.width + 1);
                let (Some(a), Some(b), Some(c), Some(d)) = (pts[i], pts[j], pts[k], pts[l]) else {
                    continue;
                };
                if !(s.joined(i, j, 1.0, 0.0)
                    && s.joined(i, k, 0.0, 1.0)
                    && s.joined(j, l, 0.0, 1.0)
                    && s.joined(k, l, 1.0, 0.0))
                {
                    continue;
                }
                let gap = |p: Seen, q: Seen| (p.p[0] - q.p[0]).abs().max((p.p[1] - q.p[1]).abs());
                let steps = |len: f32| (len / half_cell).ceil().clamp(1.0, 60.0) as usize;
                let nu = steps(gap(a, b).max(gap(c, d)));
                let nv = steps(gap(a, c).max(gap(b, d)));
                let sigma = a.sigma.max(b.sigma).max(c.sigma).max(d.sigma);
                let weight = 1.0 / (sigma * sigma * (nu * nv) as f32);
                // Seen from far off, a wall spreads into the room. Points that may
                // just as well be the wall say nothing about what stands there.
                let at = [a.at(0), a.at(1)];
                let may_be_wall = bounds.to_wall(at) < 3.0 * f64::from(sigma);
                for iv in 0..nv {
                    let fv = (iv as f32 + 0.5) / nv as f32;
                    for iu in 0..nu {
                        let fu = (iu as f32 + 0.5) / nu as f32;
                        let p: [f32; 3] = std::array::from_fn(|x| {
                            let near = a.p[x] + (b.p[x] - a.p[x]) * fu;
                            let far = c.p[x] + (d.p[x] - c.p[x]) * fu;
                            near + (far - near) * fv
                        });
                        let Some(cell) = self.grid.index([f64::from(p[0]), f64::from(p[1])]) else {
                            continue;
                        };
                        if p[2].abs() < floor_top {
                            self.floor[cell] += weight;
                        } else if !may_be_wall
                            && p[2] >= min_height as f32
                            && f64::from(p[2]) < self.under_m
                        {
                            self.solid[cell] += weight;
                            self.grid.top_m[cell] = self.grid.top_m[cell].max(p[2]);
                        }
                    }
                }
            }
        }
    }

    /// Groups of touching solid cells away from the walls. Returns the group of
    /// every cell, 0 for none, and the number of groups.
    fn groups(&self, bounds: &Bounds) -> (Vec<u32>, usize) {
        let (nx, ny) = (self.grid.nx, self.grid.ny);
        let mut solid = vec![false; nx * ny];
        for iy in 0..ny {
            for ix in 0..nx {
                let on_wall = bounds.to_wall(self.grid.center(ix, iy)) < WALL_STRIP_M;
                solid[iy * nx + ix] = !on_wall
                    && self.solid[iy * nx + ix] > STANDS_OVER_FLOOR * self.floor[iy * nx + ix];
            }
        }
        self.shave_walls(&mut solid, bounds);
        let around = |i: usize, reach: usize| {
            let (x, y) = (i % nx, i / nx);
            (y.saturating_sub(reach)..(y + reach + 1).min(ny)).flat_map(move |yy| {
                (x.saturating_sub(reach)..(x + reach + 1).min(nx)).map(move |xx| yy * nx + xx)
            })
        };
        let mut group = vec![0u32; nx * ny];
        let mut count = 0;
        let mut open = Vec::new();
        for start in 0..nx * ny {
            if !solid[start] || group[start] != 0 {
                continue;
            }
            count += 1;
            group[start] = count;
            open.push(start);
            while let Some(i) = open.pop() {
                // Reach of two bridges a single missed cell.
                for j in around(i, 2) {
                    if solid[j] && group[j] == 0 {
                        group[j] = count;
                        open.push(j);
                    }
                }
            }
        }
        (group, count as usize)
    }

    /// A wall seen at a slant leaves a thin ragged layer that would tie together
    /// everything standing along it. Layers that end within [`WALL_LAYER_M`] of the
    /// wall are taken out of the outlines. They stay blocked on the map.
    fn shave_walls(&self, solid: &mut [bool], bounds: &Bounds) {
        let (nx, ny) = (self.grid.nx, self.grid.ny);
        let strip = (WALL_STRIP_M / self.grid.cell_m).round() as usize;
        let layer = (WALL_LAYER_M / self.grid.cell_m).round() as usize;
        for (side, _) in bounds.wall.iter().enumerate().filter(|(_, wall)| **wall) {
            let (deep, along) = if side < 2 { (nx, ny) } else { (ny, nx) };
            if deep <= layer {
                continue;
            }
            for a in 0..along {
                let cell = |d: usize| {
                    let d = if side % 2 == 0 { d } else { deep - 1 - d };
                    if side < 2 { a * nx + d } else { d * nx + a }
                };
                let end = (strip..=layer).find(|&d| !solid[cell(d)]);
                for d in strip..end.unwrap_or(strip) {
                    solid[cell(d)] = false;
                }
            }
        }
    }

    fn judge(&self, group: &[u32], count: usize, bounds: &Bounds) -> Vec<Patch> {
        // cells, evidence standing, evidence floor, farthest from a wall
        let mut sums = vec![(0_usize, 0.0_f32, 0.0_f32, 0.0_f64); count + 1];
        for (i, g) in group.iter().enumerate().filter(|(_, g)| **g != 0) {
            let s = &mut sums[*g as usize];
            let p = self.grid.center(i % self.grid.nx, i / self.grid.nx);
            s.0 += 1;
            s.1 += self.solid[i];
            s.2 += self.floor[i];
            s.3 = s.3.max(bounds.to_wall(p));
        }
        let small = (SMALL_M2 / (self.grid.cell_m * self.grid.cell_m)) as usize;
        sums.into_iter()
            .map(|(cells, solid, floor, off_wall)| {
                if cells < MIN_CELLS {
                    Patch::Speck
                } else if cells < small && (solid < CLEARLY * floor || off_wall < 0.5) {
                    Patch::Doubtful
                } else {
                    Patch::Station
                }
            })
            .collect()
    }

    fn into_layout(
        mut self,
        rig: &Rig,
        bounds: &Bounds,
        options: &ScanOptions,
        provenance: Provenance,
        ceiling_m: Option<f64>,
    ) -> Layout {
        let (group, count) = self.groups(bounds);
        let patches = self.judge(&group, count, bounds);
        let mut spots: Vec<Vec<Spot>> = vec![Vec::new(); count + 1];
        for view in 0..rig.views.len() {
            for s in rig.view_points(view).into_iter().flatten() {
                let z = s.at(2);
                if z < options.min_height_m || z >= self.under_m {
                    continue;
                }
                if let Some(i) = self.grid.index([s.at(0), s.at(1)])
                    && group[i] != 0
                {
                    spots[group[i] as usize].push(Spot {
                        xy: [s.at(0), s.at(1)],
                        z,
                        weight: s.weight(),
                    });
                }
            }
        }
        let mut cells: Vec<Vec<[f64; 2]>> = vec![Vec::new(); count + 1];
        for (i, g) in group.iter().enumerate().filter(|(_, g)| **g != 0) {
            cells[*g as usize].push(self.grid.center(i % self.grid.nx, i / self.grid.nx));
        }
        let walls = bounds.wall.map(|w| w.then_some(WALL_STRIP_M));
        let mut stations: Vec<Station> = cells
            .iter()
            .zip(&spots)
            .zip(&patches)
            .filter(|(_, patch)| **patch == Patch::Station)
            .filter_map(|((cells, spots), _)| {
                let step = spots.len().div_ceil(MAX_SPOTS);
                let spots: Vec<Spot> = spots.iter().step_by(step.max(1)).copied().collect();
                fit_footprint(cells, &spots, options.cell_m, &bounds.rect, walls)
            })
            .map(|(footprint, height_m)| Station {
                id: String::new(),
                label: String::new(),
                kind: StationKind::Unlabelled,
                footprint,
                height_m,
                work_height_m: None,
                stage: None,
            })
            .collect();
        stations.sort_by(|a, b| {
            let key = |s: &Station| s.footprint.center;
            key(a)[0]
                .total_cmp(&key(b)[0])
                .then(key(a)[1].total_cmp(&key(b)[1]))
        });
        for (i, s) in stations.iter_mut().enumerate() {
            s.id = format!("s{}", i + 1);
            s.label = format!("Unnamed object {}", i + 1);
        }
        self.settle(&stations, &group, &patches, bounds);
        let doors = doors(rig, bounds, options, ceiling_m);
        let gaps = find_gaps(&stations, &bounds.rect, &self.grid);
        Layout {
            site: options.site.clone(),
            provenance,
            bounds: bounds.rect,
            ceiling_m,
            stations,
            doors,
            gaps,
            grid: self.grid,
        }
    }

    /// Decides every cell. Inside a station's outline it is occupied; elsewhere the
    /// cameras decide, and where they saw nothing it stays unknown.
    fn settle(&mut self, stations: &[Station], group: &[u32], patches: &[Patch], bounds: &Bounds) {
        let cell = self.grid.cell_m;
        for i in 0..self.grid.cells.len() {
            let p = self.grid.center(i % self.grid.nx, i / self.grid.nx);
            let to_station = stations
                .iter()
                .map(|s| {
                    let (q, half) = (s.footprint.local(p), s.footprint.half);
                    (q[0].abs() - half[0]).max(q[1].abs() - half[1])
                })
                .fold(f64::INFINITY, f64::min);
            let patch = patches[group[i] as usize];
            let in_patch = |kind: Patch| group[i] != 0 && patch == kind;
            // Blur puts a rim of stray points round every machine and wall, and a few
            // single ones on the open floor. Next to an outline seen floor wins; a
            // little further out it takes clear evidence, as a thin post gives.
            let need = if to_station < 2.0 * cell {
                f32::MAX
            } else if in_patch(Patch::Speck)
                || in_patch(Patch::Doubtful)
                || to_station < 4.0 * cell
                || bounds.to_wall(p) < WALL_STRIP_M
            {
                CLEARLY
            } else {
                STANDS_OVER_FLOOR
            };
            let state = if self.solid[i] > need * self.floor[i] {
                Cell::Occupied
            } else if self.floor[i] > 0.0 && !in_patch(Patch::Doubtful) {
                Cell::Free
            } else {
                Cell::Unknown
            };
            self.grid.cells[i] = state;
            if state != Cell::Occupied {
                self.grid.top_m[i] = 0.0;
            }
        }
        for s in stations {
            self.grid.fill(&s.footprint, s.height_m);
        }
        // Where no wall was found the map ends in a strip that nobody vouches for.
        let (nx, ny) = (self.grid.nx, self.grid.ny);
        for (i, cell) in self.grid.cells.iter_mut().enumerate() {
            let (x, y) = (i % nx, i / nx);
            let to_edge = [x, nx - 1 - x, y, ny - 1 - y];
            let open = to_edge
                .iter()
                .zip(bounds.wall)
                .any(|(d, wall)| !wall && *d < OPEN_EDGE_CELLS);
            if open {
                *cell = Cell::Unknown;
                self.grid.top_m[i] = 0.0;
            }
        }
    }
}

/// Looks along each wall for openings: places where the cameras see on past it.
fn doors(rig: &Rig, bounds: &Bounds, options: &ScanOptions, ceiling_m: Option<f64>) -> Vec<Door> {
    const WIDTH_M: std::ops::RangeInclusive<f64> = 0.6..=6.0;
    let step = 0.5 * options.cell_m;
    let size = bounds.rect.size();
    let mut doors = Vec::new();
    let sides = [
        (0, 0.0, -1.0),
        (0, size[0], 1.0),
        (1, 0.0, -1.0),
        (1, size[1], 1.0),
    ];
    for ((axis, at, sign), _) in sides.iter().zip(bounds.wall).filter(|(_, wall)| *wall) {
        let point = |along: f64, z: f64| {
            let mut p = [along, along, z];
            p[*axis] = *at;
            p
        };
        // Views that see the wall at this place, and views that see past it.
        let votes = |along: f64, z: f64| {
            let (mut wall, mut open) = (0u32, 0u32);
            for view in 0..rig.views.len() {
                match rig.look_at_wall(view, point(along, z), *axis, *sign) {
                    Some(Look::Wall) => wall += 1,
                    Some(Look::Beyond) => open += 1,
                    None => {}
                }
            }
            (wall, open)
        };
        let columns = (size[1 - axis] / step) as usize;
        let open: Vec<bool> = (0..columns)
            .map(|c| {
                let along = (c as f64 + 0.5) * step;
                let (wall, open) = (2..=20)
                    .map(|z| votes(along, f64::from(z) * 0.1))
                    .fold((0, 0), |m, v| (m.0 + v.0, m.1 + v.1));
                open >= 3 && open > 2 * wall
            })
            .collect();
        let mut c = 0;
        while c < columns {
            if !open[c] {
                c += 1;
                continue;
            }
            // Up to three missed columns do not end an opening.
            let mut end = c;
            while let Some(next) = (end + 1..(end + 5).min(columns)).find(|&n| open[n]) {
                end = next;
            }
            let (from, to) = (c as f64 * step, (end + 1) as f64 * step);
            c = end + 1;
            if !WIDTH_M.contains(&(to - from)) {
                continue;
            }
            // The lintel: lowest height at which most of the opening is wall again.
            let top = ceiling_m.unwrap_or(6.0);
            let height_m = (30..)
                .map(|i| f64::from(i) * 0.05)
                .take_while(|z| *z < top)
                .find(|&z| {
                    let (wall, open) = (1..10)
                        .map(|i| votes(from + (to - from) * f64::from(i) / 10.0, z))
                        .fold((0, 0), |m, v| (m.0 + v.0, m.1 + v.1));
                    wall >= 3 && wall > open
                });
            let ends = [from, to].map(|a| {
                let p = point(a, 0.0);
                [p[0], p[1]]
            });
            doors.push(Door {
                id: format!("door_{}", doors.len() + 1),
                a: ends[0],
                b: ends[1],
                height_m,
                // Keep it clear until the owner says it is no way out.
                is_exit: true,
            });
        }
    }
    doors
}

/// What a view shows at a place on a wall plane.
enum Look {
    Wall,
    Beyond,
}

impl Rig {
    /// A row of machines can look like a wall, but the cameras see on between them.
    /// Through a wall they see only at the open doors.
    fn is_closed(&self, wall: &Wall, axis: usize, sign: f64) -> bool {
        const COLUMN_M: f64 = 0.25;
        let [lo, hi] = wall.span;
        let columns = ((hi - lo) / COLUMN_M) as usize;
        let (mut shut, mut open) = (0_usize, 0_usize);
        for c in 0..columns {
            let mut votes = (0, 0);
            for z in [0.5, 1.0, 1.5, 2.0, 2.5] {
                let mut p = [lo + (c as f64 + 0.5) * COLUMN_M; 3];
                p[axis] = wall.at;
                p[2] = z;
                for view in 0..self.views.len() {
                    match self.look_at_wall(view, p, axis, sign) {
                        Some(Look::Wall) => votes.0 += 1,
                        Some(Look::Beyond) => votes.1 += 1,
                        None => {}
                    }
                }
            }
            if votes.1 > votes.0 {
                open += 1;
            } else if votes.0 > 0 {
                shut += 1;
            }
        }
        shut >= open && shut as f64 >= 0.25 * columns as f64
    }

    /// `None` when something stands in front, or the view can't tell.
    fn look_at_wall(&self, view: usize, on_wall: V3, axis: usize, sign: f64) -> Option<Look> {
        let (k, pose) = &self.views[view];
        let s = &self.surfaces[view];
        let px = k.project(pose.to_camera(on_wall))?;
        let (u, v) = (px[0].round(), px[1].round());
        if u < 0.0 || v < 0.0 || u >= s.width as f64 || v >= s.height as f64 {
            return None;
        }
        let i = v as usize * s.width + u as usize;
        if s.inv[i] <= 0.0 {
            return None;
        }
        let ray = math::mat_vec(&pose.r, k.unproject(px, 1.0 / f64::from(s.inv[i])));
        let range = math::norm(ray);
        // A camera hanging on this very wall looks along it and can't tell.
        if f64::from(s.rel[i]) * range > MAX_POINT_SIGMA_M || sign * ray[axis] < 0.2 * range {
            return None;
        }
        let beyond = sign * (pose.t[axis] + ray[axis] - on_wall[axis]);
        if beyond > 0.3 {
            Some(Look::Beyond)
        } else {
            // Near the ground a wall and the floor of an opening look the same.
            (beyond.abs() < WALL_STRIP_M && pose.t[2] + ray[2] > 0.1).then_some(Look::Wall)
        }
    }
}
