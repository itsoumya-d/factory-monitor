//! Fixed arms in the simulated shift: the real joint moves of a made-to-measure
//! arm, and only a published cycle time for a bought one.

use std::collections::VecDeque;
use std::f64::consts::FRAC_PI_3;

use robot_planner::cell::items_per_pallet;
use robot_planner::kinematics::{CARRY_CLEARANCE_M, JointMove, ToolPose, arm_cycle, fk, ik};
use robot_planner::physics::{GRIP_S, RELEASE_S};
use robot_planner::types::{Job, JobKind, RobotConcept};

use crate::context::{Arm, TRAY, World, lerp, wrap};
use crate::types::{Finding, Plan, Severity, Step};

/// Share of a bought arm's cycle that goes into fetching the item.
const FETCH_SHARE: f64 = 0.4;
/// Share that goes into carrying it over and letting go.
const CARRY_SHARE: f64 = 0.35;
/// How far below the top of an item the grip face may be sent, metres. Any lower
/// and the gripper presses into the goods.
const TOO_LOW_M: f64 = 0.005;
/// How far above it. The bellows of a suction cup close a gap of about a
/// centimetre. An assumption, like the figure above.
const TOO_HIGH_M: f64 = 0.01;
/// Most speed of an arm that people can walk up to, m/s (reduced speed in ISO
/// 10218).
pub(crate) const REDUCED_SPEED_M_S: f64 = 0.25;

/// Whether the gripper holds an item with its top at `top_m`, and does not press
/// into it.
pub(crate) fn grips(height_m: f64, top_m: f64) -> bool {
    (-TOO_LOW_M - 1e-9..=TOO_HIGH_M + 1e-9).contains(&(height_m - top_m))
}

/// How long an arm takes for one item at a speed, and how long it may take,
/// seconds. Straight lines from place to place at that speed, and the gripper. A
/// real arm also has to speed up and slow down.
pub(crate) struct Pace {
    pub takes_s: f64,
    pub need_s: f64,
}

impl Pace {
    pub fn new(plan: &Plan, job: &Job, arm: &Arm, speed_m_s: f64) -> Self {
        let rounds = if matches!(job.kind, JobKind::Palletise { .. }) {
            arm.cell.places.len()
        } else {
            1
        };
        let (mut hand, mut moved_m, mut items) = (arm.cell.pick, 0.0, 0);
        for round in 0..rounds {
            for step in &plan.steps {
                let Some((to, picks)) = target(arm, step, round) else {
                    continue;
                };
                let mut before = hand;
                for via in round_the_foot(hand, to).into_iter().chain([to]) {
                    moved_m += apart(before, via);
                    before = via;
                }
                moved_m += 2.0 * (clear_m(arm, hand, to) - to.xyz[2]);
                items += u32::from(picks);
                hand = to;
            }
        }
        Self {
            takes_s: moved_m / speed_m_s / f64::from(items.max(1)) + GRIP_S.value + RELEASE_S.value,
            need_s: match &job.kind {
                JobKind::Palletise { items_per_min, .. } => 60.0 / items_per_min,
                // One item off the machine and one onto it.
                JobKind::Tend { cycles_per_h, .. } => 1800.0 / cycles_per_h,
                _ => f64::INFINITY,
            },
        }
    }

    pub fn keeps_up(&self) -> bool {
        self.takes_s <= self.need_s
    }
}

/// What an arm may do where people can walk up to it, with the time an item takes
/// then. `None` where nobody walks.
pub(crate) fn guard(plan: &Plan, job: &Job, arm: &Arm, world: &World) -> Option<(Finding, Pace)> {
    let pace = Pace::new(plan, job, arm, REDUCED_SPEED_M_S);
    let verdict = if pace.keeps_up() {
        "It would keep up at that speed."
    } else {
        "So it keeps up only behind a fence or a scanner that stops it, and that needs a safety check by a specialist."
    };
    world.brief.people_share_aisles.then(|| {
        let message = format!(
            "People can walk up to {}. There its tool may move at {REDUCED_SPEED_M_S} m/s at most, and one item takes about {:.0} s. One comes every {:.0} s. {verdict} The simulation counts with full working speed.",
            arm.name, pace.takes_s, pace.need_s
        );
        let finding = Finding {
            severity: Severity::Warning,
            step: None,
            code: "arm_needs_guard".to_string(),
            message,
        };
        (finding, pace)
    })
}

/// Where a step sends the tool in this round, and whether it picks up there.
pub(crate) fn target(arm: &Arm, step: &Step, round: usize) -> Option<(ToolPose, bool)> {
    Some(match step {
        Step::Pick { station, .. } => (point(arm, station), true),
        Step::PlaceOnPallet { .. } => (*arm.cell.places.get(round)?, false),
        Step::PlaceAt { station, .. } => (point(arm, station), false),
        _ => return None,
    })
}

/// Grip point at a station, in the frame of the base.
fn point(arm: &Arm, station: &str) -> ToolPose {
    let tray = arm.cell.places.first().filter(|_| station == TRAY);
    tray.copied().unwrap_or(arm.cell.pick)
}

/// Height of the grip face at which an item in the gripper clears both places.
pub(crate) fn clear_m(arm: &Arm, from: ToolPose, to: ToolPose) -> f64 {
    from.xyz[2].max(to.xyz[2]) + arm.item.size_m[2] + CARRY_CLEARANCE_M
}

/// Points on the way from one place to another, first the start itself. They
/// follow a curve round the base on its front side, never more than 60 degrees
/// apart, because a straight line could lead through the foot of the arm.
pub(crate) fn round_the_foot(from: ToolPose, to: ToolPose) -> Vec<ToolPose> {
    let polar = |p: ToolPose| [p.xyz[1].atan2(p.xyz[0]), p.xyz[0].hypot(p.xyz[1])];
    let (a, b) = (polar(from), polar(to));
    let n = ((a[0] - b[0]).abs() / FRAC_PI_3).ceil().max(1.0) as u32;
    let points = (0..n).map(|i| {
        let t = f64::from(i) / f64::from(n);
        let [angle, far] = lerp(a, b, t);
        ToolPose {
            xyz: [far * angle.cos(), far * angle.sin(), from.xyz[2]],
            yaw: from.yaw + wrap(to.yaw - from.yaw) * t,
        }
    });
    points.collect()
}

fn apart(a: ToolPose, b: ToolPose) -> f64 {
    (a.xyz[0] - b.xyz[0]).hypot(a.xyz[1] - b.xyz[1])
}

/// The pallet one arm fills. There is one place for it, so a full pallet stops
/// the arm until it is gone and an empty one lies there.
#[derive(Debug, Clone)]
pub(crate) struct Pallet {
    pub station: String,
    pub full: u32,
    pub items: u32,
    /// `None` while an item can be put on it.
    pub back_at_s: Option<f64>,
    pub present: bool,
    /// A mobile robot stands at it, so the arm keeps off.
    pub visited: bool,
    pub full_since_s: f64,
    pub changes: u32,
    pub change_total_s: f64,
    pub finished: u32,
    /// People take the full pallet away: no plan covers that job.
    pub by_hand: bool,
}

impl Pallet {
    pub fn is_full(&self) -> bool {
        self.present && self.items >= self.full
    }

    fn takes_item(&self) -> bool {
        self.present && self.items < self.full && !self.visited
    }

    /// Puts an empty pallet down when its time has come.
    pub fn step(&mut self, t: f64) {
        if self.back_at_s.is_some_and(|b| t >= b) {
            (self.present, self.items, self.back_at_s) = (true, 0, None);
            self.changes += 1;
            self.change_total_s += t - self.full_since_s;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    Nothing,
    Gripped,
    LetGo,
}

/// One move, and the pause at its end.
struct Move {
    joints: Option<JointMove>,
    seconds: f64,
    holding: bool,
    end: End,
}

/// One arm carrying out its program.
pub(crate) struct ArmRun<'a> {
    pub plan: &'a Plan,
    pub job: &'a Job,
    pub arm: Arm<'a>,
    /// Index of the pallet it fills.
    pub pallet: Option<usize>,
    /// Seconds between two items that come to it.
    pub every_s: f64,
    pub arrived: u32,
    pub waiting: u32,
    pub worst: u32,
    pub caught_up_s: f64,
    pub done: u32,
    pub busy_s: f64,
    /// Time spent holding an item with nowhere to put it.
    pub no_pallet_s: f64,
    pub empty_grips: u32,
    /// Moves outside what its joints allow.
    pub out_of_reach: u32,
    pub timeouts: u32,
    pub holding: bool,
    joints: Vec<f64>,
    moves: VecDeque<Move>,
    in_move_s: f64,
    step: usize,
    waited_s: f64,
    /// Where the item in the gripper came from.
    picked: ToolPose,
    next_item_s: f64,
}

impl<'a> ArmRun<'a> {
    pub fn new(plan: &'a Plan, job: &'a Job, arm: Arm<'a>, pallet: Option<usize>) -> Self {
        let per_h = match &job.kind {
            JobKind::Palletise { items_per_min, .. } => items_per_min * 60.0,
            JobKind::Tend { cycles_per_h, .. } => *cycles_per_h,
            _ => 1.0,
        };
        let joints = arm
            .concept
            .and_then(|c| above(c, arm.cell.pick, arm.cell.pick.xyz[2]))
            .unwrap_or_default();
        Self {
            picked: arm.cell.pick,
            plan,
            job,
            arm,
            pallet,
            every_s: 3600.0 / per_h,
            arrived: 0,
            waiting: 0,
            worst: 0,
            caught_up_s: 0.0,
            done: 0,
            busy_s: 0.0,
            no_pallet_s: 0.0,
            empty_grips: 0,
            out_of_reach: 0,
            timeouts: 0,
            holding: false,
            joints,
            moves: VecDeque::new(),
            in_move_s: 0.0,
            step: 0,
            waited_s: 0.0,
            next_item_s: 0.0,
        }
    }

    /// The pallet a stacking job needs.
    pub fn pallet_for(job: &Job) -> Option<Pallet> {
        let JobKind::Palletise {
            pallet_station,
            item,
            pallet_m,
            stack_height_m,
            ..
        } = &job.kind
        else {
            return None;
        };
        Some(Pallet {
            station: pallet_station.clone(),
            full: items_per_pallet(*pallet_m, item, *stack_height_m),
            items: 0,
            back_at_s: None,
            present: true,
            visited: false,
            full_since_s: 0.0,
            changes: 0,
            change_total_s: 0.0,
            finished: 0,
            by_hand: true,
        })
    }

    /// Joint values, then 1 when an item hangs on the gripper.
    pub fn track(&self) -> Vec<f64> {
        let mut out = match self.moves.front().and_then(|m| m.joints.as_ref()) {
            Some(j) => j.at(self.in_move_s),
            None => self.joints.clone(),
        };
        out.push(f64::from(u8::from(self.holding)));
        out
    }

    pub fn step(&mut self, t: f64, dt: f64, pallets: &mut [Pallet]) {
        if t >= self.next_item_s {
            self.next_item_s += self.every_s;
            self.arrived += 1;
            self.waiting += 1;
            self.worst = self.worst.max(self.waiting);
        }
        // A tenth of a pallet in the queue is the normal ebb and flow.
        let few = self.pallet.map_or(1, |i| pallets[i].full / 10).max(1);
        if self.waiting <= few {
            self.caught_up_s = t;
        }
        // Steps that take no time follow each other at once, but only so many,
        // so a program without any work in it cannot hang the simulation.
        for _ in 0..=self.plan.steps.len() {
            if !self.moves.is_empty() || !self.begin(dt, pallets) {
                break;
            }
        }
        let Some(now) = self.moves.front() else {
            return;
        };
        self.busy_s += dt;
        self.holding = now.holding;
        self.in_move_s += dt;
        if self.in_move_s < now.seconds {
            return;
        }
        // What is left of the time step goes into the next move.
        self.in_move_s -= now.seconds;
        let Some(ended) = self.moves.pop_front() else {
            return;
        };
        if let Some(j) = ended.joints {
            self.joints = j.to;
        }
        match ended.end {
            End::Nothing => {}
            End::Gripped => self.holding = true,
            End::LetGo => {
                self.holding = false;
                if let Some(p) = self.pallet.and_then(|i| pallets.get_mut(i)) {
                    self.done += 1;
                    p.items += 1;
                    if p.items == p.full {
                        p.finished += 1;
                        p.full_since_s = t;
                    }
                }
            }
        }
        if self.moves.is_empty() {
            self.in_move_s = 0.0;
        }
    }

    /// Starts the next step of the program. `false` while it has to wait.
    fn begin(&mut self, dt: f64, pallets: &[Pallet]) -> bool {
        let plan = self.plan;
        let Some(step) = plan.steps.get(self.step) else {
            self.step = 0;
            return !plan.steps.is_empty();
        };
        match step {
            Step::WaitFor { timeout_s, .. } => {
                if self.waiting == 0 {
                    self.waited_s += dt;
                    if self.waited_s >= *timeout_s {
                        self.timeouts += 1;
                        (self.step, self.waited_s) = (0, 0.0);
                    }
                    return false;
                }
            }
            Step::Wait { seconds } => {
                self.waited_s += dt;
                if self.waited_s < *seconds {
                    return false;
                }
            }
            Step::Pick { station, height_m } => {
                let from = point(&self.arm, station);
                // New items come to the pick point of a stacking job, and to the
                // tray of a machine.
                let new_item = self.pallet.is_some() || station == TRAY;
                let there = !new_item || self.waiting > 0;
                let grips = there && !self.holding && grips(*height_m, from.xyz[2]);
                if grips && new_item {
                    self.waiting -= 1;
                }
                if !grips {
                    self.empty_grips += 1;
                }
                self.fetch(from, grips);
            }
            Step::PlaceOnPallet { .. } => {
                let pallet = self.pallet.and_then(|i| pallets.get(i));
                if self.holding {
                    let Some(p) = pallet.filter(|p| p.takes_item()) else {
                        self.no_pallet_s += dt;
                        return false;
                    };
                    let slot = p.items as usize;
                    if let Some(to) = self.arm.cell.places.get(slot).copied() {
                        self.put(to);
                    }
                }
            }
            Step::PlaceAt { station, .. } => {
                if self.holding {
                    self.put(point(&self.arm, station));
                    if station != TRAY {
                        self.done += 1;
                    }
                }
            }
            // A fixed arm cannot drive. The checks refuse such a plan.
            Step::GoTo { .. } | Step::Load { .. } | Step::Unload { .. } => {}
        }
        (self.step, self.waited_s) = (self.step + 1, 0.0);
        true
    }

    fn fetch(&mut self, from: ToolPose, grips: bool) {
        let end = if grips { End::Gripped } else { End::Nothing };
        let Some(c) = self.arm.concept else {
            self.moves.push_back(Move {
                joints: None,
                seconds: FETCH_SHARE * self.arm.usual_cycle_s,
                holding: false,
                end,
            });
            return;
        };
        let here = fk(c, &self.joints);
        let mut stops = vec![self.joints.clone()];
        // After putting an item on a pallet the arm already hangs above the
        // next one. Between a machine and a tray it has to go across first.
        let is_above =
            here.is_some_and(|h| (h.xyz[0] - from.xyz[0]).hypot(h.xyz[1] - from.xyz[1]) < 1e-3);
        if !is_above {
            stops.extend(above(c, from, here.map_or(0.0, |h| h.xyz[2])));
        }
        stops.extend(ik(c, from.xyz, from.yaw));
        let last = stops.len() - 1;
        for (i, w) in stops.windows(2).enumerate() {
            let joints = JointMove::new(c, &w[0], &w[1]);
            let down = i + 1 == last;
            self.moves.push_back(Move {
                seconds: joints.seconds + if down { GRIP_S.value } else { 0.0 },
                joints: Some(joints),
                holding: false,
                end: if down { end } else { End::Nothing },
            });
        }
        self.picked = from;
    }

    fn put(&mut self, to: ToolPose) {
        let Some(c) = self.arm.concept else {
            for (share, holding, end) in [
                (CARRY_SHARE, true, End::LetGo),
                (1.0 - FETCH_SHARE - CARRY_SHARE, false, End::Nothing),
            ] {
                self.moves.push_back(Move {
                    joints: None,
                    seconds: share * self.arm.usual_cycle_s,
                    holding,
                    end,
                });
            }
            return;
        };
        let Some(cycle) = arm_cycle(c, self.picked, to, self.arm.item.size_m[2]) else {
            self.out_of_reach += 1;
            return;
        };
        // The sixth move, down to the next item, waits for the next `pick`.
        for s in cycle.into_iter().take(5) {
            self.moves.push_back(Move {
                seconds: s.joints.seconds + s.pause_s,
                end: if s.pause_s > 0.0 {
                    End::LetGo
                } else {
                    End::Nothing
                },
                holding: s.holding,
                joints: Some(s.joints),
            });
        }
    }
}

/// Joints that hold the tool over a point, clear of an item lying there and no
/// lower than `least_z`.
fn above(c: &RobotConcept, p: ToolPose, least_z: f64) -> Option<Vec<f64>> {
    let z = (p.xyz[2] + CARRY_CLEARANCE_M).max(least_z);
    ik(c, [p.xyz[0], p.xyz[1], z], p.yaw)
}
