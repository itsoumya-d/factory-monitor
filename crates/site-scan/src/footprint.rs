//! Fits an upright box to the points of one thing standing on the floor.

use crate::math::{quantile, weighted_median};
use crate::types::{Obb, Rect};

/// A seen point on the thing.
#[derive(Clone, Copy)]
pub(crate) struct Spot {
    pub xy: [f64; 2],
    pub z: f64,
    pub weight: f64,
}

/// Smaller patches are stray points.
pub(crate) const MIN_CELLS: usize = 8;
/// Points needed before a side counts as seen.
const MIN_FACE_POINTS: usize = 25;
/// Share of a side's length that must be covered by them.
const MIN_FACE_COVER: f64 = 0.3;

fn cross(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// Convex hull, counter-clockwise (Andrew's monotone chain).
pub(crate) fn hull(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let chain = |it: &mut dyn Iterator<Item = &[f64; 2]>| {
        let mut out: Vec<[f64; 2]> = Vec::new();
        for p in it {
            while out.len() >= 2 && cross(out[out.len() - 2], out[out.len() - 1], *p) <= 0.0 {
                out.pop();
            }
            out.push(*p);
        }
        out.pop();
        out
    };
    let mut lower = chain(&mut pts.iter());
    lower.extend(chain(&mut pts.iter().rev()));
    lower
}

/// Smallest rectangle around the points. One of its sides always lies along a side
/// of the hull. The yaw is within +-45 degrees.
fn smallest_rect(points: &[[f64; 2]]) -> Option<Obb> {
    let hull = hull(points);
    let mut best: Option<(f64, Obb)> = None;
    for (i, a) in hull.iter().enumerate() {
        let b = hull[(i + 1) % hull.len()];
        let quarter = std::f64::consts::FRAC_PI_2;
        let angle = (b[1] - a[1]).atan2(b[0] - a[0]);
        let yaw = angle - (angle / quarter).round() * quarter;
        let (rect, area) = extent(&hull, yaw);
        if best.is_none_or(|(least, _)| area < least - 1e-9) {
            best = Some((area, rect));
        }
    }
    best.map(|b| b.1)
}

fn extent(points: &[[f64; 2]], yaw: f64) -> (Obb, f64) {
    let frame = Obb {
        center: [0.0; 2],
        half: [0.0; 2],
        yaw,
    };
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in points {
        let q = frame.local(*p);
        for axis in 0..2 {
            lo[axis] = lo[axis].min(q[axis]);
            hi[axis] = hi[axis].max(q[axis]);
        }
    }
    (
        from_sides(&frame, [lo[0], hi[0], lo[1], hi[1]]),
        (hi[0] - lo[0]) * (hi[1] - lo[1]),
    )
}

/// Rectangle given by where its sides lie in the frame of `base`.
fn from_sides(base: &Obb, [l0, l1, w0, w1]: [f64; 4]) -> Obb {
    Obb {
        center: base.at((l0 + l1) / 2.0, (w0 + w1) / 2.0),
        half: [(l1 - l0) / 2.0, (w1 - w0) / 2.0],
        yaw: base.yaw,
    }
}

/// Where one side lies, going by the points on its face.
struct Face {
    at: f64,
    /// Turn left in the side, radians, and its weight.
    turn: f64,
    sure: f64,
}

/// Outline and height of the thing covering `cells`. `walls` says for west, east,
/// south and north how wide the strip is in which the wall hides things.
pub(crate) fn fit_footprint(
    cells: &[[f64; 2]],
    spots: &[Spot],
    cell_m: f64,
    hall: &Rect,
    walls: [Option<f64>; 4],
) -> Option<(Obb, f64)> {
    if cells.len() < MIN_CELLS {
        return None;
    }
    let mut rect = smallest_rect(cells)?;
    let mut height = top_level(spots, &rect)?;
    let mut faces: [Option<Face>; 4] = [None, None, None, None];
    for reach in [0.25, 0.15, 0.1, 0.1] {
        let rough = cell_sides(cells, &rect, cell_m)?;
        faces = std::array::from_fn(|side| {
            let start = faces[side].as_ref().map_or(rough[side], |f| f.at);
            face(spots, &rect, side, start, reach, height)
        });
        let sides = std::array::from_fn(|i| faces[i].as_ref().map_or(rough[i], |f| f.at));
        let turn = faces
            .iter()
            .flatten()
            .fold((0.0, 0.0), |m, f| (m.0 + f.turn * f.sure, m.1 + f.sure));
        let old = rect;
        rect = from_sides(&old, sides);
        if turn.1 > 0.0 {
            rect.yaw += turn.0 / turn.1;
        }
        // Side positions are kept relative to the rectangle they were found in.
        for (side, f) in faces.iter_mut().enumerate() {
            if let Some(f) = f {
                f.at = rect.half[side / 2] * if side % 2 == 0 { -1.0 } else { 1.0 };
            }
        }
        height = top_level(spots, &rect)?;
    }
    let unseen = std::array::from_fn(|i| faces[i].is_none());
    reach_wall(&mut rect, unseen, hall, walls, cell_m);
    (rect.half[0] > cell_m && rect.half[1] > cell_m).then_some((rect, height))
}

/// Sides of the patch of cells in the frame of `rect`: the middle value of its
/// outline along each side, so a few stray cells do not push a side out.
fn cell_sides(cells: &[[f64; 2]], rect: &Obb, cell_m: f64) -> Option<[f64; 4]> {
    let local: Vec<[f64; 2]> = cells.iter().map(|c| rect.local(*c)).collect();
    let mut out = [0.0; 4];
    for axis in 0..2 {
        let across = 1 - axis;
        let lo = local
            .iter()
            .map(|q| q[across])
            .fold(f64::INFINITY, f64::min);
        let hi = local
            .iter()
            .map(|q| q[across])
            .fold(f64::NEG_INFINITY, f64::max);
        let n = ((hi - lo) / cell_m).ceil().max(1.0) as usize;
        let mut rows = vec![(f64::INFINITY, f64::NEG_INFINITY); n + 1];
        for q in &local {
            let row = &mut rows[((q[across] - lo) / cell_m) as usize];
            *row = (row.0.min(q[axis]), row.1.max(q[axis]));
        }
        // The ends of the patch are ragged, so leave a tenth out at either end.
        let trim = rows.len() / 10;
        let rows: Vec<_> = rows[trim..rows.len() - trim]
            .iter()
            .filter(|r| r.0.is_finite())
            .collect();
        let mut low: Vec<f64> = rows.iter().map(|r| r.0).collect();
        let mut high: Vec<f64> = rows.iter().map(|r| r.1).collect();
        out[2 * axis] = quantile(&mut low, 0.5)? - 0.5 * cell_m;
        out[2 * axis + 1] = quantile(&mut high, 0.5)? + 0.5 * cell_m;
    }
    Some(out)
}

/// Fits one upright side to the points within `reach` of where it should be.
/// `side` counts -length, +length, -width, +width.
fn face(
    spots: &[Spot],
    rect: &Obb,
    side: usize,
    start: f64,
    reach: f64,
    height: f64,
) -> Option<Face> {
    let (axis, across) = (side / 2, 1 - side / 2);
    // Points near the corners belong to the next side, those near the top to the top.
    let end = rect.half[across] - (0.1_f64).min(0.25 * rect.half[across]);
    let top = height - (0.12_f64).min(0.25 * height);
    let close: Vec<(f64, f64, f64)> = spots
        .iter()
        .filter(|s| s.z < top)
        .filter_map(|s| {
            let q = rect.local(s.xy);
            (q[across].abs() < end && (q[axis] - start).abs() < reach)
                .then_some((q[axis], q[across], s.weight))
        })
        .collect();
    const BINS: usize = 20;
    let mut covered = [false; BINS];
    for c in &close {
        covered[(((c.1 + end) / (2.0 * end) * BINS as f64) as usize).min(BINS - 1)] = true;
    }
    let cover = covered.iter().filter(|c| **c).count() as f64 / BINS as f64;
    if close.len() < MIN_FACE_POINTS || cover < MIN_FACE_COVER {
        return None;
    }
    let mut offsets: Vec<(f64, f64)> = close.iter().map(|c| (c.0, c.2)).collect();
    let at = weighted_median(&mut offsets)?;
    let (mut w, mut wa, mut wo, mut waa, mut wao) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (o, a, g) in close.iter().filter(|c| (c.0 - at).abs() < 0.6 * reach) {
        w += g;
        wa += g * a;
        wo += g * o;
        waa += g * a * a;
        wao += g * a * o;
    }
    let sure = waa - wa * wa / w;
    if !sure.is_finite() || sure <= 0.0 {
        return None;
    }
    let slope = (wao - wa * wo / w) / sure;
    Some(Face {
        at,
        turn: if axis == 0 { -slope } else { slope },
        sure,
    })
}

/// Height of the highest substantial level: the 95th percentile, then the middle of
/// the points around it, so noise does not push it up.
fn top_level(spots: &[Spot], rect: &Obb) -> Option<f64> {
    let inset = rect.half.map(|h| h - (0.1_f64).min(0.25 * h));
    let mut inner: Vec<(f64, f64)> = spots
        .iter()
        .filter(|s| {
            let q = rect.local(s.xy);
            q[0].abs() < inset[0] && q[1].abs() < inset[1]
        })
        .map(|s| (s.z, s.weight))
        .collect();
    if inner.len() < MIN_FACE_POINTS {
        inner = spots.iter().map(|s| (s.z, s.weight)).collect();
    }
    let mut z: Vec<f64> = inner.iter().map(|s| s.0).collect();
    let mut level = quantile(&mut z, 0.95)?;
    for _ in 0..3 {
        let mut near: Vec<(f64, f64)> = inner
            .iter()
            .filter(|s| (s.0 - level).abs() < 0.08)
            .copied()
            .collect();
        level = weighted_median(&mut near)?;
    }
    Some(level)
}

/// A thing against a wall shows no back side, and the strip at the wall was left
/// out. Its unseen side is taken to reach the wall, which also keeps robots out of a
/// slit nobody has seen.
fn reach_wall(
    rect: &mut Obb,
    unseen: [bool; 4],
    hall: &Rect,
    walls: [Option<f64>; 4],
    cell_m: f64,
) {
    if rect.yaw.abs() > 0.09 {
        return;
    }
    let mut sides = [-rect.half[0], rect.half[0], -rect.half[1], rect.half[1]];
    for (i, strip) in walls.iter().enumerate() {
        let (axis, high) = (i / 2, i % 2 == 1);
        let wall = if high { hall.max[axis] } else { hall.min[axis] } - rect.center[axis];
        if let Some(strip) = strip
            && unseen[i]
            && (wall - sides[i]).abs() < strip + 2.0 * cell_m
        {
            sides[i] = wall;
        }
    }
    *rect = from_sides(rect, sides);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn hull_drops_inner_and_edge_points() {
        let h = hull(&[
            [0.0, 0.0],
            [2.0, 0.0],
            [1.0, 0.0],
            [2.0, 1.0],
            [0.0, 1.0],
            [1.0, 0.5],
        ]);
        assert_eq!(h, [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 1.0]]);
    }

    #[test]
    fn smallest_rectangle_of_a_turned_box() {
        let want = Obb {
            center: [3.0, 4.0],
            half: [1.5, 0.5],
            yaw: 0.4,
        };
        let mut pts = want.corners().to_vec();
        for i in 0..40 {
            let t = f64::from(i) / 39.0;
            pts.push(want.at(1.5 * (2.0 * t - 1.0), 0.3));
        }
        let got = smallest_rect(&pts).unwrap();
        assert!((got.yaw - 0.4).abs() < 1e-9);
        assert!((got.half[0] - 1.5).abs() < 1e-9 && (got.half[1] - 0.5).abs() < 1e-9);
        assert!((got.center[0] - 3.0).abs() < 1e-9 && (got.center[1] - 4.0).abs() < 1e-9);
    }
}
