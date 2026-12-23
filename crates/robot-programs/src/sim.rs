//! A shift in the confirmed hall, played through in steps of 0.05 seconds.
//!
//! The simulator is there to find out what goes wrong: robots that touch
//! something, a battery that runs flat, goods that pile up, robots that block
//! each other. [`LIMITS`] says what it does not look at.

mod report;
mod traffic;

use std::collections::BTreeMap;
use std::fmt;

use robot_planner::cell::foot;
use robot_planner::chargers::{bay, way_in};
use robot_planner::physics::{
    BRAKE_DECEL, CRR, DRIVE_ACCEL, DRIVE_EFFICIENCY, MOBILE_AUX_W, SHARED_SPEED_M_S, SLOW_ZONE_M_S,
    SPEED_SHARE, rolling_force_n, speed_for_field_m_s,
};
use robot_planner::types::{Job, JobKind};
use site_scan::types::{Cell, Obb, StationKind};

use crate::arms::{ArmRun, Pallet};
use crate::context::{Dock, Mobile, P2, Stop, World, dist, samples, stops, wrap};
use crate::drive::{Drive, Motion, Pose, chain_distance, distance_to, footprint, overlap, turn};
use crate::people::{Crowd, PERSON_RADIUS_M};
use crate::types::{Finding, Plan, Severity, SimReport, Step, TrackFrame};
use report::minutes;
use traffic::{LOOK_AGAIN, length};

/// Time step, seconds.
const DT: f64 = 0.05;
/// Steps between two recorded frames: 5 a second.
const FRAME_STEPS: u64 = 4;
/// Extra width on each side of the lane ahead that belongs to the field in front,
/// metres.
const LOOK_ASIDE_M: f64 = 0.1;
/// Nobody may be this close to the sides of a driving robot, or all round one that
/// is about to set off, metres. The side fields of a MiR600 are 350 mm while it
/// drives (user guide 2.0). They shrink to 250 mm once it stands, which only
/// matters for how close people may walk past it.
const SIDE_FIELD_M: f64 = 0.35;
/// A robot sets off again when nobody has been in its way for this long.
const CALM_S: f64 = 1.0;
/// Room between two robots beyond the circles they sweep, metres.
const ROBOT_GAP_M: f64 = 0.1;
/// A robot that has wanted to charge for this long, seconds, or has less than this
/// left, asks the others for the way there and queues.
const CHARGE_SOON_S: f64 = 600.0;
const NEARLY_FLAT: f64 = 0.12;
/// About one trip with loading, seconds. A robot that does several jobs turns to
/// a pallet that will be full within this time, and does not leave it for others.
const ONE_TRIP_S: f64 = 150.0;
/// Time to pull in to a charger, or out of it, with turning, seconds.
const PULL_IN_S: f64 = 20.0;
/// Least time on a charger that is worth the way there, seconds.
const WORTH_CHARGING_S: f64 = 60.0;

/// Somebody takes a full pallet away after this long when no plan covers that
/// job, seconds. An assumption.
const OTHERS_FETCH_S: f64 = 60.0;

/// Code of the finding that a run was too short to show a backlog.
pub(crate) const TOO_SHORT: &str = "run_too_short";

/// What the simulation leaves out, in plain words for the owner.
pub const LIMITS: &[&str] = &[
    "This is a simulation on a computer. No robot has run this program.",
    "Nothing breaks down, no item is dropped and no goods are damaged.",
    "People walk round robots when they walk, and stand still when they work. Nobody runs, trips or looks at a phone.",
    "The scanners of the robots see everybody in front of them. A real robot needs a certified safety check.",
    "The reach of a fixed arm is not checked against people. It needs a fence or a scanner.",
    "Robots turn on the spot. A pallet truck needs a wider bend than that.",
    "The last bit, with forks or a deck under the load, counts as time and is not drawn.",
    "Batteries lose the energy for driving on a level floor and for the electronics. Slopes, cold and charging losses are left out.",
];

/// How a shift is played through.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SimOptions {
    pub hours: f64,
    /// The same seed gives the same shift, step by step.
    pub seed: u64,
    /// People walking about.
    pub people: usize,
    /// Seconds from a full pallet leaving to an empty one lying there. Somebody
    /// or a pallet dispenser has to do that. An assumption.
    pub empty_pallet_s: f64,
    /// Share of its first capacity that a battery still holds.
    pub battery_health: f64,
    /// Kinds of robots that do several jobs between them, and how many there
    /// are. All others have as many as their plan says.
    pub shared: Vec<(String, u32)>,
    /// First and last second to record for the viewer.
    pub track_s: [f64; 2],
    /// Breaks the robots on purpose.
    pub faults: Vec<Fault>,
}

/// Something done wrong on purpose, to show that the simulator notices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Fault {
    /// Robots drive on when somebody stands in their way.
    IgnorePeople,
    /// Robots do not wait until the way is free of other robots.
    IgnoreRobots,
    /// A waiting robot never makes way for another one.
    NeverMakeWay,
}

impl SimOptions {
    /// One shift with worn batteries, and people in the aisles if the brief says
    /// so. Tracks cover the first quarter of an hour.
    pub fn for_world(world: &World) -> Self {
        // As many people as the work that stays with people keeps busy.
        let minutes: f64 = world
            .proposal
            .stays_human
            .iter()
            .map(|t| t.labour_min_per_shift)
            .sum();
        let people = minutes / (60.0 * world.brief.shift_h).max(1.0);
        Self {
            hours: world.brief.shift_h,
            seed: 1,
            people: if world.brief.people_share_aisles {
                people.ceil().clamp(2.0, 12.0) as usize
            } else {
                0
            },
            empty_pallet_s: 30.0,
            battery_health: 0.8,
            shared: world.shared_robots(),
            track_s: [0.0, 900.0],
            faults: Vec::new(),
        }
    }
}

/// What a mobile robot is doing. The number is the code in a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[repr(u8)]
pub enum RobotState {
    Idle = 0,
    Driving = 1,
    Loading = 2,
    StoppedForPerson = 3,
    Charging = 4,
    Waiting = 5,
    Blocked = 6,
}

/// Who is who in a track, so a viewer can draw it.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Cast {
    pub mobiles: Vec<CastMobile>,
    pub arms: Vec<CastArm>,
    pub pallets: Vec<CastPallet>,
    pub people: usize,
    pub person_radius_m: f64,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CastMobile {
    pub robot_id: String,
    pub name: String,
    pub job_ids: Vec<String>,
    /// Length and width.
    pub size_m: [f64; 2],
    pub height_m: Option<f64>,
    pub load_m: [f64; 3],
    /// Where it stands out of the way of other robots, if there is such a place.
    pub waiting_place: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CastArm {
    pub robot_id: String,
    pub name: String,
    pub job_id: String,
    pub base: [f64; 3],
    /// Joint values in each frame. 0 for a bought arm: we have no joint model of it.
    pub joints: usize,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CastPallet {
    pub station: String,
    pub full: u32,
}

/// A simulated shift. Robots in `report.utilisation` come in the order of
/// `cast.mobiles`, then `cast.arms`.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SimRun {
    pub report: SimReport,
    pub frames: Vec<TrackFrame>,
    pub cast: Cast,
}

/// A plan that cannot even be started. The checks say more about it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SimError {
    CannotStart { plan: String, why: String },
}

impl fmt::Display for SimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CannotStart { plan, why } => write!(f, "Program {plan} cannot start. {why}"),
        }
    }
}

impl std::error::Error for SimError {}

/// Plays a shift with all these plans running at once.
///
/// Jobs that have no plan simply go on: their goods come and are taken away as
/// the brief says.
///
/// # Errors
/// When a plan names something that is not there, or its robot has no way.
pub fn simulate(plans: &[Plan], world: &World, options: &SimOptions) -> Result<SimRun, SimError> {
    let mut sim = Sim::new(plans, world, options)?;
    let steps = (options.hours.max(0.0) * 3600.0 / DT).round() as u64;
    let mut frames = Vec::new();
    for i in 0..steps {
        sim.t = i as f64 * DT;
        if i % FRAME_STEPS == 0 && (options.track_s[0]..options.track_s[1]).contains(&sim.t) {
            frames.push(sim.frame());
        }
        sim.step();
    }
    sim.t = steps as f64 * DT;
    Ok(SimRun {
        cast: sim.cast(),
        report: sim.report(),
        frames,
    })
}

/// How the loads of a carrying job come to its start.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Feed {
    /// At a steady pace, as the brief says.
    Clock { next_s: f64 },
    /// Full pallets that an arm in this simulation builds.
    Pallet(usize),
    /// Loads that other robots in this simulation put down there.
    Stock,
}

/// One plan for mobile robots.
struct Errand<'a> {
    plan: &'a Plan,
    job: &'a Job,
    unit: Mobile,
    /// For every `go_to`: where it ends, and the lane from the stop before.
    stops: Vec<Stop>,
    feed: Feed,
    every_s: f64,
    /// Loads at the start of the way, and how many of them a robot has come for.
    waiting: u32,
    claimed: u32,
    ready_since_s: f64,
    arrived: u32,
    trips: u32,
    caught_up_s: f64,
    empty_loads: u32,
    timeouts: u32,
    /// Errand that picks up where this one puts down.
    next: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Goal {
    /// The station of the current step.
    Station,
    Charger(usize),
    /// Out of the way of another robot.
    Aside,
    /// As far as the floor is free, to ask again from there.
    Onward,
}

/// What a robot does at a station once it has pulled in.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Task {
    Load(f64),
    Unload(f64),
    Charge(usize),
}

enum Doing {
    /// Between two steps.
    Next,
    /// Wants to drive, and waits for the way to be free of other robots.
    Ask {
        goal: Goal,
        way: Vec<P2>,
    },
    Drive {
        goal: Goal,
        drive: Drive,
    },
    PullIn {
        task: Task,
        way: Vec<P2>,
        drive: Drive,
    },
    Transfer {
        task: Task,
        way: Vec<P2>,
        left_s: f64,
        real: bool,
    },
    BackOut {
        task: Task,
        drive: Drive,
    },
    Pause {
        left_s: f64,
    },
    Listen {
        left_s: f64,
    },
    Flat,
}

struct Rover {
    errands: Vec<usize>,
    /// Errand and step it is on.
    task: Option<(usize, usize)>,
    /// Errand whose load it was last fitted for.
    fitted: usize,
    doing: Doing,
    pose: Pose,
    here: Option<Dock>,
    loaded: bool,
    has_claim: bool,
    aside: Option<P2>,
    /// Robot it makes way for.
    yields_to: Option<usize>,
    /// Robot that is in its way while it asks.
    waits_for: Option<usize>,
    /// When it began to wait for that one.
    waits_since_s: f64,
    /// Longest time that people, and that another robot, kept it standing.
    held: Hold,
    longest_hold: Option<Hold>,
    longest_block: Option<Hold>,
    battery: Option<Battery>,
    state: RobotState,
    calm_s: f64,
    /// Time steps it has been waiting for a free way.
    blocked: u32,
    moved: bool,
    /// Time steps since it last moved.
    still: u32,
    last_speed: f64,
    /// Seconds spent in each [`RobotState`].
    spent_s: [f64; 7],
    /// Energy taken out of the battery, and time since it first wanted to charge.
    used_wh: f64,
    wants_charge_s: f64,
    lowest_battery: f64,
    charge_visits: u32,
    touching: Vec<Touch>,
}

#[derive(Debug, Clone, Copy)]
struct Battery {
    full_wh: f64,
    level: f64,
}

/// A stretch of time that a robot stood where it did not want to.
#[derive(Debug, Clone, Copy)]
struct Hold {
    why: RobotState,
    seconds: f64,
    at: P2,
    t: f64,
    /// Robot that was in the way.
    by: Option<usize>,
}

/// Somebody close to a robot.
#[derive(Debug, Clone, Copy)]
struct Near {
    gap_m: f64,
    robot: usize,
    at: P2,
    t: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Touch {
    Person(usize),
    Robot(usize),
    Thing,
}

struct Sim<'a> {
    world: &'a World<'a>,
    options: &'a SimOptions,
    t: f64,
    errands: Vec<Errand<'a>>,
    rovers: Vec<Rover>,
    arms: Vec<ArmRun<'a>>,
    pallets: Vec<Pallet>,
    crowd: Crowd,
    crowd_at: Vec<P2>,
    feet: Vec<Obb>,
    /// Open floor every half metre, where a robot can step aside.
    spots: Vec<P2>,
    ways: BTreeMap<(usize, [i64; 4]), Option<Vec<P2>>>,
    /// The same for the last metres into a charger.
    ways_in: BTreeMap<(usize, usize), Option<Vec<P2>>>,
    collisions: u32,
    first_collision: Option<String>,
    stops: u32,
    /// Closest anybody came to a robot that moved, and to one that stood.
    closest: [Option<Near>; 2],
    findings: Vec<Finding>,
}

impl<'a> Sim<'a> {
    fn new(
        plans: &'a [Plan],
        world: &'a World<'a>,
        options: &'a SimOptions,
    ) -> Result<Self, SimError> {
        let (mut errands, mut arms, mut pallets) = (Vec::new(), Vec::new(), Vec::new());
        for plan in plans {
            let no = |why: String| SimError::CannotStart {
                plan: plan.id.clone(),
                why,
            };
            let job = world
                .job(&plan.job_id)
                .ok_or_else(|| no(format!("There is no job {}.", plan.job_id)))?;
            if let Some(unit) = world.mobile(job, &plan.robot_id) {
                errands.push(Errand::new(plan, job, unit, world).map_err(no)?);
            } else if let Some(arm) = world.arm(job, &plan.robot_id) {
                let pallet = ArmRun::pallet_for(job).map(|p| {
                    pallets.push(p);
                    pallets.len() - 1
                });
                arms.push(ArmRun::new(plan, job, arm, pallet));
            } else {
                return Err(no(format!(
                    "{} cannot do the job {}, or its maker does not give its size.",
                    plan.robot_id, job.label
                )));
            }
        }
        connect(&mut errands, &mut pallets, world);
        let stops = errands.iter().flat_map(|e| e.stops.iter().flatten());
        let docks: Vec<P2> = stops.flat_map(|(d, _)| [d.lane, d.stop]).collect();
        let mut sim = Self {
            crowd: Crowd::new(world, options.people, options.seed, &docks),
            feet: arms.iter().map(|a| foot(a.arm.cell.base)).collect(),
            world,
            options,
            t: 0.0,
            errands,
            rovers: Vec::new(),
            arms,
            pallets,
            crowd_at: Vec::new(),
            spots: open_floor(world, 0.5),
            ways: BTreeMap::new(),
            ways_in: BTreeMap::new(),
            collisions: 0,
            first_collision: None,
            stops: 0,
            closest: [None; 2],
            findings: Vec::new(),
        };
        sim.add_rovers();
        Ok(sim)
    }

    /// Puts the robots on the floor, away from each other.
    fn add_rovers(&mut self) {
        let mut fleets: Vec<(Vec<usize>, u32)> = Vec::new();
        let shared = |id: &str| self.options.shared.iter().find(|s| s.0 == id);
        for (i, e) in self.errands.iter().enumerate() {
            let id = &e.plan.robot_id;
            let same = fleets
                .iter_mut()
                .find(|f| self.errands[f.0[0]].plan.robot_id == *id && shared(id).is_some());
            match same {
                Some(fleet) => {
                    fleet.0.push(i);
                    fleet.1 += e.plan.units;
                }
                None => fleets.push((vec![i], e.plan.units)),
            }
        }
        for f in &mut fleets {
            if let Some((_, most)) = shared(&self.errands[f.0[0]].plan.robot_id) {
                f.1 = f.1.min(*most);
            }
        }
        let all_lanes = self.lanes(&fleets);
        let dock_lanes: Vec<Vec<P2>> = {
            let stops = self.errands.iter().flat_map(|e| e.stops.iter().flatten());
            stops.map(|(_, lane)| lane.clone()).collect()
        };
        for (errands, count) in fleets {
            for k in 0..count as usize {
                let home = errands[k % errands.len()];
                let unit = &self.errands[home].unit;
                let battery = unit.battery_wh.map(|wh| Battery {
                    full_wh: (wh * self.options.battery_health).max(1.0),
                    level: 1.0,
                });
                let aside = self
                    .waiting_place(home, &all_lanes)
                    .or_else(|| self.waiting_place(home, &dock_lanes))
                    .or_else(|| self.waiting_place(home, &[]));
                let start = aside.or_else(|| self.free_stop(&errands, home));
                self.rovers.push(Rover {
                    errands: errands.clone(),
                    task: None,
                    fitted: home,
                    doing: Doing::Next,
                    pose: Pose {
                        at: start.unwrap_or_default(),
                        yaw: 0.0,
                        speed: 0.0,
                    },
                    here: None,
                    loaded: false,
                    has_claim: false,
                    aside,
                    yields_to: None,
                    waits_for: None,
                    waits_since_s: 0.0,
                    held: Hold {
                        why: RobotState::Idle,
                        seconds: 0.0,
                        at: [0.0; 2],
                        t: 0.0,
                        by: None,
                    },
                    longest_hold: None,
                    longest_block: None,
                    battery,
                    state: RobotState::Idle,
                    calm_s: CALM_S,
                    blocked: 0,
                    moved: false,
                    still: 0,
                    last_speed: 0.0,
                    spent_s: [0.0; 7],
                    used_wh: 0.0,
                    wants_charge_s: 0.0,
                    lowest_battery: 1.0,
                    charge_visits: 0,
                    touching: Vec::new(),
                });
            }
        }
    }

    /// Every lane the robots of these fleets may use, pulling in included.
    fn lanes(&mut self, fleets: &[(Vec<usize>, u32)]) -> Vec<Vec<P2>> {
        let mut lanes: Vec<Vec<P2>> = Vec::new();
        for (errands, _) in fleets {
            let first = errands[0];
            let mut ends: Vec<P2> = Vec::new();
            for e in errands {
                for (dock, lane) in self.errands[*e].stops.iter().flatten() {
                    lanes.push(lane.iter().copied().chain([dock.stop]).collect());
                    if ends.iter().all(|p| dist(*p, dock.lane) > 0.5) {
                        ends.push(dock.lane);
                    }
                }
            }
            let (id, size) = {
                let e = &self.errands[first];
                (e.plan.robot_id.clone(), e.unit.size_m)
            };
            for site in &self.world.proposal.chargers {
                let way = way_in(&self.world.map, site, size);
                if let Some(way) = way.filter(|_| site.serves.contains(&id)) {
                    ends.push(way[0]);
                    lanes.push(way);
                }
            }
            for (i, from) in ends.iter().enumerate() {
                for to in &ends[i + 1..] {
                    lanes.extend(self.way(first, *from, *to));
                }
            }
        }
        lanes
    }

    /// A spot near its work where a robot is in nobody's way. `None` when the
    /// hall has none.
    fn waiting_place(&mut self, home: usize, lanes: &[Vec<P2>]) -> Option<P2> {
        let near = self.errands[home].stops.iter().flatten().next()?.0.lane;
        let room = self.errands[home].unit.sweep_m() + ROBOT_GAP_M;
        let widest = self
            .errands
            .iter()
            .map(|e| e.unit.sweep_m() + ROBOT_GAP_M)
            .fold(0.0, f64::max);
        let taken: Vec<P2> = self.rovers.iter().map(|r| r.pose.at).collect();
        let mut spots = open_floor(self.world, 0.5);
        spots.retain(|p| {
            self.world.map.clearance_at(*p) > room + 0.05
                && self.may_wait_at(*p, room)
                && taken.iter().all(|t| dist(*p, *t) > room + widest)
                && lanes
                    .iter()
                    .all(|l| chain_distance(&[*p], l) > room + widest)
        });
        spots.sort_by(|a, b| dist(*a, near).total_cmp(&dist(*b, near)));
        spots.into_iter().take(20).find(|p| {
            self.way(home, near, *p).is_some_and(|way| {
                let past = |t: &P2| chain_distance(&way, &[*t]) > room + widest;
                taken.iter().all(past)
            })
        })
    }

    /// Whether a robot that stands here is in the way of nobody at work, and of
    /// nobody who comes through a door.
    fn may_wait_at(&self, p: P2, radius_m: f64) -> bool {
        self.crowd.leaves_free(p, radius_m) && self.world.keeps_doors_free(p, radius_m)
    }

    /// The lane end of a station where no robot stands yet.
    fn free_stop(&self, errands: &[usize], home: usize) -> Option<P2> {
        let ends = |e: &usize| {
            let stops = self.errands[*e].stops.iter().flatten();
            stops.map(|(d, _)| d.lane).collect::<Vec<_>>()
        };
        let all: Vec<P2> = ends(&home)
            .into_iter()
            .chain(errands.iter().flat_map(ends))
            .collect();
        let room = self.errands[home].unit.sweep_m() * 2.0 + ROBOT_GAP_M;
        all.iter()
            .find(|p| self.rovers.iter().all(|r| dist(**p, r.pose.at) > room))
            .or(all.first())
            .copied()
    }

    /// Way over the floor, worked out once.
    fn way(&mut self, errand: usize, from: P2, to: P2) -> Option<Vec<P2>> {
        let mm = |v: f64| (v * 1000.0).round() as i64;
        let key = (errand, [mm(from[0]), mm(from[1]), mm(to[0]), mm(to[1])]);
        let (world, unit) = (self.world, &self.errands[errand].unit);
        self.ways
            .entry(key)
            .or_insert_with(|| {
                if dist(from, to) < 0.01 {
                    Some(vec![from, to])
                } else {
                    world.way(unit, from, to)
                }
            })
            .clone()
    }

    fn step(&mut self) {
        for p in &mut self.pallets {
            if p.by_hand && p.is_full() && self.t - p.full_since_s >= OTHERS_FETCH_S {
                p.present = false;
                p.back_at_s = Some(self.t + self.options.empty_pallet_s);
            }
            p.step(self.t);
        }
        for e in &mut self.errands {
            let Feed::Clock { next_s } = &mut e.feed else {
                continue;
            };
            if self.t >= *next_s {
                *next_s += e.every_s;
                if e.waiting == e.claimed {
                    e.ready_since_s = self.t;
                }
                e.waiting += 1;
                e.arrived += 1;
            }
        }
        for i in 0..self.errands.len() {
            if self.ready(i) == 0 {
                self.errands[i].caught_up_s = self.t;
            }
        }
        for a in &mut self.arms {
            a.step(self.t, DT, &mut self.pallets);
        }
        self.crowd_at.clear();
        self.crowd_at.extend(self.crowd.positions());
        for r in 0..self.rovers.len() {
            self.rovers[r].moved = false;
            self.act(r);
            let rover = &mut self.rovers[r];
            rover.still = if rover.moved { 0 } else { rover.still + 1 };
            self.use_battery(r);
        }
        self.look_for_contact();
        let robots: Vec<(Obb, Option<P2>)> = self
            .rovers
            .iter()
            .map(|r| {
                let (s, c) = r.pose.yaw.sin_cos();
                let back = matches!(r.doing, Doing::BackOut { .. });
                let v = if back { -r.pose.speed } else { r.pose.speed };
                let moves = r.moved.then_some([v * c, v * s]);
                (footprint(&r.pose, self.size(r)), moves)
            })
            .collect();
        self.crowd.step(DT, &self.world.map, &robots);
    }

    fn size(&self, r: &Rover) -> [f64; 2] {
        let unit = &self.errands[r.fitted].unit;
        if r.loaded { unit.loaded_m } else { unit.size_m }
    }

    /// Loads that wait and that no robot has come for.
    fn ready(&self, errand: usize) -> u32 {
        let e = &self.errands[errand];
        let there = match e.feed {
            Feed::Pallet(p) => u32::from(self.pallets[p].is_full()),
            _ => e.waiting,
        };
        there.saturating_sub(e.claimed)
    }

    /// Seconds until a load is ready. Negative when one has been waiting.
    fn ready_in(&self, errand: usize) -> f64 {
        let e = &self.errands[errand];
        let ready = self.ready(errand) > 0;
        match e.feed {
            Feed::Pallet(p) => {
                let pallet = &self.pallets[p];
                if ready {
                    pallet.full_since_s - self.t
                } else {
                    let arm = self.arms.iter().find(|a| a.pallet == Some(p));
                    let left = pallet.full.saturating_sub(pallet.items);
                    f64::from(left) * arm.map_or(0.0, |a| a.every_s)
                }
            }
            _ if ready => e.ready_since_s - self.t,
            Feed::Clock { next_s } => next_s - self.t,
            Feed::Stock => f64::INFINITY,
        }
    }

    /// The errand a free robot should turn to.
    fn choose(&self, r: usize) -> Option<usize> {
        let mine = &self.rovers[r].errands;
        if let [only] = mine.as_slice() {
            return Some(*only);
        }
        mine.iter()
            .copied()
            .filter(|e| self.is_wanted(*e, r))
            .map(|e| {
                // An arm that stands still for a full pallet stops a whole line,
                // so that comes first, and a little ahead of time.
                let pallet = matches!(self.errands[e].feed, Feed::Pallet(_));
                let soon = self.ready_in(e);
                let first = pallet && soon < ONE_TRIP_S;
                // Two robots cannot load at one place at the same time, so any other
                // job goes before one where another robot still does.
                let queue = if self.is_loading(e, r) { 1e6 } else { 0.0 };
                (if first { soon - 1e6 } else { soon } + queue, e)
            })
            .filter(|(s, _)| s.is_finite())
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, e)| e)
    }

    /// Seconds until an arm needs this robot for a full pallet, and the errand.
    fn pallet_in(&self, r: usize) -> Option<(f64, usize)> {
        let from_arm = |e: &&usize| matches!(self.errands[**e].feed, Feed::Pallet(_));
        let mine = self.rovers[r].errands.iter().filter(from_arm);
        mine.filter(|e| self.is_wanted(**e, r))
            .map(|e| (self.ready_in(*e), *e))
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Seconds from a charger to the start of an errand.
    fn back_in(&mut self, r: usize, charger: usize, errand: usize) -> f64 {
        let fitted = self.rovers[r].fitted;
        let from = self.charger_way(fitted, charger).map(|way| way[0]);
        let pick_up = self.errands[errand].stops.iter().flatten().next();
        let to = pick_up.map(|(dock, _)| dock.lane);
        let way = from.zip(to).and_then(|(a, b)| self.way(fitted, a, b));
        PULL_IN_S + way.map_or(0.0, |way| drive_s(&way))
    }

    /// Whether a robot on the charger should go: it is full enough, or an arm needs
    /// it and it has as much as when it began to look for a charger.
    fn has_charged(&mut self, r: usize, charger: usize) -> bool {
        let Some(b) = self.rovers[r].battery else {
            return true;
        };
        let plan = self.errands[self.rovers[r].fitted].plan;
        if b.level >= plan.charge_until.unwrap_or(1.0).min(1.0) {
            return true;
        }
        if b.level < plan.charge_below.unwrap_or(1.0) {
            return false;
        }
        let next = self.pallet_in(r);
        next.is_some_and(|(left_s, e)| left_s < self.back_in(r, charger, e))
    }

    /// Whether another robot is at the start of an errand, or on the way there.
    fn is_loading(&self, errand: usize, r: usize) -> bool {
        let mut others = self.rovers.iter().enumerate().filter(|(i, _)| *i != r);
        others.any(|(_, o)| !o.loaded && o.task.is_some_and(|t| t.0 == errand))
    }

    /// Whether one more robot is of use on an errand: a load waits that nobody
    /// is on the way for, or nobody is there yet for the next one.
    fn is_wanted(&self, errand: usize, r: usize) -> bool {
        let coming = |(i, o): &(usize, &Rover)| {
            *i != r && !o.loaded && !o.has_claim && o.task.is_some_and(|t| t.0 == errand)
        };
        let others = self.rovers.iter().enumerate().filter(coming).count();
        others < self.ready(errand).max(1) as usize
    }

    /// One time step in the life of a robot.
    fn act(&mut self, r: usize) {
        // Steps that take no time follow each other at once, within reason.
        for _ in 0..64 {
            if !self.act_once(r) {
                break;
            }
        }
        let rover = &mut self.rovers[r];
        rover.state = match (&rover.doing, rover.state) {
            (Doing::Drive { .. }, RobotState::StoppedForPerson)
            | (Doing::PullIn { .. }, RobotState::StoppedForPerson)
            | (Doing::BackOut { .. }, RobotState::StoppedForPerson) => RobotState::StoppedForPerson,
            (Doing::Drive { .. }, _) => RobotState::Driving,
            (Doing::PullIn { .. } | Doing::Transfer { .. } | Doing::BackOut { .. }, _) => {
                match rover.doing {
                    Doing::Transfer {
                        task: Task::Charge(_),
                        ..
                    } => RobotState::Charging,
                    _ => RobotState::Loading,
                }
            }
            (Doing::Ask { .. } | Doing::Flat, _) => RobotState::Blocked,
            (Doing::Pause { .. } | Doing::Listen { .. }, _) => RobotState::Waiting,
            (Doing::Next, _) => RobotState::Idle,
        };
        rover.spent_s[rover.state as usize] += DT;
        let before = if rover.held.why == rover.state {
            rover.held.seconds
        } else {
            0.0
        };
        rover.held = Hold {
            why: rover.state,
            seconds: before + DT,
            at: rover.pose.at,
            t: self.t,
            by: rover.waits_for,
        };
        let longest = match rover.state {
            RobotState::StoppedForPerson => &mut rover.longest_hold,
            RobotState::Blocked => &mut rover.longest_block,
            _ => return,
        };
        if longest.is_none_or(|h| rover.held.seconds > h.seconds) {
            *longest = Some(rover.held);
        }
    }

    /// `true` when it finished something and may go straight on.
    fn act_once(&mut self, r: usize) -> bool {
        let doing = std::mem::replace(&mut self.rovers[r].doing, Doing::Next);
        match doing {
            Doing::Next => self.next_step(r),
            Doing::Ask { goal, way } => self.ask(r, goal, way),
            Doing::Drive { goal, mut drive } => {
                if self.roll(r, &mut drive) {
                    self.arrive(r, goal);
                    return true;
                }
                self.rovers[r].doing = Doing::Drive { goal, drive };
                false
            }
            Doing::PullIn {
                task,
                way,
                mut drive,
            } => {
                if !self.roll(r, &mut drive) {
                    self.rovers[r].doing = Doing::PullIn { task, way, drive };
                    return false;
                }
                let (left_s, real) = self.start_transfer(r, task);
                self.rovers[r].doing = Doing::Transfer {
                    task,
                    way,
                    left_s,
                    real,
                };
                true
            }
            Doing::Transfer {
                task,
                mut way,
                left_s,
                real,
            } => {
                let done = match task {
                    Task::Charge(c) => self.has_charged(r, c),
                    _ => left_s <= 0.0,
                };
                if !done {
                    self.rovers[r].doing = Doing::Transfer {
                        task,
                        way,
                        left_s: left_s - DT,
                        real,
                    };
                    return false;
                }
                self.end_transfer(r, task, real);
                way.reverse();
                self.rovers[r].doing = Doing::BackOut {
                    task,
                    drive: Drive::creep(&way, true),
                };
                true
            }
            Doing::BackOut { task, mut drive } => {
                if !self.roll(r, &mut drive) {
                    self.rovers[r].doing = Doing::BackOut { task, drive };
                    return false;
                }
                self.leave(r, task);
                true
            }
            Doing::Pause { left_s } => {
                if left_s > 0.0 {
                    self.rovers[r].doing = Doing::Pause {
                        left_s: left_s - DT,
                    };
                    return false;
                }
                self.step_done(r)
            }
            Doing::Listen { left_s } => self.listen(r, left_s),
            Doing::Flat => {
                self.rovers[r].doing = Doing::Flat;
                false
            }
        }
    }

    /// Goes on to the next step of the program.
    fn step_done(&mut self, r: usize) -> bool {
        if let Some(t) = &mut self.rovers[r].task {
            t.1 += 1;
        }
        true
    }

    /// Starts whatever comes next. The robot is between two steps.
    fn next_step(&mut self, r: usize) -> bool {
        // It stays aside until the robot it made way for has set off.
        if let Some(o) = self.rovers[r].yields_to {
            if matches!(self.rovers[o].doing, Doing::Ask { .. }) {
                return false;
            }
            self.rovers[r].yields_to = None;
        }
        let at_start = self.rovers[r].task.is_none_or(|t| t.1 == 0);
        if at_start && !self.rovers[r].loaded && self.go_charging(r) {
            return true;
        }
        let Some((errand, pc)) = self.rovers[r].task else {
            let Some(e) = self.choose(r) else {
                return self.leave_the_door(r);
            };
            let rover = &mut self.rovers[r];
            (rover.task, rover.fitted) = (Some((e, 0)), e);
            return true;
        };
        let plan = self.errands[errand].plan;
        let Some(step) = plan.steps.get(pc) else {
            self.rovers[r].task = None;
            // An empty program must not spin.
            return !plan.steps.is_empty();
        };
        match step {
            Step::GoTo { .. } => {
                let Some((dock, lane)) = self.errands[errand].stops[pc].clone() else {
                    return self.step_done(r);
                };
                if self.rovers[r].here.as_ref() == Some(&dock) {
                    return self.step_done(r);
                }
                let at = self.rovers[r].pose.at;
                let way = if lane.first().is_some_and(|p| dist(*p, at) < 0.02) {
                    Some(lane)
                } else {
                    self.way(errand, at, dock.lane)
                };
                match way {
                    Some(way) => {
                        self.rovers[r].doing = Doing::Ask {
                            goal: Goal::Station,
                            way,
                        };
                        true
                    }
                    None => {
                        self.report_once(
                            Severity::Error,
                            "no_way",
                            format!(
                                "{} finds no way wide enough to {} from where it stands.",
                                self.errands[errand].unit.name,
                                self.world.label(&dock.station)
                            ),
                        );
                        false
                    }
                }
            }
            Step::Load { seconds } | Step::Unload { seconds } => {
                let task = if matches!(step, Step::Load { .. }) {
                    Task::Load(*seconds)
                } else {
                    Task::Unload(*seconds)
                };
                let Some(dock) = self.rovers[r].here.clone() else {
                    return self.step_done(r);
                };
                let at = self.rovers[r].pose.at;
                self.pull_in(r, task, vec![at, dock.stop]);
                true
            }
            Step::WaitFor { timeout_s, .. } => {
                self.rovers[r].doing = Doing::Listen { left_s: *timeout_s };
                true
            }
            Step::Wait { seconds } => {
                self.rovers[r].doing = Doing::Pause { left_s: *seconds };
                true
            }
            // Arm steps mean nothing to a cart. The checks refuse such a plan.
            Step::Pick { .. } | Step::PlaceOnPallet { .. } | Step::PlaceAt { .. } => {
                self.step_done(r)
            }
        }
    }

    /// A robot with nothing to do does not stand in a door. `false` when it can
    /// stay where it is.
    fn leave_the_door(&mut self, r: usize) -> bool {
        let rover = &self.rovers[r];
        let (at, fitted, aside) = (rover.pose.at, rover.fitted, rover.aside);
        let room = self.errands[fitted].unit.sweep_m() + ROBOT_GAP_M;
        if self.world.keeps_doors_free(at, room) || rover.still % LOOK_AGAIN != 0 {
            return false;
        }
        let spots = self.spots_near(r).into_iter().take(4);
        let free = |sim: &Self, way: &[P2]| sim.blocker(r, &sim.floor(r, way, None)).is_none();
        for to in aside.into_iter().chain(spots) {
            if let Some(way) = self.way(fitted, at, to).filter(|w| free(self, w)) {
                let goal = Goal::Aside;
                self.rovers[r].doing = Doing::Ask { goal, way };
                return true;
            }
        }
        false
    }

    /// `way` leads from where the robot stands to where it stops.
    fn pull_in(&mut self, r: usize, task: Task, way: Vec<P2>) {
        self.rovers[r].doing = Doing::PullIn {
            task,
            drive: Drive::creep(&way, false),
            way,
        };
        let from = self.pallet_at(r, task);
        if let Some(p) = from {
            self.pallets[p].visited = true;
        }
    }

    /// The pallet a robot is about to take, if an arm fills it.
    fn pallet_at(&self, r: usize, task: Task) -> Option<usize> {
        let (errand, _) = self.rovers[r].task?;
        match (task, self.errands[errand].feed) {
            (Task::Load(_), Feed::Pallet(p)) => Some(p),
            _ => None,
        }
    }

    /// Length of a stop at a station, and whether anything is there to be moved.
    fn start_transfer(&mut self, r: usize, task: Task) -> (f64, bool) {
        let errand = self.rovers[r].task.map(|t| t.0);
        match (task, errand) {
            (Task::Load(s), Some(e)) => {
                if !self.rovers[r].has_claim && self.ready(e) > 0 {
                    self.errands[e].claimed += 1;
                    self.rovers[r].has_claim = true;
                }
                let real = self.rovers[r].has_claim && !self.rovers[r].loaded;
                if !real {
                    self.errands[e].empty_loads += 1;
                }
                (s, real)
            }
            (Task::Unload(s), _) => (s, self.rovers[r].loaded),
            (Task::Charge(_), _) => {
                self.rovers[r].charge_visits += 1;
                self.rovers[r].wants_charge_s = 0.0;
                (0.0, true)
            }
            (Task::Load(s), None) => (s, false),
        }
    }

    fn end_transfer(&mut self, r: usize, task: Task, real: bool) {
        let Some((errand, _)) = self.rovers[r].task.filter(|_| real) else {
            return;
        };
        match task {
            Task::Load(_) => {
                let e = &mut self.errands[errand];
                e.claimed -= 1;
                match e.feed {
                    Feed::Pallet(p) => {
                        let pallet = &mut self.pallets[p];
                        (pallet.present, pallet.items) = (false, 0);
                        e.arrived += 1;
                    }
                    _ => e.waiting = e.waiting.saturating_sub(1),
                }
                let rover = &mut self.rovers[r];
                (rover.loaded, rover.has_claim) = (true, false);
            }
            Task::Unload(_) => {
                self.rovers[r].loaded = false;
                self.errands[errand].trips += 1;
                if let Some(n) = self.errands[errand].next {
                    if self.ready(n) == 0 {
                        self.errands[n].ready_since_s = self.t;
                    }
                    self.errands[n].waiting += 1;
                    self.errands[n].arrived += 1;
                }
            }
            Task::Charge(_) => {}
        }
    }

    /// Back in the lane after a stop.
    fn leave(&mut self, r: usize, task: Task) {
        if let Some(p) = self.pallet_at(r, task) {
            let (t, wait) = (self.t, self.options.empty_pallet_s);
            let pallet = &mut self.pallets[p];
            pallet.visited = false;
            if !pallet.present && pallet.back_at_s.is_none() {
                pallet.back_at_s = Some(t + wait);
            }
        }
        if !matches!(task, Task::Charge(_)) {
            self.step_done(r);
        }
    }

    /// Waits for a signal. For a cart every signal means: a load is ready.
    fn listen(&mut self, r: usize, left_s: f64) -> bool {
        let Some((errand, _)) = self.rovers[r].task else {
            return true;
        };
        if self.rovers[r].loaded || self.ready(errand) > 0 {
            if !self.rovers[r].loaded {
                self.errands[errand].claimed += 1;
                self.rovers[r].has_claim = true;
            }
            return self.step_done(r);
        }
        if left_s <= 0.0 {
            self.errands[errand].timeouts += 1;
            self.rovers[r].task = None;
            return true;
        }
        if self.go_charging(r) {
            return true;
        }
        // One robot for several jobs does not stand and wait while other work is there.
        let other = self.rovers[r]
            .errands
            .iter()
            .any(|e| *e != errand && self.is_wanted(*e, r) && self.ready(*e) > 0);
        if other && self.ready_in(errand) > ONE_TRIP_S {
            self.rovers[r].task = None;
            return true;
        }
        self.rovers[r].doing = Doing::Listen {
            left_s: left_s - DT,
        };
        false
    }

    /// Way into a charger, worked out once.
    fn charger_way(&mut self, errand: usize, charger: usize) -> Option<Vec<P2>> {
        let (world, size) = (self.world, self.errands[errand].unit.size_m);
        let site = &world.proposal.chargers[charger];
        let known = self.ways_in.entry((errand, charger));
        known
            .or_insert_with(|| way_in(&world.map, site, size))
            .clone()
    }

    /// Sends a robot with a low battery to a charger. `false` when it can go on.
    fn go_charging(&mut self, r: usize) -> bool {
        let rover = &self.rovers[r];
        let fitted = rover.fitted;
        let plan = self.errands[fitted].plan;
        let (Some(b), Some(below)) = (rover.battery, plan.charge_below) else {
            return false;
        };
        if b.level > below {
            return false;
        }
        let at = rover.pose.at;
        let queues = b.level < NEARLY_FLAT || rover.wants_charge_s > CHARGE_SOON_S;
        // An arm that waits for this robot stops a whole line. While the battery can
        // wait, it is charged between two pallets.
        let next = self.pallet_in(r).filter(|_| b.level > below - 0.1);
        let size = self.errands[fitted].unit.size_m;
        let chargers = &self.world.proposal.chargers;
        let mine: Vec<usize> = (0..chargers.len())
            .filter(|c| chargers[*c].serves.contains(&plan.robot_id))
            .collect();
        let (mut queue, mut has_way) = (None, false);
        for c in &mine {
            let site = &self.world.proposal.chargers[*c];
            let into = self.charger_way(fitted, *c);
            let Some(way) = into.and_then(|into| self.way(fitted, at, into[0])) else {
                continue;
            };
            has_way = true;
            if let Some((left_s, e)) = next {
                let there_s = drive_s(&way) + PULL_IN_S + WORTH_CHARGING_S;
                if left_s < there_s + self.back_in(r, *c, e) {
                    continue;
                }
            }
            let floor = self.floor(r, &way, Some(bay(site, size)));
            if self.blocker(r, &floor).is_none() {
                queue = Some((*c, way));
                break;
            }
            if queues {
                queue = queue.or(Some((*c, way)));
            }
        }
        let Some((c, way)) = queue else {
            if !has_way && !mine.is_empty() && b.level < below - 0.1 {
                self.report_once(
                    Severity::Error,
                    "cannot_charge",
                    format!(
                        "{} stands {} and has no way wide enough from there to its charging station.",
                        self.name(r),
                        self.place(at)
                    ),
                );
            }
            return false;
        };
        let rover = &mut self.rovers[r];
        rover.task = None;
        rover.doing = Doing::Ask {
            goal: Goal::Charger(c),
            way,
        };
        true
    }

    fn arrive(&mut self, r: usize, goal: Goal) {
        match goal {
            Goal::Station => {
                let dock = self.rovers[r].task.and_then(|(e, pc)| {
                    let stop = self.errands[e].stops.get(pc)?.as_ref()?;
                    Some(stop.0.clone())
                });
                self.rovers[r].here = dock;
                self.step_done(r);
            }
            Goal::Charger(c) => {
                if let Some(way) = self.charger_way(self.rovers[r].fitted, c) {
                    self.pull_in(r, Task::Charge(c), way);
                }
            }
            Goal::Aside | Goal::Onward => {}
        }
    }

    /// Moves a robot along for one time step. `true` once it has arrived.
    fn roll(&mut self, r: usize, drive: &mut Drive) -> bool {
        let motion = drive.next(&self.rovers[r].pose);
        let blind = self.options.faults.contains(&Fault::IgnorePeople);
        let size = self.size(&self.rovers[r]);
        let pose = self.rovers[r].pose;
        // Fastest speed at which it can still stop before the nearest person.
        let cap = match motion {
            Motion::Arrived => return true,
            _ if blind => f64::INFINITY,
            Motion::Turn { to } => {
                // The corners it moves through in the next half second.
                let turn = wrap(to - pose.yaw).clamp(-0.3, 0.3);
                let bodies: Vec<Obb> = [0.0, 0.5, 1.0]
                    .map(|t| pose.yaw + t * turn)
                    .map(|yaw| footprint(&Pose { yaw, ..pose }, size))
                    .to_vec();
                let mut people = self.crowd_at.iter();
                if people.any(|p| in_side_field(&bodies, *p)) {
                    0.0
                } else {
                    f64::INFINITY
                }
            }
            Motion::Roll { heading, .. } => self.look_ahead(&pose, size, heading, drive),
        };
        let rover = &mut self.rovers[r];
        if cap < 0.05 {
            // Waiting for somebody to pass before it sets off is no stop.
            if rover.state != RobotState::StoppedForPerson && rover.still == 0 {
                self.stops += 1;
            }
            rover.state = RobotState::StoppedForPerson;
            rover.calm_s = 0.0;
        } else if rover.calm_s < CALM_S {
            rover.calm_s += DT;
        }
        let held = rover.calm_s < CALM_S;
        if !held && rover.state == RobotState::StoppedForPerson {
            rover.state = RobotState::Driving;
        }
        match motion {
            Motion::Turn { to } => {
                rover.pose.speed = 0.0;
                if !held {
                    turn(&mut rover.pose, to, DT);
                    rover.moved = true;
                }
            }
            Motion::Roll { speed, .. } => {
                let want = if held { 0.0 } else { speed.min(cap) };
                let v = rover.pose.speed;
                rover.pose.speed = if v <= want {
                    want.min(v + DRIVE_ACCEL.value * DT)
                } else if held || cap < speed {
                    want.max(v - BRAKE_DECEL.value * DT)
                } else {
                    want
                };
                let step = rover.pose.speed * DT;
                if step > 0.0 {
                    drive.advance(&mut rover.pose, step, DT);
                    rover.moved = true;
                }
            }
            Motion::Arrived => {}
        }
        false
    }

    /// Fastest speed at which a rolling robot stops before anybody it could touch.
    fn look_ahead(&self, pose: &Pose, size: [f64; 2], heading: f64, drive: &Drive) -> f64 {
        let (s, c) = heading.sin_cos();
        let aside = size[1] / 2.0 + LOOK_ASIDE_M + PERSON_RADIUS_M;
        // The side field goes with the body: from where it is to where it would come
        // to a stop. In a bend the nose of a long robot swings out on the way.
        let to_stop = pose.speed * (pose.speed / (2.0 * BRAKE_DECEL.value) + DT) + 0.05;
        let mut bodies = vec![footprint(pose, size)];
        // Speed of the corner that moves fastest, for a metre a second of the wheels.
        let mut corner = 1.0_f64;
        for metres in [to_stop / 2.0, to_stop] {
            let Some((at, yaw)) = drive.after(metres) else {
                continue;
            };
            let turn = wrap(yaw - pose.yaw);
            let bend = turn.abs() / metres;
            corner = corner.max((1.0 + bend * size[1] / 2.0).hypot(bend * size[0] / 2.0));
            bodies.extend([0.5, 1.0].map(|t| {
                let yaw = pose.yaw + t * turn;
                footprint(&Pose { at, yaw, ..*pose }, size)
            }));
        }
        let mut cap = f64::INFINITY;
        for p in &self.crowd_at {
            let d = [p[0] - pose.at[0], p[1] - pose.at[1]];
            let (ahead, side) = (d[0] * c + d[1] * s, d[1] * c - d[0] * s);
            // It drives away from whoever is behind it, unless its tail swings out
            // towards them in a bend. Before it sets off it looks all round.
            let behind = ahead < -size[0] / 2.0 && pose.speed > 0.0;
            if in_side_field(&bodies, *p) && (!behind || swings_out(&bodies, *p)) {
                return 0.0;
            }
            if ahead <= 0.0 {
                continue;
            }
            cap = cap.min(if side.abs() < aside {
                speed_for_field_m_s(ahead - size[0] / 2.0 - PERSON_RADIUS_M)
            } else {
                // Beside the lane, but one step may bring them into it.
                let gap = distance_to(&bodies[0], *p) - PERSON_RADIUS_M;
                speed_for_field_m_s(gap).max(SLOW_ZONE_M_S.value) / corner
            });
        }
        cap
    }

    fn use_battery(&mut self, r: usize) {
        let rover = &mut self.rovers[r];
        let unit = &self.errands[rover.fitted].unit;
        let Some(b) = &mut rover.battery else {
            return;
        };
        let drawn_w = if rover.moved {
            let mass = unit.robot_kg + if rover.loaded { unit.load.mass_kg } else { 0.0 };
            let gain = (rover.pose.speed - rover.last_speed).max(0.0) / DT;
            let push = rolling_force_n(mass, 0.0, CRR.value) + mass * gain;
            let drive = push * rover.pose.speed / DRIVE_EFFICIENCY.value;
            (MOBILE_AUX_W.value + drive).max(unit.average_w)
        } else {
            MOBILE_AUX_W.value
        };
        let charging = matches!(
            rover.doing,
            Doing::Transfer {
                task: Task::Charge(_),
                ..
            }
        );
        let net_w = if charging {
            unit.charge_w - drawn_w
        } else {
            -drawn_w
        };
        rover.last_speed = rover.pose.speed;
        rover.used_wh += drawn_w * DT / 3600.0;
        b.level = (b.level + net_w * DT / 3600.0 / b.full_wh).clamp(0.0, 1.0);
        rover.lowest_battery = rover.lowest_battery.min(b.level);
        let below = self.errands[rover.fitted].plan.charge_below;
        if below.is_some_and(|l| b.level <= l) && !charging {
            rover.wants_charge_s += DT;
        }
        if b.level <= 0.0 && !matches!(rover.doing, Doing::Flat) {
            let message = self.why_flat(r);
            self.add(Severity::Error, "battery_flat", message);
            let rover = &mut self.rovers[r];
            rover.doing = Doing::Flat;
            rover.pose.speed = 0.0;
        }
    }

    /// Counts every time a moving robot begins to touch something.
    fn look_for_contact(&mut self) {
        for r in 0..self.rovers.len() {
            let rover = &self.rovers[r];
            let body = footprint(&rover.pose, self.size(rover));
            let mut now = Vec::new();
            for (i, p) in self.crowd_at.iter().enumerate() {
                let gap = distance_to(&body, *p) - PERSON_RADIUS_M;
                let closest = &mut self.closest[usize::from(!rover.moved)];
                if closest.is_none_or(|n| gap < n.gap_m) {
                    *closest = Some(Near {
                        gap_m: gap.max(0.0),
                        robot: r,
                        at: rover.pose.at,
                        t: self.t,
                    });
                }
                if gap < 0.0 {
                    now.push(Touch::Person(i));
                }
            }
            if !rover.moved {
                continue;
            }
            for (i, o) in self.rovers.iter().enumerate() {
                if i != r && overlap(&body, &footprint(&o.pose, self.size(o))) {
                    now.push(Touch::Robot(i));
                }
            }
            if self.touches_thing(&body, rover.pose.at) {
                now.push(Touch::Thing);
            }
            let new: Vec<Touch> = now
                .iter()
                .filter(|t| !rover.touching.contains(t))
                .copied()
                .collect();
            if let Some(first) = new.first().filter(|_| self.first_collision.is_none()) {
                let what = match first {
                    Touch::Person(_) => "a person".to_string(),
                    Touch::Robot(o) => self.name(*o),
                    Touch::Thing => "a machine or a wall".to_string(),
                };
                self.first_collision = Some(format!(
                    "The first time, {} touched {what} {} after {}.",
                    self.name(r),
                    self.place(rover.pose.at),
                    minutes(self.t)
                ));
            }
            self.collisions += new.len() as u32;
            self.rovers[r].touching = now;
        }
    }

    fn touches_thing(&self, body: &Obb, at: P2) -> bool {
        if self.world.map.clearance_at(at) > body.half[0].hypot(body.half[1]) {
            return false;
        }
        let grid = &self.world.layout.layout().grid;
        // The map is made of 5 cm squares, so a hair of overlap means nothing.
        let edge = Obb {
            half: body.half.map(|h| (h - 0.02).max(0.0)),
            ..*body
        };
        let corners = edge.corners();
        let on_thing = |p: P2| {
            grid.index(p)
                .is_none_or(|i| grid.cells[i] == Cell::Occupied)
        };
        (0..4).any(|i| samples(corners[i], corners[(i + 1) % 4], 0.05).any(on_thing))
            || self.feet.iter().any(|f| overlap(&edge, f))
    }

    fn name(&self, r: usize) -> String {
        let rover = &self.rovers[r];
        format!("{} no. {}", self.errands[rover.fitted].unit.name, r + 1)
    }

    /// A point on the floor in words, with the nearest station.
    fn place(&self, at: P2) -> String {
        let [x, y] = at;
        let stations = self.world.layout.layout().stations.iter();
        let near = stations
            .map(|s| (distance_to(&s.footprint, at), &s.label))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(String::new(), |(_, label)| format!(" near {label}"));
        format!("at x {x:.1} m, y {y:.1} m{near}")
    }

    fn report_once(&mut self, severity: Severity, code: &str, message: String) {
        if !self.findings.iter().any(|f| f.code == code) {
            self.findings.push(Finding {
                severity,
                step: None,
                code: code.to_string(),
                message,
            });
        }
    }

    fn frame(&self) -> TrackFrame {
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        TrackFrame {
            t_s: round(self.t),
            mobiles: self
                .rovers
                .iter()
                .map(|r| {
                    [
                        round(r.pose.at[0]),
                        round(r.pose.at[1]),
                        round(r.pose.yaw),
                        round(r.battery.map_or(1.0, |b| b.level)),
                        f64::from(u8::from(r.loaded)),
                        f64::from(r.state as u8),
                    ]
                })
                .collect(),
            arms: self
                .arms
                .iter()
                .map(|a| a.track().into_iter().map(round).collect())
                .collect(),
            people: self
                .crowd
                .positions()
                .map(|p| [round(p[0]), round(p[1])])
                .collect(),
            pallets: self
                .pallets
                .iter()
                .map(|p| if p.present { p.items } else { 0 })
                .collect(),
        }
    }

    fn cast(&self) -> Cast {
        Cast {
            mobiles: self
                .rovers
                .iter()
                .map(|r| {
                    let first = &self.errands[r.errands[0]];
                    CastMobile {
                        robot_id: first.plan.robot_id.clone(),
                        name: first.unit.name.clone(),
                        job_ids: r
                            .errands
                            .iter()
                            .map(|e| self.errands[*e].job.id.clone())
                            .collect(),
                        size_m: first.unit.size_m,
                        height_m: first.unit.height_m,
                        load_m: first.unit.load.size_m,
                        waiting_place: r.aside,
                    }
                })
                .collect(),
            arms: self
                .arms
                .iter()
                .map(|a| CastArm {
                    robot_id: a.arm.robot_id.clone(),
                    name: a.arm.name.clone(),
                    job_id: a.job.id.clone(),
                    base: a.arm.cell.base,
                    joints: a.track().len() - 1,
                })
                .collect(),
            pallets: self
                .pallets
                .iter()
                .map(|p| CastPallet {
                    station: p.station.clone(),
                    full: p.full,
                })
                .collect(),
            people: self.crowd.positions().count(),
            person_radius_m: PERSON_RADIUS_M,
        }
    }
}

impl<'a> Errand<'a> {
    fn new(plan: &'a Plan, job: &'a Job, unit: Mobile, world: &World) -> Result<Self, String> {
        let stops = stops(plan, &unit, world)?;
        let per_h = match &job.kind {
            JobKind::Move { trips_per_h, .. } => *trips_per_h,
            _ => 1.0,
        };
        Ok(Self {
            plan,
            job,
            unit,
            stops,
            feed: Feed::Stock,
            every_s: 3600.0 / per_h,
            waiting: 0,
            claimed: 0,
            ready_since_s: 0.0,
            arrived: 0,
            trips: 0,
            caught_up_s: 0.0,
            empty_loads: 0,
            timeouts: 0,
            next: None,
        })
    }

    fn ends(&self) -> [&'a str; 2] {
        match &self.job.kind {
            JobKind::Move { from, to, .. } => [from, to],
            _ => ["", ""],
        }
    }
}

/// Whether somebody is too close to the sides of a robot at one of these places.
fn in_side_field(bodies: &[Obb], person: P2) -> bool {
    let near = SIDE_FIELD_M + PERSON_RADIUS_M;
    // Most people are far away, and the circle round the robot says so at once.
    let close = |o: &&Obb| dist(o.center, person) < o.half[0].hypot(o.half[1]) + near;
    let mut bodies = bodies.iter().filter(close);
    bodies.any(|o| distance_to(o, person) < near)
}

/// Whether a robot comes closer to somebody on its way through these places, the
/// first of which is where it is now.
fn swings_out(bodies: &[Obb], person: P2) -> bool {
    let mut gaps = bodies.iter().map(|o| distance_to(o, person));
    let now = gaps.next().unwrap_or(f64::INFINITY);
    gaps.any(|gap| gap < now - 0.005)
}

/// Seconds that a way takes at the average speed the planner reckons with.
fn drive_s(way: &[P2]) -> f64 {
    length(way) / (SPEED_SHARE.value * SHARED_SPEED_M_S.value)
}

/// Points of the free floor, `step` metres apart.
fn open_floor(world: &World, step: f64) -> Vec<P2> {
    let bounds = &world.layout.layout().bounds;
    let [w, d] = bounds.size();
    let along = |i: u32, k: usize| bounds.min[k] + step * f64::from(i);
    (0..(w / step) as u32)
        .flat_map(|i| (0..(d / step) as u32).map(move |j| (i, j)))
        .map(|(i, j)| [along(i, 0), along(j, 1)])
        .filter(|p| world.map.clearance_at(*p) > 0.0)
        .collect()
}

/// Works out where the loads of each errand come from.
fn connect(errands: &mut [Errand], pallets: &mut [Pallet], world: &World) {
    let ends: Vec<[&str; 2]> = errands.iter().map(Errand::ends).collect();
    for (i, e) in errands.iter_mut().enumerate() {
        let from = ends[i][0];
        // A store has goods in it already. Anywhere else, what one robot brings
        // is what the next one takes.
        let store = world
            .layout
            .layout()
            .station(from)
            .is_some_and(|s| s.kind == StationKind::Storage);
        e.feed = if let Some(p) = pallets.iter().position(|p| p.station == from) {
            pallets[p].by_hand = false;
            Feed::Pallet(p)
        } else if !store && ends.iter().any(|o| o[1] == from) {
            Feed::Stock
        } else {
            // Not all jobs begin at the same moment.
            let share = (0.2 + 0.15 * i as f64).fract();
            Feed::Clock {
                next_s: share * e.every_s,
            }
        };
    }
    let stock: Vec<Option<&str>> = errands
        .iter()
        .zip(&ends)
        .map(|(e, o)| (e.feed == Feed::Stock).then_some(o[0]))
        .collect();
    for (e, o) in errands.iter_mut().zip(&ends) {
        e.next = stock.iter().position(|s| *s == Some(o[1]));
    }
}
