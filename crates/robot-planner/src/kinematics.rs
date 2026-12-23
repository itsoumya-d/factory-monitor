//! Where a made-to-measure arm puts its tool, and how long its moves take.
//!
//! Everything here is in the robot's own frame: origin on the floor under the
//! column, `x` forward, `z` up. [`to_world`] and [`to_base`] change frames.

use std::f64::consts::{PI, TAU};

use crate::fleet::trapezoid_time_s;
use crate::physics::{GRIP_S, RELEASE_S};
use crate::types::{Joint, JointKind, RobotConcept};

/// Room kept between a carried item and whatever it passes over, metres.
pub const CARRY_CLEARANCE_M: f64 = 0.05;

/// A tool position. `xyz` is the grip face, which touches the top of the item,
/// so an item standing on the floor is gripped at a height equal to its own.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ToolPose {
    pub xyz: [f64; 3],
    pub yaw: f64,
}

/// Turns a pose in the frame of a robot standing at `base` (x, y, yaw) into
/// world coordinates.
pub fn to_world(base: [f64; 3], p: ToolPose) -> ToolPose {
    let (s, c) = base[2].sin_cos();
    ToolPose {
        xyz: [
            base[0] + c * p.xyz[0] - s * p.xyz[1],
            base[1] + s * p.xyz[0] + c * p.xyz[1],
            p.xyz[2],
        ],
        yaw: wrap(base[2] + p.yaw),
    }
}

/// The opposite of [`to_world`].
pub fn to_base(base: [f64; 3], p: ToolPose) -> ToolPose {
    let (s, c) = base[2].sin_cos();
    let (dx, dy) = (p.xyz[0] - base[0], p.xyz[1] - base[1]);
    ToolPose {
        xyz: [c * dx + s * dy, c * dy - s * dx, p.xyz[2]],
        yaw: wrap(p.yaw - base[2]),
    }
}

/// The joints that move, in the order used for joint values.
pub fn moving_joints(c: &RobotConcept) -> Vec<&Joint> {
    c.joints
        .iter()
        .filter(|j| j.kind != JointKind::Fixed)
        .collect()
}

/// Pose of every link of an arm in its base frame, in the order of
/// `concept.links`. `None` for a mobile concept or a wrong number of values.
pub fn link_poses(c: &RobotConcept, q: &[f64]) -> Option<Vec<ToolPose>> {
    if c.mobile || q.len() != moving_joints(c).len() {
        return None;
    }
    let mut poses: Vec<Option<ToolPose>> = vec![None; c.links.len()];
    *poses.first_mut()? = Some(ToolPose {
        xyz: [0.0; 3],
        yaw: 0.0,
    });
    let index = |name: &str| c.links.iter().position(|l| l.name == name);
    let mut values = q.iter();
    for j in &c.joints {
        let parent = poses[index(&j.parent)?]?;
        let value = match j.kind {
            JointKind::Fixed => 0.0,
            _ => *values.next()?,
        };
        let (mut at, mut turn) = (j.origin, 0.0);
        match j.kind {
            JointKind::Fixed => {}
            JointKind::Prismatic => at[2] += value * j.axis[2],
            JointKind::Revolute => turn = value * j.axis[2],
        }
        let (s, co) = parent.yaw.sin_cos();
        poses[index(&j.child)?] = Some(ToolPose {
            xyz: [
                parent.xyz[0] + co * at[0] - s * at[1],
                parent.xyz[1] + s * at[0] + co * at[1],
                parent.xyz[2] + at[2],
            ],
            yaw: wrap(parent.yaw + turn),
        });
    }
    poses.into_iter().collect()
}

/// Tool pose for joint values `q` (lift in metres, then shoulder, elbow and
/// wrist in radians).
pub fn fk(c: &RobotConcept, q: &[f64]) -> Option<ToolPose> {
    link_poses(c, q)?.last().copied()
}

/// Joint values that put the tool at `xyz` with `yaw`, or `None` when the arm
/// cannot get there within its limits. The elbow bends one way only, so there
/// is never a choice between two answers.
pub fn ik(c: &RobotConcept, xyz: [f64; 3], yaw: f64) -> Option<Vec<f64>> {
    let joints = moving_joints(c);
    let &[lift, shoulder, elbow, wrist] = joints.as_slice() else {
        return None;
    };
    if c.mobile || lift.kind != JointKind::Prismatic {
        return None;
    }
    let z_at_zero: f64 = c.joints.iter().map(|j| j.origin[2]).sum();
    let (l1, l2) = (elbow.origin[0], wrist.origin[0]);
    let (x, y) = (xyz[0] - lift.origin[0] - shoulder.origin[0], xyz[1]);
    let cos_elbow = (x * x + y * y - l1 * l1 - l2 * l2) / (2.0 * l1 * l2);
    if cos_elbow.abs() > 1.0 {
        return None;
    }
    let bend = cos_elbow.acos() * if elbow.upper > 0.0 { 1.0 } else { -1.0 };
    let turn = wrap(y.atan2(x) - (l2 * bend.sin()).atan2(l1 + l2 * bend.cos()));
    let q = vec![xyz[2] - z_at_zero, turn, bend, wrap(yaw - turn - bend)];
    joints
        .iter()
        .zip(&q)
        .all(|(j, v)| (j.lower - 1e-9..=j.upper + 1e-9).contains(v))
        .then_some(q)
}

/// All joints moving together from one position to another, starting and ending
/// at rest, inside every joint's speed and acceleration limit.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JointMove {
    pub from: Vec<f64>,
    pub to: Vec<f64>,
    pub seconds: f64,
    /// Limits on the share of the move done per second, and per second squared.
    share_speed: f64,
    share_accel: f64,
}

impl JointMove {
    pub fn new(c: &RobotConcept, from: &[f64], to: &[f64]) -> Self {
        let (mut speed, mut accel) = (f64::INFINITY, f64::INFINITY);
        for ((j, a), b) in moving_joints(c).iter().zip(from).zip(to) {
            let d = (b - a).abs();
            if d > 1e-9 {
                speed = speed.min(j.velocity / d);
                accel = accel.min(j.accel / d);
            }
        }
        let still = !speed.is_finite();
        Self {
            from: from.to_vec(),
            to: to.to_vec(),
            seconds: if still {
                0.0
            } else {
                trapezoid_time_s(1.0, speed, accel)
            },
            share_speed: if still { 0.0 } else { speed },
            share_accel: if still { 0.0 } else { accel },
        }
    }

    /// Joint values `t_s` after the start. Holds the end position afterwards.
    pub fn at(&self, t_s: f64) -> Vec<f64> {
        let share = self.share_at(t_s);
        self.from
            .iter()
            .zip(&self.to)
            .map(|(a, b)| a + (b - a) * share)
            .collect()
    }

    /// Highest speed of joint `i` during the move.
    pub fn top_speed(&self, i: usize) -> f64 {
        let share = self.share_speed.min(self.share_accel.sqrt());
        (self.to[i] - self.from[i]).abs() * share
    }

    fn share_at(&self, t: f64) -> f64 {
        if t >= self.seconds {
            return 1.0;
        }
        let ramp = (self.share_speed / self.share_accel).min(self.seconds / 2.0);
        let up = |t: f64| 0.5 * self.share_accel * t * t;
        if t <= 0.0 {
            0.0
        } else if t < ramp {
            up(t)
        } else if t <= self.seconds - ramp {
            up(ramp) + self.share_accel * ramp * (t - ramp)
        } else {
            1.0 - up(self.seconds - t)
        }
    }
}

/// One move of the pick-and-place cycle, then a pause at its end.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArmStep {
    pub joints: JointMove,
    /// Pause after the move, to grip or let go.
    pub pause_s: f64,
    /// An item hangs on the gripper during the move.
    pub holding: bool,
}

/// The whole cycle, starting with the gripper on the item at `pick`: up,
/// across, down, let go, up, back, down, grip. `item_height_m` keeps the
/// carried item clear of what already stands on the pallet.
pub fn arm_cycle(
    c: &RobotConcept,
    pick: ToolPose,
    place: ToolPose,
    item_height_m: f64,
) -> Option<Vec<ArmStep>> {
    let carry_z = pick.xyz[2].max(place.xyz[2] + item_height_m) + CARRY_CLEARANCE_M;
    let empty_z = pick.xyz[2].max(place.xyz[2]) + CARRY_CLEARANCE_M;
    let at = |p: ToolPose, z: f64| ik(c, [p.xyz[0], p.xyz[1], z], p.yaw);
    let stops = [
        (at(pick, pick.xyz[2])?, 0.0, true),
        (at(pick, carry_z)?, 0.0, true),
        (at(place, carry_z)?, 0.0, true),
        (at(place, place.xyz[2])?, RELEASE_S.value, true),
        (at(place, empty_z)?, 0.0, false),
        (at(pick, empty_z)?, 0.0, false),
        (at(pick, pick.xyz[2])?, GRIP_S.value, false),
    ];
    Some(
        stops
            .windows(2)
            .map(|w| ArmStep {
                joints: JointMove::new(c, &w[0].0, &w[1].0),
                pause_s: w[1].1,
                holding: w[1].2,
            })
            .collect(),
    )
}

/// Seconds for one full cycle of [`arm_cycle`].
pub fn cycle_time_s(
    c: &RobotConcept,
    pick: ToolPose,
    place: ToolPose,
    item_height_m: f64,
) -> Option<f64> {
    Some(
        arm_cycle(c, pick, place, item_height_m)?
            .iter()
            .map(|s| s.joints.seconds + s.pause_s)
            .sum(),
    )
}

/// Angle brought into −π to π.
pub(crate) fn wrap(a: f64) -> f64 {
    let w = (a + PI).rem_euclid(TAU) - PI;
    if w == -PI { PI } else { w }
}
