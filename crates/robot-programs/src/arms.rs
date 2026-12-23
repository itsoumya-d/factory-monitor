//! Fixed arms in the simulated shift: the real joint moves of a made-to-measure
//! arm, and only a published cycle time for a bought one.

use std::collections::VecDeque;

use robot_planner::cell::items_per_pallet;
use robot_planner::kinematics::{CARRY_CLEARANCE_M, JointMove, ToolPose, arm_cycle, fk, ik};
use robot_planner::physics::GRIP_S;
use robot_planner::types::{Job, JobKind, RobotConcept};

use crate::context::{Arm, TRAY};
use crate::types::{Plan, Step};

/// Share of a bought arm's cycle that goes into fetching the item.
const FETCH_SHARE: f64 = 0.4;
/// Share that goes into carrying it over and letting go.
const CARRY_SHARE: f64 = 0.35;
/// A grip height may be off by this much and still hold, metres.
pub(crate) const HEIGHT_SLACK_M: f64 = 0.03;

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
                let from = self.point(station);
                // New items come to the pick point of a stacking job, and to the
                // tray of a machine.
                let new_item = self.pallet.is_some() || station == TRAY;
                let there = !new_item || self.waiting > 0;
                let grips =
                    there && !self.holding && (height_m - from.xyz[2]).abs() <= HEIGHT_SLACK_M;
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
                    self.put(self.point(station));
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

    /// Grip point at a station, in the frame of the base.
    fn point(&self, station: &str) -> ToolPose {
        if station == TRAY {
            self.arm.cell.places.first().copied()
        } else {
            None
        }
        .unwrap_or(self.arm.cell.pick)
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
