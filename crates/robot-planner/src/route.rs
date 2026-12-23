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

use crate::chargers::between;
use crate::types::{Proposal, Route};

type P2 = [f64; 2];

/// Distance kept from wet machines by robots that are not splash-proof, metres.
/// An assumption, the same as for chargers.
pub const WET_ZONE_M: f64 = 2.0;
/// How far a robot may leave the lane for the last straight bit to a station,
/// beyond half the lane width.
const REACH_IN_M: f64 = 0.5;
/// Space left between the nose of a docked robot and the first thing in front of
/// it, metres. That is the station, or whatever the scan saw sticking out of it.
pub const DOCK_GAP_M: f64 = 0.05;
/// Free floor on each side of a robot that pulls in, metres.
const DOCK_SIDE_M: f64 = 0.05;
/// A robot whose nose stays further off than this is not at the station, metres.
/// A scan shows edges up to a hand wide, so it may not be much less.
const AT_STATION_M: f64 = 0.25;
/// Bends sharper than this are turned standing still, radians.
pub const SHARP_RAD: f64 = 0.35;
/// Room between two robots that turn at different stops, metres.
const BETWEEN_STOPS_M: f64 = 0.3;
/// Floor in front of a door that robots with another errand keep clear, metres.
pub const DOOR_FREE_M: f64 = 1.5;
/// What a place to stop should offer for the sake of others: room beside the stops
/// of other jobs, off their lanes, and away from doors.
const WISHES: usize = 3;
/// How far the bend of a lane may be moved to where a robot can turn, metres.
const MOVE_BEND_M: f64 = 1.5;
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
    /// Length of the robot or its load, whichever is longer. It decides where the
    /// robot stops at a station and where it has room to turn. 0 when nobody
    /// knows it: then the room to turn is not checked.
    #[cfg_attr(feature = "serde", serde(default))]
    pub long_m: f64,
    /// Stay [`WET_ZONE_M`] away from wet machines.
    pub avoid_wet: bool,
}

impl Passage {
    pub fn new(width_m: f64, body_m: f64) -> Self {
        Self {
            width_m,
            body_m,
            long_m: 0.0,
            avoid_wet: false,
        }
    }

    /// The same for a robot of this length.
    #[must_use]
    pub fn with_length(self, long_m: f64) -> Self {
        Self { long_m, ..self }
    }

    /// Radius of the circle the robot sweeps when it turns on the spot. 0 when
    /// its length is not known.
    pub fn sweep_m(&self) -> f64 {
        if self.long_m > 0.0 {
            self.long_m.hypot(self.body_m) / 2.0
        } else {
            0.0
        }
    }

    /// Length from nose to tail. A robot of unknown length counts as square.
    fn nose_to_tail_m(&self) -> f64 {
        if self.long_m > 0.0 {
            self.long_m
        } else {
            self.body_m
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

/// Floor a robot needs at one end of its job.
#[derive(Debug, Clone, Copy)]
struct Stand {
    /// It turns here, in a circle of this radius.
    lane: P2,
    sweep_m: f64,
    /// It pulls in over this floor.
    strip: Obb,
}

impl Stand {
    fn new(lane: P2, stop: P2, passage: &Passage) -> Self {
        let yaw = (stop[1] - lane[1]).atan2(stop[0] - lane[0]);
        Self {
            lane,
            sweep_m: passage.sweep_m(),
            strip: Obb {
                center: lerp(lane, stop, 0.5),
                half: [
                    (dist(lane, stop) + passage.nose_to_tail_m()) / 2.0,
                    passage.body_m / 2.0,
                ],
                yaw,
            },
        }
    }

    /// Whether two robots can come, load and go here without waiting for each other.
    fn is_apart(&self, other: &Self) -> bool {
        let clear =
            |a: &Self, b: &Self| distance_to(&a.strip, b.lane) >= b.sweep_m + BETWEEN_STOPS_M;
        dist(self.lane, other.lane) >= self.sweep_m + other.sweep_m + BETWEEN_STOPS_M
            && clear(self, other)
            && clear(other, self)
            && between(&self.strip, &other.strip) >= BETWEEN_STOPS_M
    }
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
    /// Where robots on each of the other jobs load and unload.
    stops: Vec<[Stand; 2]>,
    /// Lanes that robots drive with nothing on board, and half of their width.
    traffic: Vec<(Vec<P2>, f64)>,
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
            stops: Vec::new(),
            traffic: Vec::new(),
        }
    }

    /// The same floor, with robots on another job loading at both ends of `route`.
    /// Routes worked out after that pull in somewhere else along a station, as far
    /// as it is long enough. Two jobs at one spot make robots queue.
    #[must_use]
    pub fn with_stops_of(mut self, route: &Route, passage: &Passage) -> Self {
        let p = &route.points;
        if let (Some([a, b]), [first, .., last]) = (ends_of_lane(p), p.as_slice()) {
            let stand = |lane, stop| Stand::new(lane, stop, passage);
            self.stops.push([stand(a, *first), stand(b, *last)]);
        }
        self
    }

    /// The same floor, with the way back of the robots on `route` as well, and the
    /// ways between it and the jobs before it. A robot that loads on such a lane
    /// keeps all others waiting, so later routes stop beside it if they can.
    #[must_use]
    pub(crate) fn with_traffic_of(mut self, route: &Route, passages: &[Passage]) -> Self {
        let (Some([first, last]), Some(widest)) = (ends_of_lane(&route.points), passages.first())
        else {
            return self;
        };
        let others = self.stops.iter().map(|ends| ends.map(|s| s.lane));
        let runs = others.flat_map(|[start, end]| [[last, start], [end, first]]);
        let runs = runs.chain([[last, first]]);
        let way = |[from, to]: [P2; 2]| passages.iter().find_map(|p| self.path(from, to, p));
        let lanes: Vec<Vec<P2>> = runs.filter_map(way).collect();
        let half = widest.body_m / 2.0;
        self.traffic.extend(lanes.into_iter().map(|l| (l, half)));
        self.with_stops_of(route, widest)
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
    /// the straight docking moves, checked against the floor the scan saw; all the
    /// rest offers the full width, and room to turn wherever the robot has to.
    ///
    /// # Errors
    /// When an id is unknown, or the widest way is too narrow.
    pub fn route(&self, from: &str, to: &str, passage: &Passage) -> Result<Route, RouteError> {
        let (a, b) = (self.place(from)?, self.place(to)?);
        let docks = [self.docks(a, passage), self.docks(b, passage)];
        if let Some(points) = self.between(&docks, passage) {
            return Ok(self.describe(a, b, points));
        }
        let widest = self.widest(from, to, passage.body_m, passage.avoid_wet)?;
        if widest.min_width_m < passage.width_m {
            return Err(RouteError::TooNarrow {
                need_m: passage.width_m,
                have_m: widest.min_width_m,
                place: widest.narrowest_gap.and_then(|id| self.gap_label(&id)),
            });
        }
        // The lanes are wide enough. It is the turning that fails.
        let cramped = [a, b]
            .into_iter()
            .zip(&docks)
            .find(|(_, d)| self.lane_ends(d, passage, 0).is_empty())
            .map(|(place, _)| place);
        let need_m = 2.0 * passage.sweep_m();
        let have_m = cramped.map_or(widest.min_width_m, |p| self.widest_beside(p, passage));
        Err(RouteError::TooNarrow {
            need_m,
            have_m: have_m.min(need_m - 0.01),
            place: Some(match cramped {
                Some(p) => format!("the place to turn in front of {}", p.label),
                None => "a bend on the way, where it has to turn".to_string(),
            }),
        })
    }

    /// The route for the first of these passages that there is one for.
    ///
    /// # Errors
    /// What is wrong with the last of them.
    pub fn first_route(
        &self,
        from: &str,
        to: &str,
        passages: &[Passage],
    ) -> Result<Route, RouteError> {
        let mut found = Err(RouteError::NoWay {
            from: from.to_string(),
            to: to.to_string(),
        });
        for passage in passages {
            found = self.route(from, to, passage);
            if found.is_ok() {
                break;
            }
        }
        found
    }

    pub(crate) fn has_way(&self, from: &str, to: &str, passage: &Passage) -> bool {
        match (self.place(from), self.place(to)) {
            (Ok(a), Ok(b)) => {
                let docks = [self.docks(a, passage), self.docks(b, passage)];
                self.between(&docks, passage).is_some()
            }
            _ => false,
        }
    }

    /// The route with the most room at its narrowest place, for a robot body of
    /// `body_m`. Room to turn is not looked at.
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
        let (mut low, mut high) = (2.0 * self.cell_m, 12.0);
        let passage = |width_m: f64| Passage {
            avoid_wet,
            ..Passage::new(width_m, body_m)
        };
        let docks = [self.docks(a, &passage(high)), self.docks(b, &passage(high))];
        let between = |width_m: f64| {
            let passage = passage(width_m);
            let ends = docks.each_ref().map(|d| self.lane_ends(d, &passage, 0));
            self.join(&docks, &ends, &passage)
        };
        let Some(mut best) = between(low) else {
            return Err(RouteError::NoWay {
                from: a.label.clone(),
                to: b.label.clone(),
            });
        };
        while high - low > 0.01 {
            let mid = (low + high) / 2.0;
            match between(mid) {
                Some(points) => (low, best) = (mid, points),
                None => high = mid,
            }
        }
        Ok(self.describe(a, b, best))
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

    /// Way a robot can really drive from one point to another: its body fits all
    /// along, and it has room to turn where the way bends.
    pub fn way(&self, from: P2, to: P2, passage: &Passage) -> Option<Vec<P2>> {
        self.way_ahead(from, to, passage).or_else(|| {
            // Bends are given room one after the other, so the search can fail in one
            // direction only. A robot that turns on the spot can drive any way back.
            let mut back = self.way_ahead(to, from, passage)?;
            back.reverse();
            Some(back)
        })
    }

    fn way_ahead(&self, from: P2, to: P2, passage: &Passage) -> Option<Vec<P2>> {
        let points = self.roomy_bends(self.path(from, to, passage)?, passage)?;
        let half = passage.body_m / 2.0 + 0.02;
        let fits = |w: &[P2]| {
            let mut line = self.samples(w[0], w[1]).into_iter();
            line.all(|p| self.clearance_at(p) >= half)
        };
        points.windows(2).all(fits).then_some(points)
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
        self.near_within(place, lane_end_limit_m(passage), passage)
    }

    fn near_within(&self, place: &Place, limit: f64, passage: &Passage) -> Vec<usize> {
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

    /// Cells where the lane may end: the robot has room to turn there, and from
    /// there it can pull in straight, square to a side and never to a corner.
    /// Of all the [`WISHES`], the first so many count where some cell grants them.
    fn lane_ends(&self, docks: &Docks, passage: &Passage, wishes: usize) -> Vec<usize> {
        let area = &docks.place.area;
        let [long, wide] = area.half;
        let faces = |along: f64, half: f64| along.abs() <= half - (0.4 * half).min(0.3);
        let mut cells = self.near(&docks.place, passage);
        cells.retain(|i| {
            let p = self.center(*i);
            let q = area.local(p);
            let free = f64::from(self.free_m[*i]);
            free >= passage.sweep_m()
                && (faces(q[0], long) || faces(q[1], wide) && wide > 0.0)
                // Where the station is the nearest thing, the straight bit has as
                // much room as the lane had.
                && distance_to(area, p) <= free + 3.0 * self.cell_m
                && docks.stop(p).is_some()
        });
        let own = passage.sweep_m() + BETWEEN_STOPS_M;
        let apart = |i: &usize| {
            let p = self.center(*i);
            docks.stop(p).is_some_and(|stop| {
                let here = Stand::new(p, stop, passage);
                self.stops.iter().flatten().all(|s| here.is_apart(s))
            })
        };
        let off_lanes = |i: &usize| {
            let p = self.center(*i);
            self.traffic.iter().all(|(lane, half)| {
                let mut legs = lane.windows(2);
                legs.all(|w| dist_to_line(p, w[0], w[1]) >= half + own)
            })
        };
        // A robot often waits here for the next load. A door has no depth.
        let doors = || self.places.iter().filter(|p| p.area.half[1] == 0.0);
        let off_doors = |i: &usize| {
            let p = self.center(*i);
            let mut others = doors().filter(|d| d.id != docks.place.id);
            others.all(|d| distance_to(&d.area, p) >= passage.sweep_m() + DOOR_FREE_M)
        };
        // The more of these a cell offers the better, in this order.
        let all: [&dyn Fn(&usize) -> bool; WISHES] = [&apart, &off_lanes, &off_doors];
        for wish in &all[..wishes.min(WISHES)] {
            let better: Vec<usize> = cells.iter().copied().filter(wish).collect();
            if !better.is_empty() {
                cells = better;
            }
        }
        cells
    }

    /// Widest circle on the floor in front of a place, metres across.
    fn widest_beside(&self, place: &Place, passage: &Passage) -> f64 {
        let any = Passage::new(2.0 * self.cell_m, passage.body_m);
        let near = self.near_within(place, lane_end_limit_m(passage), &any);
        near.into_iter()
            .map(|i| 2.0 * f64::from(self.free_m[i]))
            .fold(0.0, f64::max)
    }

    /// The way with the best places to stop that has room all along. A place that
    /// is better for the others is of no use when this robot cannot get there.
    fn between(&self, docks: &[Docks; 2], passage: &Passage) -> Option<Vec<P2>> {
        let mut tried: Option<[Vec<usize>; 2]> = None;
        (0..=WISHES).rev().find_map(|wishes| {
            let ends = docks.each_ref().map(|d| self.lane_ends(d, passage, wishes));
            if tried.as_ref() == Some(&ends) {
                return None;
            }
            let way = self.join(docks, &ends, passage);
            tried = Some(ends);
            way
        })
    }

    fn join(
        &self,
        docks: &[Docks; 2],
        ends: &[Vec<usize>; 2],
        passage: &Passage,
    ) -> Option<Vec<P2>> {
        let [from, to] = ends;
        let lane = self.roomy_bends(self.chain(from, to, passage)?, passage)?;
        let first = docks[0].stop(*lane.first()?)?;
        let last = docks[1].stop(*lane.last()?)?;
        Some([first].into_iter().chain(lane).chain([last]).collect())
    }

    fn chain(&self, starts: &[usize], goals: &[usize], passage: &Passage) -> Option<Vec<P2>> {
        let cells = self.search(starts, goals, passage)?;
        let points: Vec<P2> = cells.into_iter().map(|i| self.center(i)).collect();
        Some(self.straighten(&points, passage))
    }

    /// Moves every bend that is too tight for the robot to a place nearby where it
    /// can turn. `None` when there is none: a way that is wide enough for driving
    /// straight on may still have a corner that a long robot does not get round.
    fn roomy_bends(&self, mut points: Vec<P2>, passage: &Passage) -> Option<Vec<P2>> {
        let sweep = passage.sweep_m();
        if sweep <= 0.0 {
            return Some(points);
        }
        for _ in 0..4 {
            let tight = |w: &[P2]| !self.turns_free(w[0], w[1], w[2], passage);
            let Some(i) = points.windows(3).position(tight) else {
                return Some(points);
            };
            for i in i + 1..points.len() - 1 {
                let [a, v, b] = [points[i - 1], points[i], points[i + 1]];
                if self.turns_free(a, v, b, passage) {
                    continue;
                }
                let r = (MOVE_BEND_M / self.cell_m) as i32;
                let mut spots: Vec<P2> = (-r..=r)
                    .flat_map(|x| (-r..=r).map(move |y| (x, y)))
                    .map(|(x, y)| [f64::from(x) * self.cell_m, f64::from(y) * self.cell_m])
                    .map(|d| [v[0] + d[0], v[1] + d[1]])
                    .filter(|p| self.clearance_at(*p) >= sweep.max(passage.width_m / 2.0))
                    .collect();
                let way = |p: &P2| dist(a, *p) + dist(*p, b);
                spots.sort_by(|p, q| way(p).total_cmp(&way(q)));
                let half = passage.body_m / 2.0;
                let open = |p: &P2| {
                    self.line_is_clear(a, *p, half, passage)
                        && self.line_is_clear(*p, b, half, passage)
                };
                points[i] = spots.into_iter().find(open)?;
            }
        }
        None
    }

    /// Whether a robot gets round the bend at `v` without its corners touching
    /// anything. It turns on the spot in a sharp bend, and on the move in others.
    fn turns_free(&self, a: P2, v: P2, b: P2, passage: &Passage) -> bool {
        if self.clearance_at(v) >= passage.sweep_m() || dist(a, v) < 1e-6 || dist(v, b) < 1e-6 {
            return true;
        }
        let heading = |p: P2, q: P2| (q[1] - p[1]).atan2(q[0] - p[0]);
        let (before, after) = (heading(a, v), heading(v, b));
        let turn = crate::kinematics::wrap(after - before);
        if turn.abs() > SHARP_RAD {
            return false;
        }
        // It has turned within the next 0.3 m. Nobody knows how far along that is
        // done, so all headings have to fit at all of these points.
        [0.0, 0.15, 0.3_f64].into_iter().all(|on| {
            let on = on.min(dist(v, b));
            let p = [v[0] + on * after.cos(), v[1] + on * after.sin()];
            [0.0, 0.5, 1.0].into_iter().all(|t| {
                self.is_free(&Obb {
                    center: p,
                    half: [passage.nose_to_tail_m() / 2.0, passage.body_m / 2.0],
                    yaw: before + t * turn,
                })
            })
        })
    }

    /// Whether the edge of a rectangle lies on free floor all the way round.
    pub fn is_free(&self, o: &Obb) -> bool {
        if self.clearance_at(o.center) >= o.half[0].hypot(o.half[1]) {
            return true;
        }
        let c = o.corners();
        (0..4).all(|i| {
            let mut edge = self.samples(c[i], c[(i + 1) % 4]).into_iter();
            edge.all(|p| self.clearance_at(p) > 0.0)
        })
    }

    /// Works out how far in a robot can pull at every point along a place.
    fn docks(&self, place: &Place, passage: &Passage) -> Docks {
        let step = self.cell_m / 2.0;
        let rows = (lane_end_limit_m(passage) / step).ceil() as usize + 1;
        let beside = ((passage.body_m / 2.0 + DOCK_SIDE_M) / step).ceil() as usize;
        let area = place.area;
        let sides = [(1, 1.0), (1, -1.0), (0, 1.0), (0, -1.0)].map(|(out, sign)| {
            let along = area.half[1 - out];
            let columns = (2.0 * along / step).ceil() as usize + 1;
            let mut blocked = vec![0u16; rows * columns];
            let mut so_far = vec![0u16; columns];
            for row in 0..rows {
                let off = sign * (area.half[out] + (row as f64 + 0.5) * step);
                // How many blocked points there are up to each one of this row.
                let mut sum = 0u32;
                let sums: Vec<u32> = (0..columns + 2 * beside)
                    .map(|i| {
                        let t = (i as f64 - beside as f64) * step - along;
                        let p = if out == 1 {
                            area.at(t, off)
                        } else {
                            area.at(off, t)
                        };
                        sum += u32::from(self.clearance_at(p) <= 0.0);
                        sum
                    })
                    .collect();
                for (c, last) in so_far.iter_mut().enumerate() {
                    let before = c.checked_sub(1).map_or(0, |i| sums[i]);
                    if sums[c + 2 * beside] > before {
                        *last = row as u16 + 1;
                    }
                    blocked[row * columns + c] = *last;
                }
            }
            DockSide { columns, blocked }
        });
        Docks {
            place: place.clone(),
            half_m: passage.nose_to_tail_m() / 2.0,
            any_length: passage.long_m <= 0.0,
            step_m: step,
            sides,
        }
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

    /// `points` begin and end with the stop at a place.
    fn describe(&self, from: &Place, to: &Place, points: Vec<P2>) -> Route {
        let lane = &points[1..points.len() - 1];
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

/// Where the lane between two stops begins and ends. The points of a route begin
/// and end with the stops themselves.
pub(crate) fn ends_of_lane(points: &[P2]) -> Option<[P2; 2]> {
    let lane = points.get(1..points.len().checked_sub(1)?)?;
    Some([*lane.first()?, *lane.last()?])
}

/// Furthest from a place that a lane may end, metres.
fn lane_end_limit_m(passage: &Passage) -> f64 {
    passage.sweep_m().max(passage.width_m / 2.0) + REACH_IN_M
}

/// Where a robot can pull in to one place.
struct Docks {
    place: Place,
    /// Half the length of the robot.
    half_m: f64,
    /// Nobody knows how long the robot is, so it stops as far in as the lane lets it.
    any_length: bool,
    step_m: f64,
    /// Left and right of the long axis, then the two ends.
    sides: [DockSide; 4],
}

/// The floor in front of one side of a place, in half cells: rows going out from
/// the side, columns along it.
struct DockSide {
    columns: usize,
    /// For a robot that comes in from this row, in the middle of this column: how
    /// many rows next to the place it has to stay out of, because something is
    /// there.
    blocked: Vec<u16>,
}

impl Docks {
    /// Where the middle of the robot stops when it pulls in straight from a point
    /// of the lane. `None` when it does not get to the place from there.
    fn stop(&self, from: P2) -> Option<P2> {
        let area = &self.place.area;
        let q = area.local(from);
        let out = usize::from(q[0].abs() <= area.half[0]);
        let (along, off) = (q[1 - out], q[out]);
        let side = &self.sides[2 * (1 - out) + usize::from(off < 0.0)];
        let far = off.abs() - area.half[out];
        let index = |v: f64| (v >= 0.0).then_some(v as usize);
        let row = index(far / self.step_m)?;
        let column = index(((along + area.half[1 - out]) / self.step_m).round())?;
        if column >= side.columns {
            return None;
        }
        let blocked = side.blocked.get(row * side.columns + column)?;
        let nose = f64::from(*blocked) * self.step_m + DOCK_GAP_M;
        let mut middle = nose + self.half_m;
        if self.any_length {
            middle = middle.min(far);
        } else if nose > AT_STATION_M || middle > far {
            return None;
        }
        let at = off.signum() * (area.half[out] + middle);
        Some(if out == 1 {
            area.at(along, at)
        } else {
            area.at(at, along)
        })
    }
}

pub(crate) fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub(crate) fn lerp(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Distance from a point to a straight line between two others.
fn dist_to_line(p: P2, a: P2, b: P2) -> f64 {
    let along = [b[0] - a[0], b[1] - a[1]];
    let len2 = along[0] * along[0] + along[1] * along[1];
    let t = ((p[0] - a[0]) * along[0] + (p[1] - a[1]) * along[1]) / len2.max(1e-12);
    dist(p, lerp(a, b, t.clamp(0.0, 1.0)))
}

/// Distance from a point to a rectangle. 0 inside it.
pub(crate) fn distance_to(o: &Obb, p: P2) -> f64 {
    let q = o.local(p);
    (q[0].abs() - o.half[0])
        .max(0.0)
        .hypot((q[1].abs() - o.half[1]).max(0.0))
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
