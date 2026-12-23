//! URScript for the arms of Universal Robots.

use std::f64::consts::{FRAC_PI_3, PI};
use std::fmt::Write as _;

use robot_planner::kinematics::{CARRY_CLEARANCE_M, ToolPose};
use robot_planner::physics::{GRIP_S, RELEASE_S};
use robot_planner::types::JobKind;

use super::{DRAFT, EmitError, checked, comment};
use crate::context::{Arm, TRAY, World, lerp, wrap};
use crate::types::{Plan, Step};

/// The only calls an exported script makes. All of them stand in the URScript
/// manual.
pub const URSCRIPT_CALLS: &[&str] = &[
    "movel",
    "set_standard_digital_out",
    "get_standard_digital_in",
    "sleep",
];

/// Usual limit for the speed of an arm that people can walk up to, m/s
/// (reduced speed in ISO 10218).
const REDUCED_SPEED_M_S: f64 = 0.25;
/// Speed of the tool where nobody can get near, m/s. A careful start.
const FENCED_SPEED_M_S: f64 = 0.5;
/// Height of the shoulder of an arm above its mounting face, metres. A guess.
const SHOULDER_M: f64 = 0.2;

/// A program for an arm of Universal Robots: one full pallet, or one round at a
/// machine. Poses are in the frame of the robot's base.
///
/// Every move is a straight line at a fixed low speed. Where people walk, that is
/// 0.25 m/s, which is slower than the cycle the simulation counts with. The
/// comment on top says how long an item takes then. The way between two places
/// goes round the foot of the arm in short lines, never over it. Nobody has
/// checked the elbow and the joint limits: this arm has no joint model here.
///
/// # Errors
/// When the checks find a mistake or the robot is not one of Universal Robots.
pub fn urscript(plan: &Plan, world: &World) -> Result<String, EmitError> {
    checked(plan, world)?;
    let wrong = || EmitError::WrongRobot {
        robot_id: plan.robot_id.clone(),
        needs: "arms of Universal Robots".to_string(),
    };
    let is_ur = |r: &&robot_planner::types::RobotSpec| {
        r.id == plan.robot_id && r.maker == "Universal Robots"
    };
    world.robots.iter().find(is_ur).ok_or_else(wrong)?;
    let job = world.job(&plan.job_id).ok_or_else(wrong)?;
    let arm = world.arm(job, &plan.robot_id).ok_or_else(wrong)?;

    let people = world.brief.people_share_aisles;
    let speed = if people {
        REDUCED_SPEED_M_S
    } else {
        FENCED_SPEED_M_S
    };
    let mut body = String::new();
    let stacks = matches!(job.kind, JobKind::Palletise { .. });
    let rounds = if stacks { arm.cell.places.len() } else { 1 };
    let (mut hand, mut moved_m, mut items) = (arm.cell.pick, 0.0, 0);
    for round in 0..rounds {
        for step in &plan.steps {
            let (to, picks) = match step {
                Step::WaitFor { timeout_s, .. } => {
                    let _ = writeln!(body, "  wait_for_input(0, {timeout_s:.0})");
                    continue;
                }
                Step::Wait { seconds } => {
                    let _ = writeln!(body, "  sleep({seconds:.1})");
                    continue;
                }
                Step::Pick { station, .. } => (point(&arm, station), true),
                Step::PlaceOnPallet { .. } => (arm.cell.places[round], false),
                Step::PlaceAt { station, .. } => (point(&arm, station), false),
                Step::GoTo { .. } | Step::Load { .. } | Step::Unload { .. } => continue,
            };
            let clear = clear_m(&arm, hand, to);
            let mut before = hand;
            for via in round_the_foot(hand, to) {
                let _ = writeln!(body, "  over({}, {clear:.4})", at(via));
                moved_m += apart(before, via);
                before = via;
            }
            moved_m += apart(before, to) + 2.0 * (clear - to.xyz[2]);
            items += u32::from(picks);
            let call = if picks { "pick_item" } else { "put_item" };
            let _ = writeln!(body, "  {call}({}, {:.4}, {clear:.4})", at(to), to.xyz[2]);
            hand = to;
        }
    }
    if stacks {
        body.push_str("  # The pallet is full.\n  set_standard_digital_out(1, True)\n");
    }

    // The planner puts the shoulder in the middle of all heights too.
    let grips = || {
        arm.cell
            .places
            .iter()
            .chain([&arm.cell.pick])
            .map(|p| p.xyz[2])
    };
    let low = grips().fold(f64::INFINITY, f64::min);
    let high = grips().fold(0.0, f64::max) + arm.item.size_m[2] + CARRY_CLEARANCE_M;
    let pedestal = ((low + high) / 2.0 - SHOULDER_M).max(0.0);
    let need_s = match &job.kind {
        JobKind::Palletise { items_per_min, .. } => 60.0 / items_per_min,
        JobKind::Tend { cycles_per_h, .. } => 1800.0 / cycles_per_h,
        _ => 0.0,
    };
    let takes_s = moved_m / speed / f64::from(items.max(1)) + GRIP_S.value + RELEASE_S.value;
    let verdict = if takes_s > need_s {
        "Too slow for this job. A faster program needs a fence or a scanner, and a safety check."
    } else {
        "Fast enough for this job."
    };
    let [x, y, yaw] = arm.cell.base;
    Ok(format!(
        r#"# {DRAFT}
# Job: {}. Robot: {}.
# At {speed:.2} m/s one item takes about {takes_s:.0} s, and one comes every {need_s:.0} s. {verdict}
# Base: the robot stands at x {x:.2} m, y {y:.2} m on the hall map, with the x axis of its base turned {:.1} degrees.
# Set first in the installation: the tool centre point at the grip face, the payload with and without an item, and the safety limits.
# Input 0: an item waits. Output 0: suction on. Output 1: the pallet is full.
# Bring the arm by hand above the pick point before each start.
def {}():
  # Height of the mounting face above the floor. Planned, not measured: check it.
  pedestal_m = {pedestal:.3}
  speed = {speed:.2}
  accel = 0.50
  def wait_for_input(port, limit_s):
    waited = 0
    while get_standard_digital_in(port) == False:
      sleep(0.1)
      waited = waited + 0.1
      if waited > limit_s:
        halt
      end
    end
  end
  def over(x, y, rx, ry, clear):
    movel(p[x, y, clear - pedestal_m, rx, ry, 0], a=accel, v=speed)
  end
  def pick_item(x, y, rx, ry, z, clear):
    over(x, y, rx, ry, clear)
    movel(p[x, y, z - pedestal_m, rx, ry, 0], a=accel, v={REDUCED_SPEED_M_S:.2})
    set_standard_digital_out(0, True)
    sleep({:.1})
    over(x, y, rx, ry, clear)
  end
  def put_item(x, y, rx, ry, z, clear):
    over(x, y, rx, ry, clear)
    movel(p[x, y, z - pedestal_m, rx, ry, 0], a=accel, v={REDUCED_SPEED_M_S:.2})
    set_standard_digital_out(0, False)
    sleep({:.1})
    over(x, y, rx, ry, clear)
  end
{body}end
"#,
        comment(&job.label),
        comment(&arm.name),
        yaw.to_degrees(),
        name(&plan.job_id),
        GRIP_S.value,
        RELEASE_S.value,
    ))
}

fn point(arm: &Arm, station: &str) -> ToolPose {
    let tray = arm.cell.places.first().filter(|_| station == TRAY);
    tray.copied().unwrap_or(arm.cell.pick)
}

/// Height of the grip face at which an item in the gripper clears both places.
fn clear_m(arm: &Arm, from: ToolPose, to: ToolPose) -> f64 {
    from.xyz[2].max(to.xyz[2]) + arm.item.size_m[2] + CARRY_CLEARANCE_M
}

/// Points on the way from one place to another, first the start itself. They
/// follow a curve round the base on its front side, never more than 60 degrees
/// apart, because a straight line could lead through the foot of the arm.
fn round_the_foot(from: ToolPose, to: ToolPose) -> Vec<ToolPose> {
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

/// Position on the floor, and the turn vector of a tool that points straight down.
///
/// Turning by π about the axis (cos ψ/2, sin ψ/2, 0) is the same as pointing the
/// tool down and then turning it by ψ about the vertical.
fn at(p: ToolPose) -> String {
    let (s, c) = (p.yaw / 2.0).sin_cos();
    format!(
        "{:.4}, {:.4}, {:.4}, {:.4}",
        p.xyz[0],
        p.xyz[1],
        PI * c,
        PI * s
    )
}

/// A name URScript accepts for a program.
fn name(id: &str) -> String {
    let clean = id.chars().map(|c| {
        if c.is_ascii_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            '_'
        }
    });
    let out: String = clean.collect();
    if out.starts_with(|c: char| c.is_ascii_alphabetic()) {
        out
    } else {
        format!("job_{out}")
    }
}
