//! Ways through the confirmed floor for something of a given width.
//!
//! Only floor that was seen to be free counts. Unknown floor blocks a route the
//! same way a machine does, and so does a pallet spot, because a pallet stands
//! there while the line runs.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;

use site_scan::session::ConfirmedLayout;
use site_scan::types::{Cell, Obb, StationKind};

use crate::types::{Proposal, Route};

type P2 = [f64; 2];

/// Distance kept from wet machines by robots that are not splash-proof, metres.
/// An assumption, the same as for chargers.
pub const WET_ZONE_M: f64 = 2.0;
/// How far a robot may leave the lane for the last straight bit to a station,
/// beyond half the lane width.
const REACH_IN_M: f64 = 0.5;
/// Space left between a docked robot and the station.
const DOCK_GAP_M: f64 = 0.05;
/// Aisles narrower than this on each side cost extra, so wide ones win.
const ROOMY_M: f64 = 1.5;

/// What a route must offer.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Passage {
    /// Free width needed all along, metres.
    pub width_m: f64,
    /// Width of the robot or its load, whichever is wider. The last straight
    /// bit up to a station only needs this much.
    pub body_m: f64,
    /// Stay [`WET_ZONE_M`] away from wet machines.
    pub avoid_wet: bool,
}

impl Passage {
    pub fn new(width_m: f64, body_m: f64) -> Self {
        Self {
            width_m,
            body_m,
            avoid_wet: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RouteError {
    /// No station or door has this id.
    UnknownPlace(String),
    /// The widest way there is, is too narrow.
    TooNarrow {
        need_m: f64,
        have_m: f64,
        /// Name of the narrowest place, when it is a named gap.
        place: Option<String>,
    },
    /// Nothing at all can get from one to the other over floor that was seen.
    NoWay { from: String, to: String },
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownPlace(id) => {
                write!(f, "There is no confirmed station or door called {id}.")
            }
            Self::TooNarrow {
                need_m,
                have_m,
                place,
            } => write!(
                f,
                "The way is too narrow{}. It needs {need_m:.2} m and has {have_m:.2} m.",
                place
                    .as_ref()
                    .map(|p| format!(" at: {p}"))
                    .unwrap_or_default()
            ),
            Self::NoWay { from, to } => write!(
                f,
                "There is no way from {from} to {to} over floor that the scan saw as free."
            ),
        }
    }
}

impl std::error::Error for RouteError {}

/// A named gap, with the width a robot may count on.
#[derive(Debug, Clone)]
struct NamedGap {
    id: String,
    label: String,
    a: P2,
    b: P2,
    lower_m: f64,
}

/// A station or a door that a route can start or end at.
#[derive(Debug, Clone)]
struct Place {
    id: String,
    label: String,
    area: Obb,
}

/// The floor as a robot sees it: how far away the nearest obstacle is.
#[derive(Debug, Clone)]
pub struct RouteMap {
    cell_m: f64,
    origin: P2,
    nx: usize,
    ny: usize,
    /// Free radius around each cell, already on the safe side. 0 where blocked.
    free_m: Vec<f32>,
    wet: Vec<bool>,
    gaps: Vec<NamedGap>,
    places: Vec<Place>,
}

impl RouteMap {
    pub fn new(layout: &ConfirmedLayout) -> Self {
        let l = layout.layout();
        let g = &l.grid;
        let areas = |kind: StationKind| -> Vec<Obb> {
            l.stations
                .iter()
                .filter(|s| s.kind == kind)
                .map(|s| s.footprint)
                .collect()
        };
        let (pallets, wet_areas) = (
            areas(StationKind::PalletSpot),
            areas(StationKind::WetMachine),
        );
        let mut open = vec![false; g.nx * g.ny];
        let mut wet = vec![false; g.nx * g.ny];
        for iy in 0..g.ny {
            for ix in 0..g.nx {
                let i = iy * g.nx + ix;
                let p = g.center(ix, iy);
                open[i] =
                    g.cells.get(i) == Some(&Cell::Free) && !pallets.iter().any(|o| o.contains(p));
                wet[i] = wet_areas.iter().any(|o| distance_to(o, p) < WET_ZONE_M);
            }
        }

        // The whole map may still be a little too large. Take that off as well.
        let doubt = layout
            .measurements()
            .iter()
            .find(|m| m.id == "room:length")
            .map_or(0.0, |m| 2.0 * m.sigma_m / m.value_m);
        let mut free_m: Vec<f32> = free_radius(&open, g.nx, g.ny)
            .into_iter()
            .map(|cells| ((cells * g.cell_m) * (1.0 - doubt)).max(0.0) as f32)
            .collect();

        let gaps: Vec<NamedGap> = l
            .gaps
            .iter()
            .filter_map(|gap| {
                let id = format!("gap:{}:width", gap.id);
                Some(NamedGap {
                    id: gap.id.clone(),
                    label: layout
                        .measurements()
                        .iter()
                        .find(|m| m.id == id)
                        .map_or_else(|| gap.between.join(" and "), |m| m.label.clone()),
                    a: gap.a,
                    b: gap.b,
                    lower_m: layout.gap_width_lower(&gap.id)?,
                })
            })
            .collect();
        // Nothing gets through a named gap wider than its confirmed low value.
        for gap in &gaps {
            let len = dist(gap.a, gap.b);
            let n = (len / (0.5 * g.cell_m)).ceil().max(1.0) as usize;
            for i in 0..=n {
                let p = lerp(gap.a, gap.b, i as f64 / n as f64);
                for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                    if let Some(k) = g.index([p[0] + dx * g.cell_m, p[1] + dy * g.cell_m]) {
                        free_m[k] = free_m[k].min((gap.lower_m / 2.0) as f32);
                    }
                }
            }
        }

        let stations = l.stations.iter().map(|s| Place {
            id: s.id.clone(),
            label: s.label.clone(),
            area: s.footprint,
        });
        let doors = l.doors.iter().map(|d| Place {
            id: d.id.clone(),
            label: d.id.replace('_', " "),
            area: Obb {
                center: lerp(d.a, d.b, 0.5),
                half: [dist(d.a, d.b) / 2.0, 0.0],
                yaw: (d.b[1] - d.a[1]).atan2(d.b[0] - d.a[0]),
            },
        });
        Self {
            cell_m: g.cell_m,
            origin: g.origin,
            nx: g.nx,
            ny: g.ny,
            free_m,
            wet,
            gaps,
            places: stations.chain(doors).collect(),
        }
    }

    /// The map for a proposal: the feet of its fixed robots block the floor, both
    /// the chosen arm and the made-to-measure one offered beside it.
    pub fn for_proposal(layout: &ConfirmedLayout, proposal: &Proposal) -> Self {
        let concepts = |a: &crate::types::Assignment| a.concept.as_ref()?.base;
        proposal
            .assignments
            .iter()
            .flat_map(|a| [a.base, concepts(a)])
            .flatten()
            .fold(Self::new(layout), |map, base| {
                map.with_obstacle(&crate::cell::foot(base))
            })
    }

    /// The same floor with one more thing standing on it, such as an arm.
    #[must_use]
    pub fn with_obstacle(&self, thing: &Obb) -> Self {
        let mut map = self.clone();
        for i in 0..map.free_m.len() {
            let d = distance_to(thing, map.center(i));
            if d < f64::from(map.free_m[i]) {
                map.free_m[i] = d as f32;
            }
        }
        map
    }

    /// Distance from a point to the nearest thing it could hit, metres, on the
    /// safe side. 0 on blocked or unknown floor.
    pub fn clearance_at(&self, p: P2) -> f64 {
        self.index(p).map_or(0.0, |i| f64::from(self.free_m[i]))
    }

    /// Free width for something centred on a point.
    pub fn width_at(&self, p: P2) -> f64 {
        2.0 * self.clearance_at(p)
    }

    /// Whether a point is within the splash zone of a wet machine.
    pub fn is_wet(&self, p: P2) -> bool {
        self.index(p).is_some_and(|i| self.wet[i])
    }

    /// Best route between two stations or doors that offers what is asked.
    /// It starts and ends right beside each of them. The first and last leg are
    /// the straight docking moves; all the rest offers the full width.
    ///
    /// # Errors
    /// When an id is unknown, or the widest way is too narrow.
    pub fn route(&self, from: &str, to: &str, passage: &Passage) -> Result<Route, RouteError> {
        let (a, b) = (self.place(from)?, self.place(to)?);
        if let Some(points) = self.between(a, b, passage) {
            return Ok(self.describe(a, b, points, passage.body_m));
        }
        let widest = self.widest(from, to, passage.body_m, passage.avoid_wet)?;
        Err(RouteError::TooNarrow {
            need_m: passage.width_m,
            have_m: widest.min_width_m.min(passage.width_m),
            place: widest.narrowest_gap.and_then(|id| self.gap_label(&id)),
        })
    }

    pub(crate) fn has_way(&self, from: &str, to: &str, passage: &Passage) -> bool {
        match (self.place(from), self.place(to)) {
            (Ok(a), Ok(b)) => self.between(a, b, passage).is_some(),
            _ => false,
        }
    }

    /// The route with the most room at its narrowest place, for a robot body of
    /// `body_m`.
    ///
    /// # Errors
    /// When an id is unknown or nothing can get through at all.
    pub fn widest(
        &self,
        from: &str,
        to: &str,
        body_m: f64,
        avoid_wet: bool,
    ) -> Result<Route, RouteError> {
        let (a, b) = (self.place(from)?, self.place(to)?);
        let try_width = |width_m: f64| {
            let passage = Passage {
                width_m,
                body_m,
                avoid_wet,
            };
            self.between(a, b, &passage)
        };
        let (mut low, mut high) = (2.0 * self.cell_m, 12.0);
        let Some(mut best) = try_width(low) else {
            return Err(RouteError::NoWay {
                from: a.label.clone(),
                to: b.label.clone(),
            });
        };
        while high - low > 0.01 {
            let mid = (low + high) / 2.0;
            match try_width(mid) {
                Some(points) => (low, best) = (mid, points),
                None => high = mid,
            }
        }
        Ok(self.describe(a, b, best, body_m))
    }

    /// Way from one point to another, for example to a charger. The ends are
    /// joined straight to the nearest floor that is wide enough.
    pub fn path(&self, from: P2, to: P2, passage: &Passage) -> Option<Vec<P2>> {
        let point = |center: P2| Place {
            id: String::new(),
            label: String::new(),
            area: Obb {
                center,
                half: [0.0; 2],
                yaw: 0.0,
            },
        };
        let starts = self.near(&point(from), passage);
        let goals = self.near(&point(to), passage);
        let mut points = self.chain(&starts, &goals, passage)?;
        points.insert(0, from);
        points.push(to);
        Some(points)
    }

    /// Driving distance from the nearest of `starts` to every cell, metres.
    /// Infinite where something this wide cannot get to.
    pub(crate) fn distances(&self, starts: &[P2], passage: &Passage) -> Vec<f32> {
        let mut out = vec![f32::INFINITY; self.free_m.len()];
        let mut queue = BinaryHeap::new();
        for i in starts.iter().filter_map(|p| self.index(*p)) {
            out[i] = 0.0;
            queue.push(Reverse((0u64, i)));
        }
        while let Some(Reverse((micro, i))) = queue.pop() {
            let here = micro as f64 / 1e6;
            if here > f64::from(out[i]) + 1e-3 {
                continue;
            }
            for (j, step) in self.neighbours(i) {
                let next = here + step;
                if self.fits(j, passage) && next + 1e-3 < f64::from(out[j]) {
                    out[j] = next as f32;
                    queue.push(Reverse(((next * 1e6) as u64, j)));
                }
            }
        }
        out
    }

    /// The eight cells around a cell, with the distance to each.
    fn neighbours(&self, i: usize) -> impl Iterator<Item = (usize, f64)> + use<> {
        let (x, y, nx, ny) = (i % self.nx, i / self.nx, self.nx, self.ny);
        let (side, corner) = (self.cell_m, self.cell_m * 2f64.sqrt());
        [
            (-1, 0, side),
            (1, 0, side),
            (0, -1, side),
            (0, 1, side),
            (-1, -1, corner),
            (1, -1, corner),
            (-1, 1, corner),
            (1, 1, corner),
        ]
        .into_iter()
        .filter_map(move |(dx, dy, step)| {
            let jx = x.checked_add_signed(dx).filter(|v| *v < nx)?;
            let jy = y.checked_add_signed(dy).filter(|v| *v < ny)?;
            Some((jy * nx + jx, step))
        })
    }

    pub(crate) fn gap_label(&self, id: &str) -> Option<String> {
        self.gaps
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.label.clone())
    }

    fn place(&self, id: &str) -> Result<&Place, RouteError> {
        self.places
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| RouteError::UnknownPlace(id.to_string()))
    }

    pub(crate) fn index(&self, p: P2) -> Option<usize> {
        let ix = ((p[0] - self.origin[0]) / self.cell_m).floor();
        let iy = ((p[1] - self.origin[1]) / self.cell_m).floor();
        (ix >= 0.0 && iy >= 0.0 && ix < self.nx as f64 && iy < self.ny as f64)
            .then(|| iy as usize * self.nx + ix as usize)
    }

    fn center(&self, i: usize) -> P2 {
        [
            self.origin[0] + ((i % self.nx) as f64 + 0.5) * self.cell_m,
            self.origin[1] + ((i / self.nx) as f64 + 0.5) * self.cell_m,
        ]
    }

    fn fits(&self, i: usize, passage: &Passage) -> bool {
        f64::from(self.free_m[i]) >= passage.width_m / 2.0
            && self.free_m[i] > 0.0
            && !(passage.avoid_wet && self.wet[i])
    }

    /// Lane cells from which a robot can turn in to a place.
    fn near(&self, place: &Place, passage: &Passage) -> Vec<usize> {
        let limit = passage.width_m / 2.0 + REACH_IN_M;
        let r = place.area.bounding_rect();
        let cells = |axis: usize, n: usize| {
            let low = (r.min[axis] - limit - self.origin[axis]) / self.cell_m;
            let high = (r.max[axis] + limit - self.origin[axis]) / self.cell_m;
            low.floor().clamp(0.0, n as f64) as usize..high.ceil().clamp(0.0, n as f64) as usize
        };
        let mut near = Vec::new();
        for iy in cells(1, self.ny) {
            for ix in cells(0, self.nx) {
                let i = iy * self.nx + ix;
                if self.fits(i, passage) && distance_to(&place.area, self.center(i)) <= limit {
                    near.push(i);
                }
            }
        }
        near
    }

    fn between(&self, from: &Place, to: &Place, passage: &Passage) -> Option<Vec<P2>> {
        // A robot turns in square to a side, never to a corner. That is only
        // safe where the station itself is the nearest thing: then the whole
        // straight bit has as much room as the lane had.
        let beside = |place: &Place| {
            let [long, wide] = place.area.half;
            let faces = |along: f64, half: f64| along.abs() <= half - (0.4 * half).min(0.3);
            let mut cells = self.near(place, passage);
            cells.retain(|i| {
                let p = self.center(*i);
                let q = place.area.local(p);
                (faces(q[0], long) || faces(q[1], wide) && wide > 0.0)
                    && distance_to(&place.area, p) <= f64::from(self.free_m[*i]) + 3.0 * self.cell_m
            });
            cells
        };
        self.chain(&beside(from), &beside(to), passage)
    }

    fn chain(&self, starts: &[usize], goals: &[usize], passage: &Passage) -> Option<Vec<P2>> {
        let cells = self.search(starts, goals, passage)?;
        let points: Vec<P2> = cells.into_iter().map(|i| self.center(i)).collect();
        Some(self.straighten(&points, passage))
    }

    /// Cheapest chain of cells from any start to any goal. Narrow floor costs
    /// more than its length, so a wide aisle wins over a slightly shorter squeeze.
    fn search(&self, starts: &[usize], goals: &[usize], passage: &Passage) -> Option<Vec<usize>> {
        const UNSEEN: u32 = u32::MAX;
        let mut is_goal = vec![false; self.free_m.len()];
        let mut middle = [0.0; 2];
        for &g in goals {
            is_goal[g] = true;
            let p = self.center(g);
            middle = [
                middle[0] + p[0] / goals.len() as f64,
                middle[1] + p[1] / goals.len() as f64,
            ];
        }
        let spread = goals
            .iter()
            .map(|g| dist(self.center(*g), middle))
            .fold(0.0, f64::max);
        let guess = |i: usize| (dist(self.center(i), middle) - spread).max(0.0);
        let micro = |m: f64| (m * 1e6) as u64;

        let mut cost = vec![u64::MAX; self.free_m.len()];
        let mut from = vec![UNSEEN; self.free_m.len()];
        let mut queue = BinaryHeap::new();
        for &s in starts {
            cost[s] = 0;
            queue.push(Reverse((micro(guess(s)), s)));
        }
        while let Some(Reverse((_, i))) = queue.pop() {
            if is_goal[i] {
                let mut chain = vec![i];
                let mut at = i;
                while from[at] != UNSEEN {
                    at = from[at] as usize;
                    chain.push(at);
                }
                chain.reverse();
                return Some(chain);
            }
            for (j, step) in self.neighbours(i) {
                if !self.fits(j, passage) {
                    continue;
                }
                let squeeze = (1.0 - f64::from(self.free_m[j]) / ROOMY_M).max(0.0);
                let next = cost[i] + micro(step * (1.0 + 3.0 * squeeze * squeeze));
                if next < cost[j] {
                    cost[j] = next;
                    from[j] = i as u32;
                    queue.push(Reverse((next + micro(guess(j)), j)));
                }
            }
        }
        None
    }

    /// Pulls the chain straight wherever a straight line keeps the room that
    /// the chain had.
    fn straighten(&self, points: &[P2], passage: &Passage) -> Vec<P2> {
        let slack = self.cell_m;
        let room: Vec<f64> = points.iter().map(|p| self.clearance_at(*p)).collect();
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(&p) = points.get(at) {
            out.push(p);
            let mut next = at + 1;
            let mut least = room[at];
            for k in at + 1..points.len() {
                least = least.min(room[k]);
                let keep = (least - slack).max(passage.width_m / 2.0);
                if self.line_is_clear(p, points[k], keep, passage) {
                    next = k;
                } else if k > next + 40 {
                    break;
                }
            }
            at = next;
        }
        out
    }

    fn line_is_clear(&self, a: P2, b: P2, room_m: f64, passage: &Passage) -> bool {
        self.samples(a, b).into_iter().all(|p| {
            self.index(p)
                .is_some_and(|i| self.fits(i, passage) && f64::from(self.free_m[i]) >= room_m)
        })
    }

    fn samples(&self, a: P2, b: P2) -> Vec<P2> {
        let n = (dist(a, b) / (0.5 * self.cell_m)).ceil().max(1.0) as usize;
        (0..=n).map(|i| lerp(a, b, i as f64 / n as f64)).collect()
    }

    fn describe(&self, from: &Place, to: &Place, lane: Vec<P2>, body_m: f64) -> Route {
        let dock = |place: &Place, lane_end: Option<&P2>| {
            lane_end.map(|e| {
                let wall = nearest_point(&place.area, *e);
                let d = dist(wall, *e);
                let stop = (body_m / 2.0 + DOCK_GAP_M).min(d);
                lerp(wall, *e, stop / d.max(1e-9))
            })
        };
        let (first, last) = (dock(from, lane.first()), dock(to, lane.last()));
        let legs = || lane.windows(2).map(|w| (w[0], w[1]));
        let min_width_m = legs()
            .flat_map(|(a, b)| self.samples(a, b))
            .chain(lane.iter().copied())
            .map(|p| self.width_at(p))
            .fold(f64::INFINITY, f64::min);
        let narrowest_gap = self
            .gaps
            .iter()
            .filter(|g| g.lower_m <= min_width_m + 2.0 * self.cell_m)
            .filter(|g| legs().any(|(a, b)| crosses(a, b, g.a, g.b)))
            .min_by(|x, y| x.lower_m.total_cmp(&y.lower_m))
            .map(|g| g.id.clone());
        let points: Vec<P2> = first.into_iter().chain(lane).chain(last).collect();
        Route {
            from: from.id.clone(),
            to: to.id.clone(),
            length_m: points.windows(2).map(|w| dist(w[0], w[1])).sum(),
            min_width_m,
            narrowest_gap,
            min_rssi_dbm: None,
            points,
        }
    }
}

pub(crate) fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub(crate) fn lerp(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Distance from a point to a rectangle. 0 inside it.
pub(crate) fn distance_to(o: &Obb, p: P2) -> f64 {
    let q = o.local(p);
    (q[0].abs() - o.half[0])
        .max(0.0)
        .hypot((q[1].abs() - o.half[1]).max(0.0))
}

/// Point of a rectangle nearest to a point outside it.
fn nearest_point(o: &Obb, p: P2) -> P2 {
    let q = o.local(p);
    o.at(
        q[0].clamp(-o.half[0], o.half[0]),
        q[1].clamp(-o.half[1], o.half[1]),
    )
}

/// Whether two segments cross or touch.
fn crosses(a: P2, b: P2, c: P2, d: P2) -> bool {
    let side = |p: P2, q: P2, r: P2| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    side(a, b, c) * side(a, b, d) <= 0.0 && side(c, d, a) * side(c, d, b) <= 0.0
}

/// Distance from every cell to the edge of the nearest blocked cell or the edge
/// of the map, in cells. 0 for blocked cells. Exact, in one pass per row and
/// column (Felzenszwalb and Huttenlocher).
fn free_radius(open: &[bool], nx: usize, ny: usize) -> Vec<f64> {
    let far = (nx + ny) as f64;
    let mut sq: Vec<f64> = open
        .iter()
        .map(|o| if *o { far * far } else { 0.0 })
        .collect();
    let mut line = Vec::new();
    for y in 0..ny {
        line.clear();
        line.extend_from_slice(&sq[y * nx..(y + 1) * nx]);
        for (x, v) in squared_distance(&line).into_iter().enumerate() {
            sq[y * nx + x] = v;
        }
    }
    for x in 0..nx {
        line.clear();
        line.extend((0..ny).map(|y| sq[y * nx + x]));
        for (y, v) in squared_distance(&line).into_iter().enumerate() {
            sq[y * nx + x] = v;
        }
    }
    (0..nx * ny)
        .map(|i| {
            let (x, y) = (i % nx, i / nx);
            let edge = x.min(nx - 1 - x).min(y).min(ny - 1 - y) as f64 + 0.5;
            (sq[i].sqrt() - 0.5).max(0.0).min(edge)
        })
        .collect()
}

/// Lower envelope of the parabolas `f[i] + (x - i)²`.
fn squared_distance(f: &[f64]) -> Vec<f64> {
    let meet = |p: usize, q: usize| {
        let (pf, qf) = (p as f64, q as f64);
        ((f[q] + qf * qf) - (f[p] + pf * pf)) / (2.0 * (qf - pf))
    };
    let mut hull: Vec<(usize, f64)> = Vec::new();
    for q in 0..f.len() {
        let mut start = f64::NEG_INFINITY;
        while let Some(&(p, from)) = hull.last() {
            start = meet(p, q);
            if start > from {
                break;
            }
            hull.pop();
            start = f64::NEG_INFINITY;
        }
        hull.push((q, start));
    }
    let mut k = 0;
    (0..f.len())
        .map(|x| {
            while k + 1 < hull.len() && hull[k + 1].1 < x as f64 {
                k += 1;
            }
            let d = x as f64 - hull[k].0 as f64;
            f[hull[k].0] + d * d
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_radius_matches_a_brute_force_search() {
        let (nx, ny) = (23, 17);
        let mut rng = site_scan::math::Rng::new(7);
        let open: Vec<bool> = (0..nx * ny).map(|_| rng.uniform() > 0.06).collect();
        let got = free_radius(&open, nx, ny);
        for (i, got) in got.iter().enumerate() {
            let (x, y) = ((i % nx) as f64, (i / nx) as f64);
            let nearest = (0..nx * ny)
                .filter(|j| !open[*j])
                .map(|j| (x - (j % nx) as f64).hypot(y - (j / nx) as f64))
                .fold(f64::INFINITY, f64::min);
            let edge = x.min(nx as f64 - 1.0 - x).min(y).min(ny as f64 - 1.0 - y) + 0.5;
            let want = (nearest - 0.5).max(0.0).min(edge);
            assert!((got - want).abs() < 1e-9, "{i}: {got} vs {want}");
        }
    }
}
