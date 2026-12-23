//! How robots share the floor: who may drive, who waits and who makes way.
//!
//! A robot sets off only when the whole way to its next stop is free. That is
//! simple and safe, and it costs time where robots meet.

use robot_planner::chargers::bay;

use super::report::minutes;
use super::{DT, Doing, Fault, Feed, Goal, ROBOT_GAP_M, Sim};
use crate::context::{P2, dist, lerp};
use crate::drive::{Drive, Strip, body, free_between, swept};
use crate::grid::{Window, find_way, pull_straight};
use crate::types::{Severity, Step};

/// Robots that block each other for this long are stuck for good.
const STUCK_S: f64 = 180.0;
const STUCK: u32 = (STUCK_S / DT) as u32;
/// A robot whose way is taken moves up only when it gets this much further, metres.
const WORTH_MOVING_M: f64 = 3.0;
/// Fineness of the search for a way round other robots, metres.
const STEP_ROUND_M: f64 = 0.25;
/// Longest detour round another robot, metres. On a longer one it keeps other
/// robots off the floor for longer than it would have waited.
const DETOUR_M: f64 = 15.0;
/// Time steps between two looks whether the way is free, and between two
/// requests to make way.
pub(super) const LOOK_AGAIN: u32 = 5;
const MAKE_WAY: u32 = 40;
/// A robot that has made way for one that still cannot go on may be asked again
/// by another after standing there for this long.
const ASK_AGAIN: u32 = (10.0 / DT) as u32;

impl Sim<'_> {
    /// Floor a robot will need, or stands on, until it stops the next time.
    fn claim(&self, r: usize) -> Vec<Strip> {
        let rover = &self.rovers[r];
        let at = rover.pose.at;
        match &rover.doing {
            Doing::Drive { drive, goal } => {
                let mut way = vec![at];
                way.extend(drive.rest());
                let mut floor = self.floor(r, &way, self.beyond(r, *goal));
                if !drive.may_turn() {
                    // Between two bends it needs no turning circle.
                    let unit = &self.errands[rover.fitted].unit;
                    floor[0] = body(at, rover.pose.yaw, unit, ROBOT_GAP_M);
                }
                floor
            }
            Doing::PullIn { way, .. } | Doing::Transfer { way, .. } => {
                self.floor(r, &way[..1], way.last().copied())
            }
            Doing::BackOut { drive, .. } => {
                let out = drive.rest().last().copied().unwrap_or(at);
                self.floor(r, &[out], Some(at))
            }
            // It may pull in at any moment.
            _ => self.floor(r, &[at], rover.here.as_ref().map(|d| d.stop)),
        }
    }

    /// Floor swept on a way, and on the straight bit from its end to `stop`.
    pub(super) fn floor(&self, r: usize, way: &[P2], stop: Option<P2>) -> Vec<Strip> {
        let unit = &self.errands[self.rovers[r].fitted].unit;
        let mut out = swept(way, unit, ROBOT_GAP_M);
        out.extend(way.last().zip(stop).map(|(a, b)| {
            let yaw = (b[1] - a[1]).atan2(b[0] - a[0]);
            Strip {
                a: *a,
                ..body(b, yaw, unit, ROBOT_GAP_M)
            }
        }));
        out
    }

    /// Where a robot will pull in at the end of its drive.
    fn beyond(&self, r: usize, goal: Goal) -> Option<P2> {
        let rover = &self.rovers[r];
        match goal {
            Goal::Station => {
                let (errand, pc) = rover.task?;
                let stop = self.errands[errand].stops.get(pc)?.as_ref()?;
                Some(stop.0.stop)
            }
            Goal::Charger(c) => {
                let site = &self.world.proposal.chargers[c];
                Some(bay(site, self.errands[rover.fitted].unit.size_m))
            }
            Goal::Aside | Goal::Onward => None,
        }
    }

    /// The robot that stands or drives where this one wants to go.
    pub(super) fn blocker(&self, r: usize, floor: &[Strip]) -> Option<usize> {
        let here = self.floor(r, &[self.rovers[r].pose.at], None);
        (0..self.rovers.len()).filter(|o| *o != r).find(|o| {
            let claim = self.claim(*o);
            // Robots that already stand close may only move apart.
            let now = free_between(&here, &claim) - 0.01;
            free_between(floor, &claim) < now.min(0.0)
        })
    }

    /// Sets off once the whole way to the next stop is free of other robots.
    pub(super) fn ask(&mut self, r: usize, goal: Goal, way: Vec<P2>) -> bool {
        let waited = self.rovers[r].blocked;
        self.rovers[r].blocked += 1;
        let since_last_look = waited % LOOK_AGAIN;
        if since_last_look > 0 {
            self.rovers[r].doing = Doing::Ask { goal, way };
            return false;
        }
        let floor = self.floor(r, &way, self.beyond(r, goal));
        let free = self.options.faults.contains(&Fault::IgnoreRobots);
        let in_the_way = self.blocker(r, &floor);
        let first = || self.queues_behind(r, goal, &floor);
        let Some(o) = in_the_way.or_else(first).filter(|_| !free) else {
            return self.set_off(r, goal, &way);
        };
        let rover = &mut self.rovers[r];
        if rover.waits_for != Some(o) {
            (rover.waits_for, rover.waits_since_s) = (Some(o), self.t);
        }
        let for_long = waited > STUCK && self.t - rover.waits_since_s > STUCK_S;
        if goal == Goal::Aside && waited > 2 * MAKE_WAY {
            // Somebody else got there first. Think again.
            (rover.yields_to, rover.blocked) = (None, 0);
            return false;
        }
        rover.doing = Doing::Ask {
            goal,
            way: way.clone(),
        };
        let since_last_try = waited % MAKE_WAY;
        if since_last_try == 0 {
            // Looking for a way round takes long, so less and less often.
            let try_hard = (waited / MAKE_WAY).is_power_of_two();
            self.ask_to_make_way(o, r, &floor, try_hard);
            if !matches!(&self.rovers[r].doing, Doing::Ask { goal: g, .. } if *g == goal) {
                return false;
            }
            let to = way.last().copied().filter(|_| goal == Goal::Station);
            let far = matches!(goal, Goal::Station | Goal::Charger(_)) && try_hard;
            let end = way.last().copied().filter(|_| far);
            let round = end.and_then(|end| self.way_round(r, end));
            let round = round.filter(|w| length(w) <= length(&way) + DETOUR_M);
            if let Some(round) = round {
                let floor = self.floor(r, &round, self.beyond(r, goal));
                if self.blocker(r, &floor).is_none() {
                    return self.set_off(r, goal, &round);
                }
            }
            if let Some(part) = to.and_then(|_| self.free_part(r, &way, o)) {
                return self.set_off(r, Goal::Onward, &part);
            }
        }
        if for_long && self.rovers[o].still > STUCK && self.is_jammed(o) {
            let stands = |i: usize| {
                let at = self.place(self.rovers[i].pose.at);
                format!("{} stands {at}", self.name(i))
            };
            self.report_once(
                Severity::Error,
                "deadlock",
                format!(
                    "Robots block each other: {} waits for {} and neither can go on. The first time was after {}. {}, and {}. Let one of them wait somewhere else, or use fewer robots.",
                    self.name(r),
                    self.name(o),
                    minutes(self.t - STUCK_S),
                    stands(r),
                    stands(o)
                ),
            );
        }
        false
    }

    /// Whether the robots that this one waits for will never set off by themselves.
    /// One that people keep standing, that charges, or that waits for goods which no
    /// robot has to bring, goes on in a while.
    fn is_jammed(&self, first: usize) -> bool {
        let mut seen = Vec::new();
        let mut at = first;
        while !seen.contains(&at) {
            seen.push(at);
            let rover = &self.rovers[at];
            let next = match rover.doing {
                Doing::Ask { .. } => rover.waits_for,
                Doing::Next => rover.yields_to,
                Doing::Listen { .. } if self.waits_for_robots(at) => None,
                _ => return false,
            };
            match next {
                Some(o) => at = o,
                None => return true,
            }
        }
        true
    }

    /// Whether the goods a robot waits for come from other robots.
    fn waits_for_robots(&self, r: usize) -> bool {
        let errand = self.rovers[r].task.map(|t| &self.errands[t.0]);
        errand.is_some_and(|e| e.feed == Feed::Stock)
    }

    fn set_off(&mut self, r: usize, goal: Goal, way: &[P2]) -> bool {
        let rover = &self.rovers[r];
        let errand = &self.errands[rover.fitted];
        let step = rover.task.and_then(|t| errand.plan.steps.get(t.1));
        let wish = match step {
            Some(Step::GoTo { max_speed_m_s, .. }) => *max_speed_m_s,
            _ => None,
        };
        let drive = Drive::along(way, &errand.unit, wish, self.world);
        let rover = &mut self.rovers[r];
        rover.doing = Doing::Drive { goal, drive };
        (rover.here, rover.blocked, rover.waits_for) = (None, 0, None);
        true
    }

    /// A robot that has been waiting longer for floor this one wants now. Without
    /// a queue, two busy robots can keep a third one out for good.
    fn queues_behind(&self, r: usize, goal: Goal, floor: &[Strip]) -> Option<usize> {
        if goal != Goal::Station {
            return None;
        }
        let me = &self.rovers[r];
        let here = self.floor(r, &[me.pose.at], None);
        (0..self.rovers.len()).filter(|o| *o != r).find(|o| {
            let other = &self.rovers[*o];
            let Doing::Ask {
                goal: Goal::Station,
                way,
            } = &other.doing
            else {
                return false;
            };
            let longer = other.blocked > me.blocked + MAKE_WAY && other.blocked < 20 * STUCK;
            longer && {
                let theirs = self.floor(*o, way, self.beyond(*o, Goal::Station));
                // Whoever stands in the way has to go, not to queue.
                free_between(floor, &theirs) < 0.0 && free_between(&here, &theirs) >= 0.0
            }
        })
    }

    /// Way round all other robots and the floor they need, with room to turn.
    fn way_round(&self, r: usize, to: P2) -> Option<Vec<P2>> {
        let at = self.rovers[r].pose.at;
        let unit = &self.errands[self.rovers[r].fitted].unit;
        let room = unit.sweep_m();
        let others = (0..self.rovers.len()).filter(|o| *o != r);
        let claims: Vec<Strip> = others.flat_map(|o| self.claim(o)).collect();
        let map = &self.world.map;
        let open = |p: P2| {
            let circle = Strip {
                a: p,
                b: p,
                r: room + ROBOT_GAP_M,
            };
            let dry = !unit.dry_only || !map.is_wet(p);
            dry && map.clearance_at(p) >= room && free_between(&[circle], &claims) > 0.0
        };
        let size = self.world.layout.layout().bounds.size();
        let hall = Window {
            step_m: STEP_ROUND_M,
            half: size.map(|s| (s / STEP_ROUND_M) as i32),
        };
        let way = find_way(at, to, hall, &open)?;
        Some(pull_straight(&way, &open))
    }

    /// The lane a robot drives next, once it is done where it is.
    fn next_lane(&self, r: usize) -> &[P2] {
        let Some((errand, pc)) = self.rovers[r].task else {
            return &[];
        };
        let stops = &self.errands[errand].stops;
        let mut coming = stops[pc.min(stops.len())..].iter().chain(stops).flatten();
        coming.next().map_or(&[], |(_, lane)| lane)
    }

    /// Longest first part of a way that no other robot needs. `None` when it is
    /// not worth the trouble. `o` is the robot in the way: it has to get out past
    /// the one that waits for its place.
    fn free_part(&self, r: usize, way: &[P2], o: usize) -> Option<Vec<P2>> {
        let unit = &self.errands[self.rovers[o].fitted].unit;
        let out = swept(self.next_lane(o), unit, ROBOT_GAP_M);
        let length = length(way);
        let map = &self.world.map;
        let room = self.errands[self.rovers[r].fitted].unit.sweep_m();
        [0.8, 0.6, 0.4, 0.2]
            .into_iter()
            .map(|share| share * length)
            .take_while(|l| *l >= WORTH_MOVING_M)
            .map(|l| first_part(way, l))
            .filter(|part| {
                part.last()
                    .is_some_and(|p| map.clearance_at(*p) > room && self.may_wait_at(*p, room))
            })
            .filter(|part| {
                let end = self.floor(r, &part[part.len() - 1..], None);
                free_between(&end, &out) > 0.0
            })
            .find(|part| self.blocker(r, &self.floor(r, part, None)).is_none())
    }

    /// A robot that only stands and waits moves off the floor another one needs.
    fn ask_to_make_way(&mut self, o: usize, for_robot: usize, floor: &[Strip], try_hard: bool) {
        let other = &self.rovers[o];
        let waits = matches!(
            other.doing,
            Doing::Next | Doing::Ask { .. } | Doing::Listen { .. }
        );
        let stays = self.options.faults.contains(&Fault::NeverMakeWay);
        // Or else two robots wait for a third one that waits for them.
        let just_made_way = other.yields_to.is_some() && other.still < ASK_AGAIN;
        // One that is loaded and wants to leave goes before one that comes for more.
        let me = &self.rovers[for_robot];
        let leaves = matches!(other.doing, Doing::Ask { goal, .. } if goal == Goal::Station);
        let goes_first = leaves && other.loaded && !me.loaded && me.blocked < STUCK;
        if !waits || stays || just_made_way || goes_first {
            return;
        }
        let (at, fitted) = (other.pose.at, other.fitted);
        // Nearest first, but not all of them in the same blocked corner.
        let mut tries: Vec<P2> = Vec::new();
        for p in self.spots_near(o) {
            if tries.len() == 16 {
                break;
            }
            if tries.iter().all(|q| dist(*q, p) > 1.2)
                && free_between(floor, &self.floor(o, &[p], None)) > 0.0
            {
                tries.push(p);
            }
        }
        let open = |sim: &Self, w: &[P2]| sim.blocker(o, &sim.floor(o, w, None)).is_none();
        let (mut way, mut ways) = (None, Vec::new());
        for p in &tries {
            let Some(w) = self.way(fitted, at, *p) else {
                continue;
            };
            if open(self, &w) {
                way = Some(w);
                break;
            }
            ways.push(w);
        }
        let way = way.or_else(|| {
            let mut round = tries.iter().filter(|_| try_hard).take(4);
            round.find_map(|p| self.way_round(o, *p).filter(|w| open(self, w)))
        });
        let Some(way) = way else {
            // The one that asks may itself stand in the only way out.
            if try_hard {
                self.step_back(for_robot, o, &ways);
            }
            return;
        };
        let steps = &self.errands[fitted].plan.steps;
        let rover = &mut self.rovers[o];
        // It comes back to the station it was sent to.
        if let Some(t) = &mut rover.task {
            let done = &steps[..(t.1 + 1).min(steps.len())];
            if let Some(back) = done.iter().rposition(|s| matches!(s, Step::GoTo { .. })) {
                let moved_load = |s: &Step| matches!(s, Step::Load { .. } | Step::Unload { .. });
                if !done[back..].iter().any(moved_load) {
                    t.1 = back;
                }
            }
        }
        (rover.yields_to, rover.blocked) = (Some(for_robot), 0);
        rover.doing = Doing::Ask {
            goal: Goal::Aside,
            way,
        };
    }

    /// Open floor with room for a robot to turn, the nearest first. Floor beside
    /// doors and places where people work comes last: somebody who stands there
    /// would hold the robot, and the robot would hold them.
    pub(super) fn spots_near(&self, r: usize) -> Vec<P2> {
        let rover = &self.rovers[r];
        let (at, unit) = (rover.pose.at, &self.errands[rover.fitted].unit);
        let (map, room) = (&self.world.map, unit.sweep_m() + ROBOT_GAP_M);
        let mut spots = self.spots.clone();
        spots.retain(|p| map.clearance_at(*p) > room && !(unit.dry_only && map.is_wet(*p)));
        let key = |p: &P2| (!self.may_wait_at(*p, room), dist(*p, at));
        spots.sort_by(|a, b| {
            let ((bad_a, far_a), (bad_b, far_b)) = (key(a), key(b));
            bad_a.cmp(&bad_b).then(far_a.total_cmp(&far_b))
        });
        spots
    }

    /// Moves a robot back so that another one can come out on one of `ways`.
    fn step_back(&mut self, r: usize, o: usize, ways: &[Vec<P2>]) {
        let (at, fitted) = (self.rovers[r].pose.at, self.rovers[r].fitted);
        for out in ways.iter().take(3) {
            let needs = self.floor(o, out, None);
            let spots: Vec<P2> = self
                .spots_near(r)
                .into_iter()
                .filter(|p| free_between(&needs, &self.floor(r, &[*p], None)) > 0.0)
                .take(3)
                .collect();
            for p in spots {
                let Some(way) = self.way(fitted, at, p) else {
                    continue;
                };
                if self.blocker(r, &self.floor(r, &way, None)).is_none() {
                    self.rovers[r].doing = Doing::Ask {
                        goal: Goal::Aside,
                        way,
                    };
                    self.rovers[r].blocked = 0;
                    return;
                }
            }
        }
    }
}

pub(super) fn length(way: &[P2]) -> f64 {
    way.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// The first `length` metres of a way.
fn first_part(way: &[P2], length: f64) -> Vec<P2> {
    let mut out: Vec<P2> = way.iter().take(1).copied().collect();
    let mut left = length;
    for w in way.windows(2) {
        let d = dist(w[0], w[1]);
        if d >= left {
            out.push(lerp(w[0], w[1], left / d.max(1e-9)));
            break;
        }
        out.push(w[1]);
        left -= d;
    }
    out
}
