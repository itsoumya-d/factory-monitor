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
use robot_planner::chargers::gate;
use robot_planner::physics::{
    BRAKE_DECEL, CRR, DRIVE_ACCEL, DRIVE_EFFICIENCY, MOBILE_AUX_W, SLOW_ZONE_M_S, rolling_force_n,
    speed_for_field_m_s,
};
use robot_planner::types::{Job, JobKind};
use site_scan::types::{Cell, Obb, StationKind};

use crate::arms::{ArmRun, Pallet};
use crate::context::{Dock, Mobile, P2, SHARP_RAD, Stop, World, bend, dist, samples, stops};
use crate::drive::{Drive, Motion, Pose, chain_distance, distance_to, footprint, overlap, turn};
use crate::people::{Crowd, PERSON_RADIUS_M};
use crate::types::{Finding, Plan, Severity, SimReport, Step, TrackFrame};

/// Time step, seconds.
const DT: f64 = 0.05;
/// Space between a charger and the nose of a robot that docks, metres.
const CHARGER_GAP_M: f64 = 0.15;
/// Steps between two recorded frames: 5 a second.
const FRAME_STEPS: u64 = 4;
/// Extra width on each side in which a robot looks for people, metres.
const LOOK_ASIDE_M: f64 = 0.1;
/// A robot sets off again when nobody has been in its way for this long.
const CALM_S: f64 = 1.0;
/// Room between two robots beyond the circles they sweep, metres.
const ROBOT_GAP_M: f64 = 0.1;
/// Below this a waiting robot queues for a charger that is in use.
const NEARLY_FLAT: f64 = 0.12;
/// About one trip with loading, seconds. A robot that does several jobs turns to
/// a pallet that will be full within this time, and does not leave it for others.
const ONE_TRIP_S: f64 = 150.0;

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
    battery: Option<Battery>,
    state: RobotState,
    calm_s: f64,
    /// Time steps it has been waiting for a free way.
    blocked: u32,
    moved: bool,
    /// Time steps since it last moved.
    still: u32,
    last_speed: f64,
    busy_s: f64,
    touching: Vec<Touch>,
}

#[derive(Debug, Clone, Copy)]
struct Battery {
    full_wh: f64,
    level: f64,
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
    collisions: u32,
    first_collision: Option<String>,
    stops: u32,
    closest_m: Option<f64>,
    charge_visits: u32,
    lowest_battery: Option<f64>,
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
            collisions: 0,
            first_collision: None,
            stops: 0,
            closest_m: None,
            charge_visits: 0,
            lowest_battery: None,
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
                    battery,
                    state: RobotState::Idle,
                    calm_s: CALM_S,
                    blocked: 0,
                    moved: false,
                    still: 0,
                    last_speed: 0.0,
                    busy_s: 0.0,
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
                if site.serves.contains(&id) {
                    lanes.push(vec![gate(site, size), site.position]);
                    ends.push(gate(site, size));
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
                && self.crowd.leaves_free(*p, room)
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
        let robots: Vec<(Obb, P2)> = self
            .rovers
            .iter()
            .map(|r| {
                let (s, c) = r.pose.yaw.sin_cos();
                let back = matches!(r.doing, Doing::BackOut { .. });
                let v = if back { -r.pose.speed } else { r.pose.speed };
                (footprint(&r.pose, self.size(r)), [v * c, v * s])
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
                (if first { soon - 1e6 } else { soon }, e)
            })
            .filter(|(s, _)| s.is_finite())
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, e)| e)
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
        if matches!(
            rover.state,
            RobotState::Driving | RobotState::Loading | RobotState::StoppedForPerson
        ) {
            rover.busy_s += DT;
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
                let done = match (task, self.rovers[r].battery) {
                    (Task::Charge(_), Some(b)) => b.level >= self.charge_until(r),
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
                return false;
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
                self.charge_visits += 1;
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

    fn charge_until(&self, r: usize) -> f64 {
        let plan = self.errands[self.rovers[r].fitted].plan;
        plan.charge_until.unwrap_or(1.0).min(1.0)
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
        let size = self.errands[fitted].unit.size_m;
        let chargers = &self.world.proposal.chargers;
        let mine: Vec<usize> = (0..chargers.len())
            .filter(|c| chargers[*c].serves.contains(&plan.robot_id))
            .collect();
        let mut queue = None;
        for c in &mine {
            let to = self.way_in(*c, &self.errands[fitted].unit)[0];
            let Some(way) = self.way(fitted, at, to) else {
                continue;
            };
            let floor = self.floor(r, &way, Some(self.bay(*c, size)));
            if self.blocker(r, &floor).is_none() {
                queue = Some((*c, way));
                break;
            }
            if b.level < NEARLY_FLAT {
                queue = queue.or(Some((*c, way)));
            }
        }
        let Some((c, way)) = queue else {
            if !mine.is_empty() && b.level < below - 0.1 {
                self.report_once(
                    Severity::Error,
                    "cannot_charge",
                    format!(
                        "{} cannot get to a charging station when its battery is low. The way is too narrow, or the station is always taken.",
                        self.errands[fitted].unit.name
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

    /// Middle of a robot that stands at a charger with its nose to the wall.
    fn bay(&self, charger: usize, size: [f64; 2]) -> P2 {
        let site = &self.world.proposal.chargers[charger];
        let (s, c) = site.yaw.sin_cos();
        let off = size[0] / 2.0 + CHARGER_GAP_M;
        [site.position[0] - c * off, site.position[1] - s * off]
    }

    /// Where a robot turns before it pulls in to a charger, and the way in from
    /// there. Straight in front if there is room to turn, or else a little to the
    /// side, away from a wall beside the charger.
    fn way_in(&self, charger: usize, unit: &Mobile) -> Vec<P2> {
        let site = &self.world.proposal.chargers[charger];
        let (s, c) = site.yaw.sin_cos();
        let bay = self.bay(charger, unit.size_m);
        let front = gate(site, unit.size_m);
        let [long, wide] = unit.size_m;
        let turning = long.hypot(wide) / 2.0 + 0.05;
        let map = &self.world.map;
        for further in [0.0, 0.5, 1.0, 1.5] {
            for aside in [0.0, 0.2, -0.2, 0.4, -0.4, 0.6, -0.6] {
                let p = [
                    front[0] - c * further - s * aside,
                    front[1] - s * further + c * aside,
                ];
                // The last bit is straight, so the contacts meet squarely.
                let square = [bay[0] - c * 0.3, bay[1] - s * 0.3];
                let gentle = bend(p, square, bay) < SHARP_RAD;
                if gentle && map.clearance_at(p) >= turning {
                    return if aside == 0.0 {
                        vec![p, bay]
                    } else {
                        vec![p, square, bay]
                    };
                }
            }
        }
        vec![front, bay]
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
                let way = self.way_in(c, &self.errands[self.rovers[r].fitted].unit);
                self.pull_in(r, Task::Charge(c), way);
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
            Motion::Turn { .. } => {
                let sweep = size[0].hypot(size[1]) / 2.0 + LOOK_ASIDE_M + PERSON_RADIUS_M;
                if self.crowd_at.iter().any(|p| dist(*p, pose.at) < sweep) {
                    0.0
                } else {
                    f64::INFINITY
                }
            }
            Motion::Roll { heading, bends, .. } => {
                let (s, c) = heading.sin_cos();
                let aside = size[1] / 2.0 + LOOK_ASIDE_M + PERSON_RADIUS_M;
                let body = footprint(&pose, size);
                self.crowd_at
                    .iter()
                    .filter_map(|p| {
                        let d = [p[0] - pose.at[0], p[1] - pose.at[1]];
                        let (ahead, side) = (d[0] * c + d[1] * s, d[1] * c - d[0] * s);
                        if bends && distance_to(&body, *p) < LOOK_ASIDE_M + PERSON_RADIUS_M {
                            // The tail of a long robot swings out in a bend.
                            Some(0.0)
                        } else if ahead > 0.0 && side.abs() < aside {
                            let free = ahead - size[0] / 2.0 - PERSON_RADIUS_M;
                            Some(speed_for_field_m_s(free))
                        } else if ahead > 0.0 {
                            // Beside the lane, but one step may bring them into it.
                            let free = distance_to(&body, *p) - PERSON_RADIUS_M;
                            Some(speed_for_field_m_s(free).max(SLOW_ZONE_M_S.value))
                        } else {
                            None
                        }
                    })
                    .fold(f64::INFINITY, f64::min)
            }
        };
        let rover = &mut self.rovers[r];
        if cap < 0.05 {
            if rover.state != RobotState::StoppedForPerson {
                rover.state = RobotState::StoppedForPerson;
                self.stops += 1;
            }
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
        b.level = (b.level + net_w * DT / 3600.0 / b.full_wh).clamp(0.0, 1.0);
        self.lowest_battery = Some(self.lowest_battery.unwrap_or(1.0).min(b.level));
        if b.level <= 0.0 && !matches!(rover.doing, Doing::Flat) {
            rover.doing = Doing::Flat;
            rover.pose.speed = 0.0;
            let (name, hours) = (self.name(r), self.t / 3600.0);
            self.report_once(
                Severity::Error,
                "battery_flat",
                format!(
                    "The battery of {name} is empty after {hours:.1} hours, and the robot stands where it is. Set charge_below and charge_until, or charge earlier."
                ),
            );
        }
    }

    /// Counts every time a moving robot begins to touch something.
    fn look_for_contact(&mut self) {
        for r in 0..self.rovers.len() {
            let rover = &self.rovers[r];
            if !rover.moved {
                continue;
            }
            let body = footprint(&rover.pose, self.size(rover));
            let mut now = Vec::new();
            for (i, p) in self.crowd_at.iter().enumerate() {
                let gap = distance_to(&body, *p) - PERSON_RADIUS_M;
                let least = self.closest_m.unwrap_or(f64::INFINITY);
                self.closest_m = Some(least.min(gap.max(0.0)));
                if gap < 0.0 {
                    now.push(Touch::Person(i));
                }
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
                let [x, y] = rover.pose.at;
                self.first_collision = Some(format!(
                    "The first time, {} touched {what} at x {x:.1} m, y {y:.1} m after {:.0} minutes.",
                    self.name(r),
                    self.t / 60.0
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
