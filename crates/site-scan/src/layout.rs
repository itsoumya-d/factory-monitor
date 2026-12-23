//! Geometry on the layout types, and the search for passages between things.

use crate::types::{Cell, Door, FloorGrid, Gap, Layout, Obb, Rect, Station};

/// Passages wider than this between facing sides are open floor, not a gap.
const MAX_FACING_GAP_M: f64 = 6.0;
/// Corner-to-corner passages are only worth naming when they are tight.
const MAX_CORNER_GAP_M: f64 = 2.0;
/// Below this the two things touch and nothing passes between them.
const MIN_GAP_M: f64 = 0.1;
/// Spacing of the trial lines along each side.
const STEP_M: f64 = 0.05;
/// Trial lines this close to the narrowest count as equally narrow.
const TIE_M: f64 = 0.02;

/// Stepping sideways from a corner by one step lengthens a line across facing sides
/// by less than this, so two sides that just miss each other still count as facing.
const SQUARE_M: f64 = 0.005;

type P2 = [f64; 2];

fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn lerp(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

impl Rect {
    /// Extent along `x` and `y`.
    pub fn size(&self) -> [f64; 2] {
        [self.max[0] - self.min[0], self.max[1] - self.min[1]]
    }

    pub fn area(&self) -> f64 {
        self.size()[0] * self.size()[1]
    }

    /// The four sides with the names used in [`Gap::between`].
    pub fn walls(&self) -> [(&'static str, [P2; 2]); 4] {
        let (a, b) = (self.min, self.max);
        [
            ("wall:south", [a, [b[0], a[1]]]),
            ("wall:east", [[b[0], a[1]], b]),
            ("wall:north", [b, [a[0], b[1]]]),
            ("wall:west", [[a[0], b[1]], a]),
        ]
    }
}

impl From<Rect> for Obb {
    fn from(r: Rect) -> Self {
        let size = r.size();
        Self {
            center: [(r.min[0] + r.max[0]) / 2.0, (r.min[1] + r.max[1]) / 2.0],
            half: [size[0] / 2.0, size[1] / 2.0],
            yaw: 0.0,
        }
    }
}

impl Obb {
    /// Unit vectors along the length and the width.
    pub fn axes(&self) -> [P2; 2] {
        let (s, c) = self.yaw.sin_cos();
        [[c, s], [-s, c]]
    }

    /// Point given in the rectangle's own frame, in world coordinates.
    pub fn at(&self, along: f64, across: f64) -> P2 {
        let [u, v] = self.axes();
        [
            self.center[0] + u[0] * along + v[0] * across,
            self.center[1] + u[1] * along + v[1] * across,
        ]
    }

    /// World point in the rectangle's own frame, relative to its centre.
    pub fn local(&self, p: P2) -> P2 {
        let [u, v] = self.axes();
        let d = [p[0] - self.center[0], p[1] - self.center[1]];
        [d[0] * u[0] + d[1] * u[1], d[0] * v[0] + d[1] * v[1]]
    }

    /// Corners, counter-clockwise.
    pub fn corners(&self) -> [P2; 4] {
        let [l, w] = self.half;
        [
            self.at(-l, -w),
            self.at(l, -w),
            self.at(l, w),
            self.at(-l, w),
        ]
    }

    pub fn contains(&self, p: P2) -> bool {
        let q = self.local(p);
        q[0].abs() <= self.half[0] && q[1].abs() <= self.half[1]
    }

    /// Axis-aligned box around it.
    pub fn bounding_rect(&self) -> Rect {
        let c = self.corners();
        let fold = |axis: usize, f: fn(f64, f64) -> f64| {
            c.iter().skip(1).fold(c[0][axis], |m, p| f(m, p[axis]))
        };
        Rect {
            min: [fold(0, f64::min), fold(1, f64::min)],
            max: [fold(0, f64::max), fold(1, f64::max)],
        }
    }
}

impl Door {
    pub fn width_m(&self) -> f64 {
        dist(self.a, self.b)
    }
}

impl FloorGrid {
    pub fn center(&self, ix: usize, iy: usize) -> P2 {
        [
            self.origin[0] + (ix as f64 + 0.5) * self.cell_m,
            self.origin[1] + (iy as f64 + 0.5) * self.cell_m,
        ]
    }

    /// Index into `cells`, or `None` outside the grid.
    pub fn index(&self, p: P2) -> Option<usize> {
        let ix = ((p[0] - self.origin[0]) / self.cell_m).floor();
        let iy = ((p[1] - self.origin[1]) / self.cell_m).floor();
        (ix >= 0.0 && iy >= 0.0 && ix < self.nx as f64 && iy < self.ny as f64)
            .then(|| iy as usize * self.nx + ix as usize)
    }

    /// State of the cell under a point. Outside the mapped floor is `Unknown`.
    pub fn at(&self, p: P2) -> Cell {
        self.index(p)
            .and_then(|i| self.cells.get(i))
            .copied()
            .unwrap_or(Cell::Unknown)
    }

    /// Marks every cell whose centre lies in the rectangle as occupied.
    pub(crate) fn fill(&mut self, footprint: &Obb, top_m: f64) {
        let r = footprint.bounding_rect();
        let lo = |axis: usize| ((r.min[axis] - self.origin[axis]) / self.cell_m).floor();
        let hi = |axis: usize| ((r.max[axis] - self.origin[axis]) / self.cell_m).ceil();
        let span = |axis: usize, n: usize| {
            lo(axis).clamp(0.0, n as f64) as usize..hi(axis).clamp(0.0, n as f64) as usize
        };
        for iy in span(1, self.ny) {
            for ix in span(0, self.nx) {
                if footprint.contains(self.center(ix, iy)) {
                    let i = iy * self.nx + ix;
                    self.cells[i] = Cell::Occupied;
                    self.top_m[i] = self.top_m[i].max(top_m as f32);
                }
            }
        }
    }
}

impl Layout {
    pub fn station(&self, id: &str) -> Option<&Station> {
        self.stations.iter().find(|s| s.id == id)
    }

    pub fn gap(&self, id: &str) -> Option<&Gap> {
        self.gaps.iter().find(|g| g.id == id)
    }

    pub fn door(&self, id: &str) -> Option<&Door> {
        self.doors.iter().find(|d| d.id == id)
    }

    /// The gap between two things, in either order.
    pub fn gap_between(&self, a: &str, b: &str) -> Option<&Gap> {
        self.gaps.iter().find(|g| {
            (g.between[0] == a && g.between[1] == b) || (g.between[0] == b && g.between[1] == a)
        })
    }

    /// Floor area no camera saw. A robot may never be planned across it.
    pub fn unknown_area_m2(&self) -> f64 {
        let n = self
            .grid
            .cells
            .iter()
            .filter(|c| **c == Cell::Unknown)
            .count();
        n as f64 * self.grid.cell_m * self.grid.cell_m
    }

    /// Unknown area as a share of the mapped floor, 0 to 1.
    pub fn unknown_share(&self) -> f64 {
        if self.grid.cells.is_empty() {
            return 1.0;
        }
        self.unknown_area_m2()
            / (self.grid.cells.len() as f64 * self.grid.cell_m * self.grid.cell_m)
    }

    /// Whether the scan found the wall on this side. Where it did not, the grid
    /// ends in a strip of unknown floor and the bounds are only the mapped extent.
    pub fn wall_seen(&self, wall: &str) -> bool {
        let g = &self.grid;
        let known = |i: usize| g.cells.get(i).is_some_and(|c| *c != Cell::Unknown);
        match wall {
            "wall:west" => (0..g.ny).any(|iy| known(iy * g.nx)),
            "wall:east" => (0..g.ny).any(|iy| known(iy * g.nx + g.nx.saturating_sub(1))),
            "wall:south" => (0..g.nx).any(known),
            "wall:north" => (0..g.nx).any(|ix| known(g.ny.saturating_sub(1) * g.nx + ix)),
            _ => false,
        }
    }
}

/// A trial line across a passage.
struct Trial {
    a: P2,
    b: P2,
    width: f64,
    corner_to_corner: bool,
}

/// Sides of a shape: four for a station, one for a wall.
type Sides = Vec<[P2; 2]>;

fn sides(o: &Obb) -> Sides {
    let c = o.corners();
    (0..4).map(|i| [c[i], c[(i + 1) % 4]]).collect()
}

fn nearest_on(sides: &Sides, p: P2) -> (P2, bool) {
    let mut best = (p, f64::INFINITY, false);
    for &[a, b] in sides {
        let len2 = dist(a, b).powi(2).max(1e-18);
        let t = ((p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1])) / len2;
        let q = lerp(a, b, t.clamp(0.0, 1.0));
        let d = dist(p, q);
        if d < best.1 {
            best = (q, d, t <= 1e-9 || t >= 1.0 - 1e-9);
        }
    }
    (best.0, best.2)
}

fn trials(from: &Sides, to: &Sides, swap: bool, out: &mut Vec<Trial>) {
    for &[a, b] in from {
        let n = (dist(a, b) / STEP_M).ceil().max(1.0) as usize;
        for i in 0..=n {
            let p = lerp(a, b, i as f64 / n as f64);
            let (q, q_corner) = nearest_on(to, p);
            out.push(Trial {
                a: if swap { q } else { p },
                b: if swap { p } else { q },
                width: dist(p, q),
                corner_to_corner: q_corner && (i == 0 || i == n),
            });
        }
    }
}

/// What a straight line across a passage runs over. The last cells at either end
/// hold the blurred edges of the things themselves and are not looked at.
fn line_state(grid: &FloorGrid, a: P2, b: P2) -> Cell {
    let len = dist(a, b);
    let skip = (2.5 * grid.cell_m).min(0.45 * len);
    let n = ((len - 2.0 * skip) / (0.5 * grid.cell_m)).ceil().max(1.0) as usize;
    let mut state = Cell::Free;
    for i in 0..=n {
        let along = skip + (len - 2.0 * skip) * i as f64 / n as f64;
        match grid.at(lerp(a, b, along / len)) {
            Cell::Occupied => return Cell::Occupied,
            Cell::Unknown => state = Cell::Unknown,
            Cell::Free => {}
        }
    }
    state
}

fn narrowest(first: &Sides, second: &Sides, grid: &FloorGrid) -> Option<(P2, P2, f64)> {
    let mut all = Vec::new();
    trials(first, second, false, &mut all);
    trials(second, first, true, &mut all);
    let least = all.iter().map(|t| t.width).fold(f64::INFINITY, f64::min);
    let facing = all
        .iter()
        .any(|t| t.width <= least + SQUARE_M && !t.corner_to_corner);
    let limit = if facing {
        MAX_FACING_GAP_M
    } else {
        MAX_CORNER_GAP_M
    };
    all.retain(|t| t.width <= limit);
    if least < MIN_GAP_M || all.is_empty() {
        return None;
    }
    let states: Vec<Cell> = all.iter().map(|t| line_state(grid, t.a, t.b)).collect();
    let least_where = |state: Cell| {
        all.iter()
            .zip(&states)
            .filter(|(_, s)| **s == state)
            .map(|(t, _)| t.width)
            .fold(f64::INFINITY, f64::min)
    };
    let (free, unseen) = (least_where(Cell::Free), least_where(Cell::Unknown));
    // A narrower place that nobody has seen would make "narrowest" a guess.
    if !free.is_finite() || unseen < free - TIE_M {
        return None;
    }
    let near: Vec<(&Trial, Cell)> = all
        .iter()
        .zip(states.iter().copied())
        .filter(|(t, _)| t.width <= free + TIE_M)
        .collect();
    let blocked = near.iter().filter(|(_, s)| *s == Cell::Occupied).count();
    // Something else stands between them, so they are not neighbours.
    if 2 * blocked > near.len() {
        return None;
    }
    let ties: Vec<&Trial> = near
        .into_iter()
        .filter_map(|(t, s)| (s == Cell::Free).then_some(t))
        .collect();
    let mid = |axis: usize| {
        let (lo, hi) = ties
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |m, t| {
                (m.0.min(t.a[axis]), m.1.max(t.a[axis]))
            });
        (lo + hi) / 2.0
    };
    let middle = [mid(0), mid(1)];
    let best = ties
        .iter()
        .min_by(|x, y| dist(x.a, middle).total_cmp(&dist(y.a, middle)))?;
    Some((best.a, best.b, free.min(unseen)))
}

/// Finds the narrowest free passage between every two neighbours, and between
/// things and walls. A passage counts only where a straight line across it runs
/// over floor that was seen to be free.
pub fn find_gaps(stations: &[Station], bounds: &Rect, grid: &FloorGrid) -> Vec<Gap> {
    let mut gaps = Vec::new();
    let mut push = |a: &str, b: &str, found: Option<(P2, P2, f64)>| {
        if let Some((pa, pb, width_m)) = found {
            let short = match b.strip_prefix("wall:") {
                Some(side) => format!("{side}_wall"),
                None => b.to_owned(),
            };
            gaps.push(Gap {
                id: format!("{a}~{short}"),
                between: [a.to_owned(), b.to_owned()],
                a: pa,
                b: pb,
                width_m,
            });
        }
    };
    let shapes: Vec<Sides> = stations.iter().map(|s| sides(&s.footprint)).collect();
    for (i, s) in stations.iter().enumerate() {
        for (j, other) in stations.iter().enumerate().skip(i + 1) {
            push(&s.id, &other.id, narrowest(&shapes[i], &shapes[j], grid));
        }
        for (name, wall) in bounds.walls() {
            push(&s.id, name, narrowest(&shapes[i], &vec![wall], grid));
        }
    }
    gaps
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::types::StationKind;

    fn station(id: &str, r: [f64; 4], yaw: f64) -> Station {
        let mut footprint = Obb::from(Rect {
            min: [r[0], r[1]],
            max: [r[2], r[3]],
        });
        footprint.yaw = yaw;
        Station {
            id: id.into(),
            label: id.into(),
            kind: StationKind::Machine,
            footprint,
            height_m: 1.0,
            work_height_m: None,
            stage: None,
        }
    }

    fn hall(stations: &[Station]) -> (Rect, FloorGrid) {
        let bounds = Rect {
            min: [0.0; 2],
            max: [10.0, 10.0],
        };
        let mut grid = FloorGrid {
            cell_m: 0.05,
            origin: [0.0; 2],
            nx: 200,
            ny: 200,
            cells: vec![Cell::Free; 40_000],
            top_m: vec![0.0; 40_000],
        };
        for s in stations {
            grid.fill(&s.footprint, s.height_m);
        }
        (bounds, grid)
    }

    fn width(gaps: &[Gap], a: &str, b: &str) -> Option<f64> {
        gaps.iter()
            .find(|g| g.between == [a.to_owned(), b.to_owned()])
            .map(|g| g.width_m)
    }

    #[test]
    fn gaps_match_a_tape_on_the_drawing() {
        let s = [
            station("a", [1.0, 1.0, 3.0, 2.0], 0.0),
            station("b", [4.2, 1.5, 6.0, 4.0], 0.0),
            station("c", [4.0, 5.0, 5.0, 6.0], 0.0),
        ];
        let (bounds, grid) = hall(&s);
        let gaps = find_gaps(&s, &bounds, &grid);
        assert!((width(&gaps, "a", "b").unwrap() - 1.2).abs() < 1e-9);
        assert!((width(&gaps, "b", "c").unwrap() - 1.0).abs() < 1e-9);
        assert!((width(&gaps, "a", "wall:west").unwrap() - 1.0).abs() < 1e-9);
        assert!((width(&gaps, "b", "wall:east").unwrap() - 4.0).abs() < 1e-9);
        // Corner to corner at 3.2 m: open floor, not a passage worth a name.
        assert_eq!(width(&gaps, "a", "c"), None);
        // 8 m of open floor.
        assert_eq!(width(&gaps, "a", "wall:north"), None);
        // The line is drawn where the two sides face each other: y 1.5 to 2.0.
        let g = &gaps[0];
        assert!(g.a[1] >= 1.5 - 1e-9 && g.a[1] <= 2.0 + 1e-9);
    }

    #[test]
    fn a_turned_machine_is_measured_from_its_corner() {
        // Half-diagonal of a 2x2 square turned 45 degrees: sqrt(2).
        let s = [station(
            "t",
            [3.0, 4.0, 5.0, 6.0],
            std::f64::consts::FRAC_PI_4,
        )];
        let (bounds, grid) = hall(&s);
        let gaps = find_gaps(&s, &bounds, &grid);
        let want = 4.0 - std::f64::consts::SQRT_2;
        assert!((width(&gaps, "t", "wall:west").unwrap() - want).abs() < 1e-9);
    }

    #[test]
    fn nothing_is_measured_through_a_machine_or_unseen_floor() {
        let mut s = vec![
            station("a", [1.0, 3.0, 2.0, 5.0], 0.0),
            station("mid", [3.0, 2.0, 4.0, 6.0], 0.0),
            station("c", [5.0, 3.0, 6.0, 5.0], 0.0),
        ];
        let (bounds, grid) = hall(&s);
        let gaps = find_gaps(&s, &bounds, &grid);
        assert_eq!(width(&gaps, "a", "c"), None);
        assert!(width(&gaps, "a", "mid").is_some());

        s.remove(1);
        let (bounds, mut grid) = hall(&s);
        assert!((width(&find_gaps(&s, &bounds, &grid), "a", "c").unwrap() - 3.0).abs() < 1e-9);
        // One unseen strip right across the passage and the gap is no longer known.
        for iy in 0..grid.ny {
            let i = iy * grid.nx + 70;
            grid.cells[i] = Cell::Unknown;
        }
        assert_eq!(width(&find_gaps(&s, &bounds, &grid), "a", "c"), None);
    }

    #[test]
    fn a_partly_unseen_passage_is_reported_only_at_its_narrowest_seen_place() {
        // The turned machine is nearest to the wall at its corner. If that spot is
        // unseen, the wider places beside it must not be passed off as narrowest.
        let s = [station(
            "t",
            [3.0, 4.0, 5.0, 6.0],
            std::f64::consts::FRAC_PI_4,
        )];
        let (bounds, mut grid) = hall(&s);
        for iy in 90..110 {
            for ix in 20..30 {
                grid.cells[iy * 200 + ix] = Cell::Unknown;
            }
        }
        assert_eq!(
            width(&find_gaps(&s, &bounds, &grid), "t", "wall:west"),
            None
        );
    }

    #[test]
    fn unknown_floor_is_counted() {
        let (bounds, mut grid) = hall(&[]);
        for c in grid.cells.iter_mut().take(2_000) {
            *c = Cell::Unknown;
        }
        let layout = Layout {
            site: "t".into(),
            provenance: crate::types::Provenance::Imported { source: "t".into() },
            bounds,
            ceiling_m: None,
            stations: vec![],
            doors: vec![],
            gaps: vec![],
            grid,
        };
        assert!((layout.unknown_area_m2() - 5.0).abs() < 1e-9);
        assert!((layout.unknown_share() - 0.05).abs() < 1e-12);
        assert!(!layout.wall_seen("wall:south") && layout.wall_seen("wall:north"));
    }
}
