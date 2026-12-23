//! The confirmed site a program is for, and what its robot can do there.

use std::f64::consts::PI;

use robot_planner::cell::{ArmCell, arm_cell, handovers};
use robot_planner::column_arm::gripper_mass_kg;
use robot_planner::fit::{LaneNeed, lane_need};
use robot_planner::fleet::units_needed;
use robot_planner::kinematics::{ToolPose, to_base};
use robot_planner::lift_cart::{cart_width_needs_m, top_speed_m_s};
use robot_planner::physics::{ARM_CYCLE_S, BIG_ARM_CYCLE_S, SHARED_SPEED_M_S};
use robot_planner::route::{Passage, RouteError, RouteMap};
use robot_planner::types::{
    Assignment, Candidate, Job, JobKind, Load, Proposal, RobotConcept, RobotSpec, Route, SiteBrief,
    Verdict,
};
use site_scan::session::ConfirmedLayout;
use site_scan::types::StationKind;

use crate::types::{Plan, Step};

pub(crate) type P2 = [f64; 2];

/// Name of the tray beside a machine that an arm loads and unloads. It is not a
/// station of its own.
pub const TRAY: &str = "tray";
/// Charger power when nobody gives one, watts. The planner assumes the same.
const USUAL_CHARGER_W: f64 = 1500.0;
/// Bends sharper than this are taken standing still, radians.
pub(crate) const SHARP_RAD: f64 = 0.35;
/// Space left between the nose of a docked robot and the station, metres.
const DOCK_GAP_M: f64 = 0.05;

/// Everything a program is checked and simulated against.
pub struct World<'a> {
    pub layout: &'a ConfirmedLayout,
    pub brief: &'a SiteBrief,
    pub proposal: &'a Proposal,
    pub robots: &'a [RobotSpec],
    /// The confirmed floor with the feet of all arms standing on it.
    pub map: RouteMap,
}

/// A robot a program can be written for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Robot<'a> {
    /// From the catalogue.
    Product(&'a RobotSpec),
    /// Made to measure for this site. Nobody has built it.
    Concept(&'a RobotConcept),
}

/// A mobile robot with the load of one job.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Mobile {
    pub robot_id: String,
    pub name: String,
    /// Length and width of the robot.
    pub size_m: [f64; 2],
    /// Length and width of robot and load together.
    pub loaded_m: [f64; 2],
    pub height_m: Option<f64>,
    pub load: Load,
    pub lane: LaneNeed,
    /// Has to stay away from wet machines.
    pub dry_only: bool,
    /// Already held to 1.2 m/s where people walk.
    pub top_speed_m_s: f64,
    pub robot_kg: f64,
    pub battery_wh: Option<f64>,
    pub charge_w: f64,
    /// Draw on this job as the planner worked it out, watts.
    pub average_w: f64,
}

/// A fixed arm with the points of one job.
#[derive(Debug, Clone, PartialEq)]
pub struct Arm<'a> {
    pub robot_id: String,
    pub name: String,
    /// Known only for made-to-measure arms. A bought arm has no joint model here.
    pub concept: Option<&'a RobotConcept>,
    pub cell: ArmCell,
    pub item: Load,
    /// Lowest and highest grip height above the floor.
    pub heights_m: [f64; 2],
    /// Seconds per item for a bought arm, from published figures of its class.
    pub usual_cycle_s: f64,
}

/// Where a robot stops at a station.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Dock {
    pub station: String,
    /// End of the lane, a little way off the station.
    pub lane: P2,
    /// Middle of the robot when its nose is at the station.
    pub stop: P2,
    /// Direction from the lane to the station.
    pub yaw: f64,
}

impl Robot<'_> {
    pub fn is_mobile(&self) -> bool {
        match self {
            Self::Concept(c) => c.mobile,
            Self::Product(r) => {
                r.class.starts_with("amr")
                    || matches!(
                        r.class.as_str(),
                        "autonomous_pallet_truck" | "autonomous_forklift"
                    )
            }
        }
    }

    pub fn is_arm(&self) -> bool {
        match self {
            Self::Concept(c) => !c.mobile,
            Self::Product(r) => {
                matches!(r.class.as_str(), "cobot_arm" | "scara" | "palletising_arm")
            }
        }
    }

    pub fn name(&self) -> String {
        match self {
            Self::Product(r) => format!("{} {}", r.maker, r.model),
            Self::Concept(c) => c.name.clone(),
        }
    }
}

impl Mobile {
    /// Circle the loaded robot sweeps when it turns on the spot, as a radius.
    pub(crate) fn sweep_m(&self) -> f64 {
        self.loaded_m[0].hypot(self.loaded_m[1]) / 2.0
    }

    /// Lane widths to try, the comfortable one first.
    fn widths(&self) -> Vec<f64> {
        let mut out = vec![self.lane.open_m];
        if let Some(slow) = self.lane.slow_m {
            // Room to turn on the spot is worth looking for before squeezing.
            out.extend([2.0 * self.sweep_m() + 0.05, slow]);
            out.retain(|w| *w >= slow && *w <= self.lane.open_m);
        }
        out
    }

    fn passage(&self, width_m: f64) -> Passage {
        Passage {
            width_m,
            body_m: self.lane.body_m,
            avoid_wet: self.dry_only,
        }
    }
}

impl<'a> World<'a> {
    pub fn new(
        layout: &'a ConfirmedLayout,
        brief: &'a SiteBrief,
        proposal: &'a Proposal,
        robots: &'a [RobotSpec],
    ) -> Self {
        Self {
            map: RouteMap::for_proposal(layout, proposal),
            layout,
            brief,
            proposal,
            robots,
        }
    }

    pub fn job(&self, id: &str) -> Option<&'a Job> {
        self.brief.jobs.iter().find(|j| j.id == id)
    }

    pub fn assignment(&self, job_id: &str) -> Option<&'a Assignment> {
        self.proposal
            .assignments
            .iter()
            .find(|a| a.job_id == job_id)
    }

    /// A catalogue robot or a made-to-measure one, by id.
    pub fn robot(&self, id: &str) -> Option<Robot<'a>> {
        let concepts = self.proposal.assignments.iter();
        concepts
            .filter_map(|a| a.concept.as_ref())
            .find(|c| c.id == id)
            .map(Robot::Concept)
            .or_else(|| self.robots.iter().find(|r| r.id == id).map(Robot::Product))
    }

    /// What the planner found when it checked a catalogue robot for a job.
    pub(crate) fn candidate(&self, job_id: &str, robot_id: &str) -> Option<&'a Candidate> {
        self.assignment(job_id)?
            .candidates
            .iter()
            .find(|c| c.robot_id == robot_id)
    }

    /// Plain name of a station or door for text a person reads.
    pub(crate) fn label(&self, id: &str) -> String {
        let l = self.layout.layout();
        l.station(id)
            .map_or_else(|| id.replace('_', " "), |s| s.label.clone())
    }

    pub(crate) fn is_place(&self, id: &str) -> bool {
        let l = self.layout.layout();
        l.station(id).is_some() || l.door(id).is_some()
    }

    pub(crate) fn is_pallet_spot(&self, id: &str) -> bool {
        let l = self.layout.layout();
        l.station(id)
            .is_some_and(|s| s.kind == StationKind::PalletSpot)
    }

    /// A mobile robot carrying the load of `job`. `None` when it is no mobile
    /// robot, the job carries nothing, or the maker does not give its size or speed.
    pub fn mobile(&self, job: &Job, robot_id: &str) -> Option<Mobile> {
        let JobKind::Move { load, .. } = &job.kind else {
            return None;
        };
        let people = self.brief.people_share_aisles;
        let limit = if people {
            SHARED_SPEED_M_S.value
        } else {
            f64::INFINITY
        };
        let robot = self.robot(robot_id).filter(Robot::is_mobile)?;
        let (size_m, height_m, lane, dry_only, speed) = match robot {
            Robot::Product(r) => (
                [r.footprint_l_mm? / 1000.0, r.footprint_w_mm? / 1000.0],
                r.height_mm.map(|h| h / 1000.0),
                lane_need(r, load, people)?,
                !splash_proof(r.ip_rating.as_deref()),
                r.max_speed_m_s?,
            ),
            Robot::Concept(c) => {
                let [open, slow] = cart_width_needs_m(load);
                let lane = LaneNeed {
                    body_m: c.envelope_m[1].max(load.size_m[0].min(load.size_m[1])),
                    open_m: if people { open } else { slow },
                    slow_m: Some(slow),
                };
                (
                    [c.envelope_m[0], c.envelope_m[1]],
                    Some(c.envelope_m[2]),
                    lane,
                    false,
                    top_speed_m_s(c)?,
                )
            }
        };
        let (long, wide) = (
            load.size_m[0].max(load.size_m[1]),
            load.size_m[0].min(load.size_m[1]),
        );
        let planned = self.assignment(&job.id).and_then(|a| match robot {
            Robot::Product(_) => a
                .effort
                .as_ref()
                .filter(|_| a.chosen.as_deref() == Some(robot_id)),
            Robot::Concept(_) => None,
        });
        let (robot_kg, battery_wh, charge_w, own_w) = match robot {
            Robot::Product(r) => (
                r.robot_mass_kg.unwrap_or(load.mass_kg),
                r.battery_wh,
                r.charge_power_w,
                r.power_avg_w,
            ),
            Robot::Concept(c) => (
                c.total_mass_kg,
                c.battery_wh,
                None,
                Some(c.effort.average_power_w),
            ),
        };
        Some(Mobile {
            robot_id: robot_id.to_string(),
            name: robot.name(),
            size_m,
            loaded_m: [size_m[0].max(long), size_m[1].max(wide)],
            height_m,
            load: *load,
            lane,
            dry_only,
            top_speed_m_s: speed.min(limit),
            robot_kg,
            battery_wh,
            charge_w: charge_w.unwrap_or(USUAL_CHARGER_W),
            average_w: planned.map(|e| e.average_power_w).or(own_w).unwrap_or(0.0),
        })
    }

    /// A fixed arm at the place the planner found for it. `None` when it is no
    /// arm, or has no place for this job.
    pub fn arm(&self, job: &Job, robot_id: &str) -> Option<Arm<'a>> {
        let item = match &job.kind {
            JobKind::Palletise { item, .. } | JobKind::Tend { item, .. } => *item,
            _ => return None,
        };
        let assignment = self.assignment(&job.id)?;
        let robot = self.robot(robot_id).filter(Robot::is_arm)?;
        let (concept, cell, heights_m, usual_cycle_s) = match robot {
            Robot::Concept(c) if c.job_id == job.id => (
                Some(c),
                arm_cell(c, job, self.layout)?,
                c.height_range_m,
                0.0,
            ),
            Robot::Concept(_) => return None,
            Robot::Product(r) => {
                let top = self
                    .candidate(&job.id, robot_id)?
                    .checks
                    .iter()
                    .find(|c| c.name == "Working height")?
                    .have?;
                let cycle = if r.class == "palletising_arm" {
                    BIG_ARM_CYCLE_S.value
                } else {
                    ARM_CYCLE_S.value
                };
                let cell = bought_arm_cell(assignment.base?, job, self.layout)?;
                (None, cell, [0.0, top], cycle)
            }
        };
        Some(Arm {
            robot_id: robot_id.to_string(),
            name: robot.name(),
            concept,
            cell,
            item,
            heights_m,
            usual_cycle_s,
        })
    }

    /// Heaviest thing a robot has to hold on a job, and what it is rated for.
    pub(crate) fn payload(&self, job: &Job, robot: Robot) -> Option<(f64, Option<f64>)> {
        let (load, arm) = match &job.kind {
            JobKind::Move { load, .. } => (load.mass_kg, false),
            JobKind::Palletise { item, .. } | JobKind::Tend { item, .. } => (item.mass_kg, true),
            _ => return None,
        };
        Some(match robot {
            // The maker's figure has to cover the gripper too.
            Robot::Product(r) if arm => (load + gripper_mass_kg(load), r.payload_kg),
            Robot::Product(r) => (load, r.payload_kg),
            Robot::Concept(c) => (load, Some(c.payload_kg)),
        })
    }

    /// Way between two stations or doors that is wide enough for the robot with
    /// its load. The planner's own route is used where there is one.
    pub fn route(&self, m: &Mobile, from: &str, to: &str) -> Result<Route, RouteError> {
        let mut failed = RouteError::NoWay {
            from: from.to_string(),
            to: to.to_string(),
        };
        for width in m.widths() {
            // One direction for both ways, so a robot uses the same side of a
            // station when it comes and when it goes.
            let (a, b, turned) = if self.goes(to, from) && !self.goes(from, to) {
                (to, from, true)
            } else {
                (from, to, false)
            };
            match self.map.route(a, b, &m.passage(width)) {
                Ok(mut r) if turned => {
                    r.points.reverse();
                    std::mem::swap(&mut r.from, &mut r.to);
                    return Ok(r);
                }
                Ok(r) => return Ok(r),
                Err(e) => failed = e,
            }
        }
        Err(failed)
    }

    /// Whether some job carries something this way.
    fn goes(&self, from: &str, to: &str) -> bool {
        self.brief.jobs.iter().any(
            |j| matches!(&j.kind, JobKind::Move { from: a, to: b, .. } if a == from && b == to),
        )
    }

    /// Way from one point on the floor to another, wide enough all along.
    pub(crate) fn way(&self, m: &Mobile, from: P2, to: P2) -> Option<Vec<P2>> {
        let half = m.lane.body_m / 2.0 + 0.02;
        let room = |p: P2| self.map.clearance_at(p);
        m.widths().into_iter().find_map(|width| {
            let points = self.map.path(from, to, &m.passage(width))?;
            let lines = || points.windows(2).map(|w| [w[0], w[1]]);
            let fits = lines().all(|[a, b]| samples(a, b, 0.05).all(|p| room(p) >= half));
            // It also has to turn on the spot where the way bends.
            let turns = points
                .windows(3)
                .filter(|w| bend(w[0], w[1], w[2]) > SHARP_RAD)
                .all(|w| room(w[1]) >= m.sweep_m());
            (fits && turns).then_some(points)
        })
    }

    /// Robots that do several jobs between them, as (robot id, number of robots).
    /// Follows the planner's own sum: one robot for each job would be too many.
    pub fn shared_robots(&self) -> Vec<(String, u32)> {
        let mut busy: Vec<(String, u32, f64)> = Vec::new();
        for a in &self.proposal.assignments {
            let Some(id) = a.chosen.as_ref() else {
                continue;
            };
            let keeps_up = self
                .candidate(&a.job_id, id)
                .and_then(|c| c.checks.iter().find(|k| k.name == "Keeps up"));
            let mobile = self.robot(id).is_some_and(|r| r.is_mobile());
            let Some((need, have)) = keeps_up
                .filter(|_| mobile)
                .and_then(|k| Some((k.need, k.have?)))
            else {
                continue;
            };
            let share = need / have;
            match busy.iter_mut().find(|b| b.0 == *id) {
                Some(b) => (b.1, b.2) = (b.1 + 1, b.2 + share),
                None => busy.push((id.clone(), 1, share)),
            }
        }
        busy.into_iter()
            .filter(|(_, jobs, _)| *jobs > 1)
            .map(|(id, _, share)| (id, units_needed(1.0, share * 3600.0, 1.0)))
            .collect()
    }

    /// Whether the planner found that a robot fails a check for this job.
    pub(crate) fn failed_check(
        &self,
        job_id: &str,
        robot_id: &str,
    ) -> Option<&'a robot_planner::types::Check> {
        self.candidate(job_id, robot_id)?
            .checks
            .iter()
            .find(|c| c.verdict == Verdict::Fail)
    }
}

/// Where a `go_to` ends, and the lane that leads there. `None` for other steps.
pub(crate) type Stop = Option<(Dock, Vec<P2>)>;

/// For every step of a program: where a `go_to` ends, and the lane that leads
/// there from the stop before. The program repeats, so the stop before the first
/// one is the last.
///
/// # Errors
/// Says in plain words why a robot cannot drive this program.
pub(crate) fn stops(plan: &Plan, m: &Mobile, world: &World) -> Result<Vec<Stop>, String> {
    let targets: Vec<(usize, &str)> = plan
        .steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| match s {
            Step::GoTo { station, .. } => Some((i, station.as_str())),
            _ => None,
        })
        .collect();
    if targets.is_empty() {
        return Err("It never drives to a station.".to_string());
    }
    let mut stops = vec![None; plan.steps.len()];
    for (k, (i, to)) in targets.iter().enumerate() {
        let before = targets[..k].iter().rev().chain(targets[k..].iter().rev());
        let Some((_, from)) = before.clone().find(|(_, s)| s != to) else {
            return Err("It never drives from one station to another.".to_string());
        };
        let route = world.route(m, from, to).map_err(|e| e.to_string())?;
        let dock = Dock::at_end(&route, m).ok_or_else(|| format!("There is no way to {to}."))?;
        let lane = route.points[1..route.points.len() - 1].to_vec();
        stops[*i] = Some((dock, lane));
    }
    Ok(stops)
}

impl Dock {
    /// The stop at the end of a route. Only the nose comes near the station, so
    /// a long robot stops further out than the end of the planner's route.
    pub(crate) fn at_end(route: &Route, m: &Mobile) -> Option<Self> {
        let [.., lane, end] = route.points.as_slice() else {
            return None;
        };
        let far = dist(*lane, *end);
        let yaw = (end[1] - lane[1]).atan2(end[0] - lane[0]);
        let edge = far + (m.lane.body_m / 2.0 + DOCK_GAP_M);
        let drive_in = (edge - m.loaded_m[0] / 2.0 - DOCK_GAP_M).max(0.0);
        Some(Self {
            station: route.to.clone(),
            lane: *lane,
            stop: [
                lane[0] + drive_in * yaw.cos(),
                lane[1] + drive_in * yaw.sin(),
            ],
            yaw,
        })
    }
}

/// Dust digit 5 and water digit 4 are the least for a splash zone.
fn splash_proof(rating: Option<&str>) -> bool {
    rating
        .and_then(|r| r.trim_start_matches("IP").parse::<u32>().ok())
        .is_some_and(|ip| ip >= 50 && ip % 10 >= 4)
}

/// Pick point and pallet slots for an arm from the catalogue, in the frame of its
/// base. The planner turned the base half way between the pick point and the
/// drop area, which tells us which pick point it chose.
fn bought_arm_cell(base: [f64; 3], job: &Job, layout: &ConfirmedLayout) -> Option<ArmCell> {
    let toward = |q: P2| (q[1] - base[1]).atan2(q[0] - base[0]);
    let hand = handovers(job, layout).ok()?.into_iter().find(|h| {
        let middle = h
            .pallet
            .map(|p| p.center)
            .or_else(|| h.places.first().map(|p| [p.xyz[0], p.xyz[1]]));
        middle.is_some_and(|m| {
            let a = toward([h.pick.xyz[0], h.pick.xyz[1]]);
            let half = wrap(toward(m) - a) / 2.0;
            wrap(a + half - base[2]).abs() < 1e-6
        })
    })?;
    let far = |p: &ToolPose| p.xyz[0].hypot(p.xyz[1]);
    let mut places: Vec<ToolPose> = hand.places.iter().map(|p| to_base(base, *p)).collect();
    // Layer by layer, far side first, so no item is carried over its neighbours.
    places.sort_by(|a, b| {
        if (a.xyz[2] - b.xyz[2]).abs() < 1e-6 {
            far(b).total_cmp(&far(a))
        } else {
            a.xyz[2].total_cmp(&b.xyz[2])
        }
    });
    Some(ArmCell {
        base,
        pick: to_base(base, hand.pick),
        places,
    })
}

/// Angle brought into −π to π, never −π itself.
pub(crate) fn wrap(a: f64) -> f64 {
    let w = (a + PI).rem_euclid(2.0 * PI) - PI;
    if w == -PI { PI } else { w }
}

/// Change of direction at `b` on the way from `a` to `c`, 0 to π.
pub(crate) fn bend(a: P2, b: P2, c: P2) -> f64 {
    let heading = |p: P2, q: P2| (q[1] - p[1]).atan2(q[0] - p[0]);
    wrap(heading(b, c) - heading(a, b)).abs()
}

pub(crate) fn dist(a: P2, b: P2) -> f64 {
    // Several times faster than `hypot`, and no hall is big enough to overflow.
    let d = [a[0] - b[0], a[1] - b[1]];
    (d[0] * d[0] + d[1] * d[1]).sqrt()
}

pub(crate) fn lerp(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Points along a line, ends included, no further apart than `step`.
pub(crate) fn samples(a: P2, b: P2, step: f64) -> impl Iterator<Item = P2> {
    let n = (dist(a, b) / step).ceil().max(1.0) as u32;
    (0..=n).map(move |i| lerp(a, b, f64::from(i) / f64::from(n)))
}
