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
use crate::grid::{Window, find_nearest, find_way};

/// Half the shoulder width of a person, metres.
pub const PERSON_RADIUS_M: f64 = 0.25;
/// Distance a walking person keeps from a robot that stands, and from one that
/// moves, metres. People squeeze past a parked robot.
const KEEPS_M: [f64; 2] = [0.03, 0.3];
/// The same for somebody who has been shut in for [`PATIENCE_S`]. They turn
/// sideways.
const SQUEEZES_M: f64 = 0.005;
/// Between two points 5 cm apart, somebody comes this much closer to a corner than
/// at the points themselves.
const BETWEEN_POINTS_M: f64 = 0.003;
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
/// The same for the first step out of a tight corner.
const CLOSE_BY: Window = Window {
    step_m: 0.05,
    half: [40, 40],
};
/// Floor a person needs to walk.
const NEED: Passage = Passage {
    width_m: 2.0 * PERSON_RADIUS_M,
    body_m: 2.0 * PERSON_RADIUS_M,
    long_m: 0.0,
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
    squeezes: bool,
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
                squeezes: false,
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

    /// Sends somebody whose way a robot has shut to a place they can get to. `out`
    /// leads them away from the robots first, if they stand right beside one.
    fn turn_back(&mut self, i: usize, map: &RouteMap, robots: &[Obb], out: Vec<P2>) {
        let at = out.last().copied().unwrap_or(self.people[i].at);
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
            Some((to, way)) => {
                (p.place, p.next) = (to, 0);
                p.way = out.into_iter().chain(way).collect();
            }
            // Stepping aside is better than staying wedged in.
            None if out.len() > 1 => (p.way, p.next) = (out, 0),
            None => p.stand_s = 5.0,
        }
    }

    /// Moves everybody by one time step. `robots` holds each robot's footprint and
    /// the way it moves, in metres per second. `None` when it stands. A robot that
    /// turns on the spot moves at speed 0.
    pub fn step(&mut self, dt: f64, map: &RouteMap, robots: &[(Obb, Option<P2>)]) {
        // Nobody walks right in front of a robot that is coming.
        let zone = |o: &Obb, v: Option<P2>| v.map_or(*o, |v| ahead_of(o, v));
        let all: Vec<(Obb, Obb)> = robots.iter().map(|(o, v)| (*o, zone(o, *v))).collect();
        for i in 0..self.people.len() {
            let keep = PERSON_RADIUS_M
                + if self.people[i].squeezes {
                    SQUEEZES_M
                } else {
                    KEEPS_M[0]
                };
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
            let seen: Vec<(Obb, Obb)> = close().copied().collect();
            let near = |q: P2| {
                let to = seen.iter().map(|(_, zone)| distance_to(zone, q));
                to.fold(f64::INFINITY, f64::min)
            };
            // Somebody a robot has come close to may still walk away from it, but
            // not towards another one.
            let leaves =
                |body: &Obb, q: P2| distance_to(body, q) >= distance_to(body, at).max(1e-3);
            let may_go_past = |keep: f64, q: P2| {
                let mut all = seen.iter();
                all.all(|(body, zone)| distance_to(zone, q) > keep || leaves(body, q))
            };
            let may_go = |q: P2| may_go_past(keep, q);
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
            if may_go(to) {
                (p.at, p.next, p.stuck_s) = (to, next, 0.0);
            } else {
                p.stuck_s += dt;
            }
            if p.next >= p.way.len() {
                p.stand_s = between(&mut self.rng, STAND_S);
                p.squeezes = false;
            } else if p.stuck_s > PATIENCE_S {
                let zones: Vec<Obb> = all.iter().map(|(_, zone)| *zone).collect();
                p.squeezes = true;
                let open = |q: P2| {
                    map.clearance_at(q) >= PERSON_RADIUS_M - 0.05
                        && may_go_past(PERSON_RADIUS_M + SQUEEZES_M + BETWEEN_POINTS_M, q)
                };
                let clear = |q: P2| near(q) > keep + 0.3 && open(q);
                let out = find_nearest(at, CLOSE_BY, &clear, &open).unwrap_or_default();
                self.turn_back(i, map, &zones, out);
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
    may_go: &impl Fn(P2) -> bool,
) -> Option<(Vec<P2>, usize)> {
    let keep = PERSON_RADIUS_M + KEEPS_M[0];
    // First point after the robot from which the way is clear again.
    let shut = way.iter().position(|p| near(*p) <= keep)?;
    let clear = way[shut..].iter().position(|p| near(*p) > keep + 0.1)? + shut;
    let open = |p: P2| map.clearance_at(p) >= PERSON_RADIUS_M - 0.03 && may_go(p);
    let round = find_way(at, way[clear], AROUND, &open)?;
    Some((round, clear + 1))
}

/// A footprint stretched forward over the floor the robot covers in a second, and
/// a little wider on all sides.
fn ahead_of(o: &Obb, v: P2) -> Obb {
    let speed = v[0].hypot(v[1]);
    let [u, _] = o.axes();
    let forward = (v[0] * u[0] + v[1] * u[1]).signum() * speed / 2.0;
    let more = KEEPS_M[1] - KEEPS_M[0];
    Obb {
        center: o.at(forward, 0.0),
        half: [o.half[0] + speed / 2.0 + more, o.half[1] + more],
        yaw: o.yaw,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use site_scan::scene::{confirm_simulated, preset, truth_layout};

    /// A robot waits until somebody is gone, and they stand between it and a wall.
    /// Unless they find the way out, both wait for good.
    #[test]
    fn nobody_stays_wedged_in_beside_a_robot() {
        let scene = preset("workshop").unwrap();
        let layout = confirm_simulated(truth_layout(&scene), &scene).unwrap();
        let floor = RouteMap::new(&layout);
        let tenths = |m: f64| (0..(10.0 * m) as u32).map(|i| 0.1 * f64::from(i));
        let [x, y] = tenths(scene.size[0])
            .flat_map(|x| tenths(scene.size[1]).map(move |y| [x, y]))
            .max_by(|a, b| floor.clearance_at(*a).total_cmp(&floor.clearance_at(*b)))
            .unwrap();
        let keep = PERSON_RADIUS_M + SQUEEZES_M;
        let (mut tried, places) = (0, [[x, y + 1.0], [x + 1.4, y], [x - 1.4, y]]);
        for yaw in [-0.08, 0.08] {
            let robot = Obb {
                center: [x, y],
                half: [0.4, 0.29],
                yaw,
            };
            // The corner nearest to the wall. The way out leads past it, so close
            // that nobody can step aside.
            let corners = robot.corners();
            let corner = corners
                .into_iter()
                .min_by(|a, b| a[1].total_cmp(&b[1]))
                .unwrap();
            for tenth_mm in -10..=10 {
                let row = corner[1] - keep - 1e-4 * f64::from(tenth_mm);
                let map = floor.with_obstacle(&Obb {
                    center: [x, row - 0.32],
                    half: [1.2, 0.1],
                    yaw: 0.0,
                });
                for step in 1..=30 {
                    let inwards = 0.01 * f64::from(step) * (x - corner[0]).signum();
                    let at = [corner[0] + inwards, row];
                    if distance_to(&robot, at) < keep {
                        continue;
                    }
                    tried += 1;
                    let person = Person {
                        at,
                        speed: 1.2,
                        way: vec![[x, y + 1.0]],
                        next: 0,
                        place: 0,
                        stand_s: 0.0,
                        stuck_s: 0.0,
                        rethink_s: 0.0,
                        squeezes: false,
                    };
                    let mut crowd = Crowd {
                        people: vec![person],
                        places: places.to_vec(),
                        ways: BTreeMap::new(),
                        rng: Rng::new(1),
                    };
                    // Two minutes to get out from between the two.
                    let gets_out = (0..2400).any(|_| {
                        crowd.step(0.05, &map, &[(robot, None)]);
                        distance_to(&robot, crowd.people[0].at) > PERSON_RADIUS_M + 0.3
                    });
                    assert!(gets_out, "{yaw} {tenth_mm} {step}");
                }
            }
        }
        assert!(tried > 500, "{tried}");
    }
}
