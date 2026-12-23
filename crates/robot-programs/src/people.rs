//! People walking about in the simulated hall.
//!
//! They walk from station to station and stand there for a while. Somebody who
//! walks goes round a robot. Somebody who stands does not look out for one.

use std::collections::BTreeMap;

use robot_planner::route::{Passage, RouteMap};
use site_scan::math::Rng;
use site_scan::types::{Obb, Station, StationKind};

use crate::context::{P2, World, dist, samples};
use crate::drive::distance_to;
use crate::grid::{Window, find_way};

/// Half the shoulder width of a person, metres.
pub const PERSON_RADIUS_M: f64 = 0.25;
/// Distance a walking person keeps from a robot that stands, and from one that
/// moves, metres. People squeeze past a parked robot.
const KEEPS_M: [f64; 2] = [0.03, 0.3];
const WALK_M_S: [f64; 2] = [1.0, 1.6];
const STAND_S: [f64; 2] = [10.0, 90.0];
/// Distance from a place where robots stop to one where people work, metres.
const DOCK_BERTH_M: f64 = 1.2;
/// Places people walk between. More would only cost time.
const MOST_PLACES: usize = 8;
/// Somebody whose way stays shut goes somewhere else after this long, seconds.
const PATIENCE_S: f64 = 8.0;
/// Time between two looks for a way round a robot, seconds.
const RETHINK_S: f64 = 0.5;
/// Points of the way that people look at in advance, 10 cm each.
const LOOK_AHEAD: usize = 8;
/// Robots further away than this do not matter to somebody on foot, metres.
const IN_SIGHT_M: f64 = 8.0;
/// Floor somebody looks at for a way round a robot.
const AROUND: Window = Window {
    step_m: 0.1,
    half: [35, 35],
};
/// Floor a person needs to walk.
const NEED: Passage = Passage {
    width_m: 2.0 * PERSON_RADIUS_M,
    body_m: 2.0 * PERSON_RADIUS_M,
    avoid_wet: false,
};

#[derive(Debug, Clone)]
struct Person {
    at: P2,
    speed: f64,
    /// A point every 10 cm, and the one they are heading for.
    way: Vec<P2>,
    next: usize,
    /// Place they stand at or walk to.
    place: usize,
    stand_s: f64,
    stuck_s: f64,
    rethink_s: f64,
}

pub(crate) struct Crowd {
    people: Vec<Person>,
    /// Where somebody stands at each station.
    places: Vec<P2>,
    ways: BTreeMap<(usize, usize), Option<Vec<P2>>>,
    rng: Rng,
}

impl Crowd {
    /// `docks` are places where robots stop. People work beside those, not on them.
    pub fn new(world: &World, count: usize, seed: u64, docks: &[P2]) -> Self {
        let mut rng = Rng::new(seed);
        let l = world.layout.layout();
        let work = |s: &&Station| !matches!(s.kind, StationKind::PalletSpot | StationKind::Tank);
        let mut areas: Vec<Obb> = l
            .stations
            .iter()
            .filter(work)
            .map(|s| s.footprint)
            .collect();
        areas.extend(l.doors.iter().map(|d| Obb {
            center: [(d.a[0] + d.b[0]) / 2.0, (d.a[1] + d.b[1]) / 2.0],
            half: [dist(d.a, d.b) / 2.0, 0.0],
            yaw: (d.b[1] - d.a[1]).atan2(d.b[0] - d.a[0]),
        }));
        while areas.len() > MOST_PLACES {
            areas.remove(rng.below(areas.len()));
        }
        let away = |p: P2| {
            docks
                .iter()
                .map(|d| dist(*d, p))
                .fold(f64::INFINITY, f64::min)
        };
        let places: Vec<P2> = areas
            .iter()
            .filter_map(|a| {
                let beside = around(a);
                let mut free = beside.filter(|p| world.map.clearance_at(*p) >= PERSON_RADIUS_M);
                let first = free.next()?;
                Some(free.fold(first, |best, p| {
                    // Far enough is good enough.
                    let gain = away(p).min(DOCK_BERTH_M) > away(best).min(DOCK_BERTH_M);
                    if gain { p } else { best }
                }))
            })
            .collect();
        let mut crowd = Self {
            people: Vec::new(),
            places,
            ways: BTreeMap::new(),
            rng,
        };
        // Nobody can walk about in a hall with a single place to go to.
        let count = if crowd.places.len() < 2 { 0 } else { count };
        for _ in 0..count {
            let place = crowd.rng.below(crowd.places.len());
            let person = Person {
                at: crowd.places[place],
                speed: between(&mut crowd.rng, WALK_M_S),
                way: Vec::new(),
                next: 0,
                place,
                stand_s: between(&mut crowd.rng, STAND_S),
                stuck_s: 0.0,
                rethink_s: 0.0,
            };
            crowd.people.push(person);
        }
        crowd
    }

    /// Whether nobody works right here.
    pub fn leaves_free(&self, p: P2, radius_m: f64) -> bool {
        let clear = radius_m + PERSON_RADIUS_M + KEEPS_M[1];
        self.places.iter().all(|q| dist(p, *q) > clear)
    }

    pub fn positions(&self) -> impl Iterator<Item = P2> + '_ {
        self.people.iter().map(|p| p.at)
    }

    /// Sends somebody on their way to another place.
    fn set_off(&mut self, i: usize, map: &RouteMap) {
        let (from, at) = (self.people[i].place, self.people[i].at);
        let to = (from + 1 + self.rng.below(self.places.len() - 1)) % self.places.len();
        let (start, goal) = (self.places[from], self.places[to]);
        let way = if dist(at, start) < 0.01 {
            let known = self.ways.entry((from, to));
            known.or_insert_with(|| walk(map, start, goal)).clone()
        } else {
            walk(map, at, goal)
        };
        let p = &mut self.people[i];
        p.stuck_s = 0.0;
        match way {
            Some(way) => (p.place, p.way, p.next) = (to, way, 0),
            None => p.stand_s = 5.0,
        }
    }

    /// Sends somebody whose way a robot has shut to a place they can get to.
    fn turn_back(&mut self, i: usize, map: &RouteMap, robots: &[Obb]) {
        let at = self.people[i].at;
        let near = |p: P2, far_m: f64| robots.iter().any(|o| distance_to(o, p) < far_m);
        let close = robots.iter().filter(|o| distance_to(o, at) < 4.0);
        let map = close.fold(map.clone(), |m, o| m.with_obstacle(o));
        let first = self.rng.below(self.places.len());
        let found = (0..self.places.len())
            .map(|k| (first + k) % self.places.len())
            .filter(|to| !near(self.places[*to], 1.0) && dist(self.places[*to], at) > 1.0)
            .take(3)
            .find_map(|to| Some((to, walk(&map, at, self.places[to])?)));
        let p = &mut self.people[i];
        p.stuck_s = 0.0;
        match found {
            Some((to, way)) => (p.place, p.way, p.next) = (to, way, 0),
            None => p.stand_s = 5.0,
        }
    }

    /// Moves everybody by one time step. `robots` holds each robot's footprint
    /// and the way it moves, in metres per second.
    pub fn step(&mut self, dt: f64, map: &RouteMap, robots: &[(Obb, P2)]) {
        // Nobody walks right in front of a robot that is coming.
        let all: Vec<(Obb, Obb)> = robots.iter().map(|(o, v)| (*o, ahead_of(o, *v))).collect();
        let keep = PERSON_RADIUS_M + KEEPS_M[0];
        for i in 0..self.people.len() {
            if self.people[i].stand_s > 0.0 {
                self.people[i].stand_s -= dt;
                if self.people[i].stand_s <= 0.0 {
                    self.set_off(i, map);
                }
                continue;
            }
            // Only the robots they can see matter, and mostly there are none.
            let at = self.people[i].at;
            let close = || all.iter().filter(|(o, _)| dist(o.center, at) < IN_SIGHT_M);
            let (bodies, avoid): (Vec<Obb>, Vec<Obb>) = close().copied().unzip();
            let least = |all: &[Obb], q: P2| {
                let to = all.iter().map(|o| distance_to(o, q));
                to.fold(f64::INFINITY, f64::min)
            };
            let near = |q: P2| least(&avoid, q);
            let touch = |q: P2| least(&bodies, q);
            // Somebody a robot has come close to may still walk away from it.
            let may_go = |at: P2, q: P2| near(q) > keep || touch(q) >= touch(at).max(1e-3);
            let p = &mut self.people[i];
            p.rethink_s -= dt;
            let ahead = |p: &Person| {
                let end = (p.next + LOOK_AHEAD).min(p.way.len());
                p.way[p.next.min(end)..end].iter().any(|q| near(*q) <= keep)
            };
            if p.rethink_s <= 0.0 && ahead(p) {
                p.rethink_s = RETHINK_S;
                if let Some((round, back_at)) = detour(p.at, &p.way[p.next..], map, &near, &may_go)
                {
                    let rest = p.next + back_at;
                    p.way = round.into_iter().chain(p.way.drain(rest..)).collect();
                    p.next = 0;
                }
            }
            let mut left = p.speed * dt;
            let mut to = p.at;
            let mut next = p.next;
            while let Some(q) = p.way.get(next).filter(|_| left > 0.0) {
                let d = dist(to, *q);
                if d > left {
                    let t = left / d;
                    to = [to[0] + (q[0] - to[0]) * t, to[1] + (q[1] - to[1]) * t];
                } else {
                    (to, next) = (*q, next + 1);
                }
                left -= d;
            }
            if may_go(p.at, to) {
                (p.at, p.next, p.stuck_s) = (to, next, 0.0);
            } else {
                p.stuck_s += dt;
            }
            if p.next >= p.way.len() {
                p.stand_s = between(&mut self.rng, STAND_S);
            } else if p.stuck_s > PATIENCE_S {
                let zones: Vec<Obb> = all.iter().map(|(_, zone)| *zone).collect();
                self.turn_back(i, map, &zones);
            }
        }
    }
}

/// Points 35 cm off the sides of a rectangle, every 30 cm.
fn around(o: &Obb) -> impl Iterator<Item = P2> + use<> {
    let o = *o;
    let [l, w] = o.half;
    let sides = [
        ([0.0, 1.0], l, w),
        ([0.0, -1.0], l, w),
        ([1.0, 0.0], w, l),
        ([-1.0, 0.0], w, l),
    ];
    sides.into_iter().flat_map(move |([x, y], along, out)| {
        let n = (along / 0.15).floor().max(1.0) as i32;
        (0..=n).map(move |i| {
            // From the middle outwards, left and right in turn.
            let step = f64::from((i + 1) / 2) * if i % 2 == 0 { 0.3 } else { -0.3 };
            let t = step.clamp(-along, along);
            let d = out + 0.35;
            if x == 0.0 {
                o.at(t, y * d)
            } else {
                o.at(x * d, t)
            }
        })
    })
}

fn between(rng: &mut Rng, [low, high]: [f64; 2]) -> f64 {
    low + (high - low) * rng.uniform()
}

/// A way on foot, as a point every 10 cm.
fn walk(map: &RouteMap, from: P2, to: P2) -> Option<Vec<P2>> {
    let points = map.path(from, to, &NEED)?;
    let lines = points.windows(2);
    Some(lines.flat_map(|w| samples(w[0], w[1], 0.1)).collect())
}

/// Way round the robots that stand on somebody's way, and the point of `way`
/// where it joins it again. Looks no further than a few metres.
fn detour(
    at: P2,
    way: &[P2],
    map: &RouteMap,
    near: &impl Fn(P2) -> f64,
    may_go: &impl Fn(P2, P2) -> bool,
) -> Option<(Vec<P2>, usize)> {
    let keep = PERSON_RADIUS_M + KEEPS_M[0];
    // First point after the robot from which the way is clear again.
    let shut = way.iter().position(|p| near(*p) <= keep)?;
    let clear = way[shut..].iter().position(|p| near(*p) > keep + 0.1)? + shut;
    let open = |p: P2| map.clearance_at(p) >= PERSON_RADIUS_M - 0.03 && may_go(at, p);
    let round = find_way(at, way[clear], AROUND, &open)?;
    Some((round, clear + 1))
}

/// A footprint stretched forward over the floor the robot covers in a second.
fn ahead_of(o: &Obb, v: P2) -> Obb {
    let speed = v[0].hypot(v[1]);
    if speed < 1e-6 {
        return *o;
    }
    let [u, _] = o.axes();
    let forward = (v[0] * u[0] + v[1] * u[1]).signum() * speed / 2.0;
    let more = KEEPS_M[1] - KEEPS_M[0];
    Obb {
        center: o.at(forward, 0.0),
        half: [o.half[0] + speed / 2.0 + more, o.half[1] + more],
        yaw: o.yaw,
    }
}
