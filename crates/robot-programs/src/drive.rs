//! How a mobile robot moves along a way: speed limits, braking and turning.

use robot_planner::physics::{DRIVE_ACCEL, SLOW_ZONE_M_S, TURN_RAD_S};
use site_scan::types::Obb;

use crate::context::{Mobile, P2, SHARP_RAD, World, bend, dist, lerp, samples, wrap};

/// Speed through a gentler bend, m/s. At this speed the robot turns as fast as it
/// does on the spot. When it goes slower it turns slower, so a robot that brakes in
/// a bend does not swing its nose any further.
const BEND_M_S: f64 = 0.5;
/// Spacing of the speed limits along a way, metres.
const STEP_M: f64 = 0.05;

/// A stretch without a sharp bend.
#[derive(Debug, Clone)]
struct Leg {
    points: Vec<P2>,
    /// Distance of each point from the start.
    at: Vec<f64>,
    /// Highest speed every [`STEP_M`], braking for what comes next included.
    limit: Vec<f64>,
    backwards: bool,
}

/// A drive along a way, and how far the robot has got.
#[derive(Debug, Clone)]
pub(crate) struct Drive {
    legs: Vec<Leg>,
    leg: usize,
    /// Distance driven on this leg.
    along: f64,
}

/// Where a robot is and how it stands.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pose {
    pub at: P2,
    pub yaw: f64,
    pub speed: f64,
}

/// What a robot does in one time step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Motion {
    Turn {
        to: f64,
    },
    /// Speed it would like, and the direction it moves in.
    Roll {
        speed: f64,
        heading: f64,
    },
    Arrived,
}

impl Drive {
    /// A drive over open floor. Speed follows the width of the lane.
    pub fn along(way: &[P2], m: &Mobile, wish_m_s: Option<f64>, world: &World) -> Self {
        let top = wish_m_s.unwrap_or(f64::INFINITY).min(m.top_speed_m_s);
        Self::new(way, false, |p| {
            if world.map.width_at(p) < m.lane.open_m {
                SLOW_ZONE_M_S.value.min(top)
            } else {
                top
            }
        })
    }

    /// The last straight bit up to a station or charger, or back out of it.
    pub fn creep(way: &[P2], backwards: bool) -> Self {
        Self::new(way, backwards, |_| SLOW_ZONE_M_S.value)
    }

    fn new(way: &[P2], backwards: bool, limit_at: impl Fn(P2) -> f64) -> Self {
        let mut points: Vec<P2> = Vec::new();
        for p in way {
            if points.last().is_none_or(|q| dist(*p, *q) > 1e-3) {
                points.push(*p);
            }
        }
        let mut legs = Vec::new();
        let mut start = 0;
        for i in 1..points.len() {
            let last = i + 1 == points.len();
            if last || bend(points[i - 1], points[i], points[i + 1]) > SHARP_RAD {
                legs.push(Leg::new(&points[start..=i], backwards, &limit_at));
                start = i;
            }
        }
        Self {
            legs,
            leg: 0,
            along: 0.0,
        }
    }

    /// What to do next from this pose, before anybody in the way is looked at.
    pub fn next(&mut self, pose: &Pose) -> Motion {
        while let Some(leg) = self.legs.get(self.leg) {
            let length = leg.length();
            if self.along >= length - 1e-9 {
                self.leg += 1;
                self.along = 0.0;
                continue;
            }
            let (heading, nose) = (leg.heading(self.along), leg.nose(self.along));
            let off = wrap(nose - pose.yaw).abs();
            if off > 0.02 && pose.speed == 0.0 && self.along == 0.0 || off > SHARP_RAD {
                return Motion::Turn { to: nose };
            }
            return Motion::Roll {
                speed: leg.limit_at(self.along),
                heading,
            };
        }
        Motion::Arrived
    }

    /// Moves on by `step` metres and turns the robot along the way.
    pub fn advance(&mut self, pose: &mut Pose, step: f64, dt: f64) {
        let Some(leg) = self.legs.get(self.leg) else {
            return;
        };
        self.along = (self.along + step).min(leg.length());
        // A crawl towards the end of a leg would never quite arrive.
        if leg.length() - self.along < 2e-3 {
            self.along = leg.length();
            pose.speed = 0.0;
        }
        pose.at = leg.point(self.along);
        let share = (step / dt / BEND_M_S).min(1.0);
        turn(pose, leg.nose(self.along), share * dt);
    }

    /// Where it will be after this many metres without a stop, and where its nose
    /// points then. It never looks past the next bend that it takes standing still.
    pub fn after(&self, metres: f64) -> Option<(P2, f64)> {
        let leg = self.legs.get(self.leg)?;
        let along = (self.along + metres).min(leg.length());
        Some((leg.point(along), leg.nose(along)))
    }

    /// Whether it stands at the start of a stretch, where it may have to turn.
    pub fn may_turn(&self) -> bool {
        self.along == 0.0
    }

    /// The floor still to be driven over.
    pub fn rest(&self) -> Vec<P2> {
        let Some(leg) = self.legs.get(self.leg) else {
            return Vec::new();
        };
        let ahead = leg.points.iter().zip(&leg.at);
        let mut out = vec![leg.point(self.along)];
        out.extend(ahead.filter(|(_, at)| **at > self.along).map(|(p, _)| *p));
        out.extend(self.legs[self.leg + 1..].iter().flat_map(|l| &l.points));
        out
    }
}

impl Leg {
    fn new(points: &[P2], backwards: bool, limit_at: &impl Fn(P2) -> f64) -> Self {
        let mut at = vec![0.0];
        for w in points.windows(2) {
            at.push(at[at.len() - 1] + dist(w[0], w[1]));
        }
        let mut leg = Self {
            points: points.to_vec(),
            at,
            limit: Vec::new(),
            backwards,
        };
        let n = (leg.length() / STEP_M).ceil() as usize;
        let here = |i: usize| limit_at(leg.point(i.min(n) as f64 * STEP_M));
        // The lower limit of both ends, so it is slow before a narrow place.
        leg.limit = (0..=n).map(|i| here(i).min(here(i + 1))).collect();
        for bend in &leg.at[1..leg.at.len() - 1] {
            let i = (bend / STEP_M) as usize;
            for v in &mut leg.limit[i..=(i + 1).min(n)] {
                *v = v.min(BEND_M_S);
            }
        }
        for i in (0..n).rev() {
            let brake = leg.limit[i + 1].powi(2) + 2.0 * DRIVE_ACCEL.value * STEP_M;
            leg.limit[i] = leg.limit[i].min(brake.sqrt());
        }
        leg
    }

    fn length(&self) -> f64 {
        self.at.last().copied().unwrap_or(0.0)
    }

    fn piece(&self, along: f64) -> usize {
        self.at
            .partition_point(|a| *a <= along)
            .clamp(1, self.points.len() - 1)
    }

    fn point(&self, along: f64) -> P2 {
        let i = self.piece(along);
        let t = (along - self.at[i - 1]) / (self.at[i] - self.at[i - 1]);
        lerp(self.points[i - 1], self.points[i], t.clamp(0.0, 1.0))
    }

    fn heading(&self, along: f64) -> f64 {
        let i = self.piece(along);
        let (a, b) = (self.points[i - 1], self.points[i]);
        (b[1] - a[1]).atan2(b[0] - a[0])
    }

    /// Where the nose points: backwards on the way out of a station.
    fn nose(&self, along: f64) -> f64 {
        let turned = if self.backwards {
            std::f64::consts::PI
        } else {
            0.0
        };
        wrap(self.heading(along) + turned)
    }

    /// Highest speed here that still lets the robot stop at the end of the leg.
    fn limit_at(&self, along: f64) -> f64 {
        let i = ((along / STEP_M) as usize).min(self.limit.len() - 1);
        let left = (self.length() - along).max(0.0);
        self.limit[i].min((2.0 * DRIVE_ACCEL.value * left).sqrt().max(0.02))
    }
}

/// Turns towards a direction at the turning speed.
pub(crate) fn turn(pose: &mut Pose, to: f64, dt: f64) {
    let off = wrap(to - pose.yaw);
    let most = TURN_RAD_S.value * dt;
    pose.yaw = wrap(pose.yaw + off.clamp(-most, most));
}

/// Floor covered by a body of `size_m` (length, width).
pub(crate) fn footprint(pose: &Pose, size_m: [f64; 2]) -> Obb {
    Obb {
        center: pose.at,
        half: [size_m[0] / 2.0, size_m[1] / 2.0],
        yaw: pose.yaw,
    }
}

/// Distance from a point to a rectangle, 0 inside it.
pub(crate) fn distance_to(o: &Obb, p: P2) -> f64 {
    let q = o.local(p);
    let out = |k: usize| (q[k].abs() - o.half[k]).max(0.0);
    dist([out(0), out(1)], [0.0, 0.0])
}

/// Whether two rectangles share any floor (separating axis test).
pub(crate) fn overlap(a: &Obb, b: &Obb) -> bool {
    let apart_on = |axis: P2| {
        let reach = |o: &Obb| {
            let [u, v] = o.axes();
            o.half[0] * (u[0] * axis[0] + u[1] * axis[1]).abs()
                + o.half[1] * (v[0] * axis[0] + v[1] * axis[1]).abs()
        };
        let d = [b.center[0] - a.center[0], b.center[1] - a.center[1]];
        (d[0] * axis[0] + d[1] * axis[1]).abs() >= reach(a) + reach(b)
    };
    !a.axes().into_iter().chain(b.axes()).any(apart_on)
}

/// Floor within `r` metres of a straight line.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Strip {
    pub a: P2,
    pub b: P2,
    pub r: f64,
}

/// Floor a robot sweeps on a way: its body every half metre, and its full
/// turning circle at both ends and at sharp bends.
pub(crate) fn swept(way: &[P2], m: &Mobile, gap_m: f64) -> Vec<Strip> {
    let circle = |p: P2| Strip {
        a: p,
        b: p,
        r: m.sweep_m() + gap_m,
    };
    let heading = |w: &[P2]| (w[1][1] - w[0][1]).atan2(w[1][0] - w[0][0]);
    let ends = way.iter().take(1).chain(way.last());
    let mut out: Vec<Strip> = ends.map(|p| circle(*p)).collect();
    for w in way.windows(2).filter(|w| dist(w[0], w[1]) > 1e-6) {
        let yaw = heading(w);
        out.extend(samples(w[0], w[1], 0.5).map(|p| body(p, yaw, m, gap_m)));
    }
    for w in way.windows(3) {
        if bend(w[0], w[1], w[2]) > SHARP_RAD {
            out.push(circle(w[1]));
        }
    }
    out
}

/// Floor under a loaded robot that stands at a point.
pub(crate) fn body(at: P2, yaw: f64, m: &Mobile, gap_m: f64) -> Strip {
    let (s, c) = yaw.sin_cos();
    let half = m.loaded_m[0] / 2.0;
    Strip {
        a: [at[0] - c * half, at[1] - s * half],
        b: [at[0] + c * half, at[1] + s * half],
        r: m.loaded_m[1] / 2.0 + gap_m,
    }
}

/// Free floor between two sets of strips, metres. Negative when they overlap.
pub(crate) fn free_between(a: &[Strip], b: &[Strip]) -> f64 {
    let mut least = f64::INFINITY;
    let circle = |s: &Strip| (lerp(s.a, s.b, 0.5), dist(s.a, s.b) / 2.0 + s.r);
    for s in a {
        let (mid, reach) = circle(s);
        for t in b {
            // The circles around both tell most pairs apart at once.
            let (other, further) = circle(t);
            if dist(mid, other) - reach - further < least {
                least = least.min(line_distance([s.a, s.b], [t.a, t.b]) - s.r - t.r);
            }
        }
    }
    least
}

/// Shortest distance between two chains of straight lines. A chain of one point
/// is that point.
pub(crate) fn chain_distance(a: &[P2], b: &[P2]) -> f64 {
    let pieces = |c: &[P2]| -> Vec<[P2; 2]> {
        match c {
            [p] => vec![[*p, *p]],
            _ => c.windows(2).map(|w| [w[0], w[1]]).collect(),
        }
    };
    let b = pieces(b);
    let mut least = f64::INFINITY;
    for s in pieces(a) {
        for t in &b {
            least = least.min(line_distance(s, *t));
        }
    }
    least
}

fn line_distance([a, b]: [P2; 2], [c, d]: [P2; 2]) -> f64 {
    let side = |p: P2, q: P2, r: P2| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    if side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0 {
        return 0.0;
    }
    let to_line = |p: P2, q: P2, r: P2| {
        let (vx, vy) = (r[0] - q[0], r[1] - q[1]);
        let len2 = vx * vx + vy * vy;
        let t = if len2 > 0.0 {
            (((p[0] - q[0]) * vx + (p[1] - q[1]) * vy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        dist(p, lerp(q, r, t))
    };
    to_line(a, c, d)
        .min(to_line(b, c, d))
        .min(to_line(c, a, b))
        .min(to_line(d, a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(drive: &mut Drive, pose: &mut Pose) -> (f64, f64) {
        let (mut t, mut top) = (0.0, 0.0_f64);
        let dt = 0.01;
        loop {
            match drive.next(pose) {
                Motion::Arrived => return (t, top),
                Motion::Turn { to } => turn(pose, to, dt),
                Motion::Roll { speed, .. } => {
                    pose.speed = speed.min(pose.speed + DRIVE_ACCEL.value * dt);
                    top = top.max(pose.speed);
                    let step = pose.speed * dt;
                    drive.advance(pose, step, dt);
                }
            }
            t += dt;
            assert!(t < 1e3, "never arrives");
        }
    }

    #[test]
    fn a_straight_drive_takes_the_time_of_a_trapezoid() {
        // 12 m at 1.2 m/s with 0.3 m/s²: 12 / 1.2 + 1.2 / 0.3 = 14 s.
        let mut d = Drive::new(&[[0.0, 0.0], [12.0, 0.0]], false, |_| 1.2);
        let mut p = Pose {
            at: [0.0, 0.0],
            yaw: 0.0,
            speed: 0.0,
        };
        let (t, top) = run(&mut d, &mut p);
        assert!((t - 14.0).abs() < 0.4, "{t}");
        assert!((top - 1.2).abs() < 1e-9);
        assert!((p.at[0] - 12.0).abs() < 1e-9);
    }

    #[test]
    fn it_slows_down_before_a_slow_stretch_and_not_inside_it() {
        let slow = |p: P2| if p[0] > 6.0 { 0.3 } else { 1.2 };
        let mut d = Drive::new(&[[0.0, 0.0], [9.0, 0.0]], false, slow);
        let mut p = Pose {
            at: [0.0, 0.0],
            yaw: 0.0,
            speed: 0.0,
        };
        while let Motion::Roll { speed, .. } = d.next(&p) {
            // One limit holds for 5 cm, so it slows down in small steps.
            assert!(speed > p.speed - 0.06, "from {} to {speed}", p.speed);
            p.speed = speed.min(p.speed + 0.003);
            let step = p.speed * 0.01;
            d.advance(&mut p, step, 0.01);
            assert!(p.at[0] < 6.01 || p.speed <= 0.3 + 1e-9, "{p:?}");
        }
        assert!(p.at[0] > 8.9);
    }

    #[test]
    fn a_corner_is_turned_standing_still() {
        let mut d = Drive::new(&[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0]], false, |_| 1.0);
        let mut p = Pose {
            at: [0.0, 0.0],
            yaw: 0.0,
            speed: 0.0,
        };
        let (t, _) = run(&mut d, &mut p);
        // Twice 2·√(2/0.3) s of driving and a quarter turn at 0.6 rad/s.
        let by_hand = 4.0 * (2.0_f64 / 0.3).sqrt() + std::f64::consts::FRAC_PI_2 / 0.6;
        assert!((t - by_hand).abs() < 0.8, "{t} against {by_hand}");
        assert!((p.yaw - std::f64::consts::FRAC_PI_2).abs() < 0.05);
    }

    #[test]
    fn distances_and_overlaps_match_hand_figures() {
        let square = |x: f64, yaw: f64| Obb {
            center: [x, 0.0],
            half: [1.0, 1.0],
            yaw,
        };
        assert!(!overlap(&square(0.0, 0.0), &square(2.1, 0.0)));
        // Turned by 45° the corner reaches 1.41 m out.
        assert!(overlap(
            &square(0.0, 0.0),
            &square(2.1, std::f64::consts::FRAC_PI_4)
        ));
        assert_eq!(chain_distance(&[[0.0, 0.0]], &[[3.0, 4.0]]), 5.0);
        assert_eq!(
            chain_distance(&[[0.0, 0.0], [4.0, 0.0]], &[[2.0, -1.0], [2.0, 1.0]]),
            0.0
        );
        assert_eq!(
            chain_distance(&[[0.0, 0.0], [4.0, 0.0]], &[[2.0, 1.5], [9.0, 1.5]]),
            1.5
        );
    }
}
