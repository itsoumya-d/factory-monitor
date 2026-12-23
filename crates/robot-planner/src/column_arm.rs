//! A column with a level two-link arm, sized for one stacking or tending job.

use crate::concept::{
    ConceptError, MODULE_BASE_KG, MODULE_KG_PER_NM, Part, STEEL_KG_M3, Tube, assumed, boxed, drum,
    link, module_mass_kg, motor_size_w, tube,
};
use crate::kinematics::{CARRY_CLEARANCE_M, ToolPose, arm_cycle, cycle_time_s};
use crate::physics::{
    ARM_AVAILABILITY, Constant, DRIVE_EFFICIENCY, G, JOINT_SAFETY, MU_VACUUM_DRY, VACUUM_PUMP_W,
    VACUUM_SAFETY, static_torque_nm, tube_droop_m, tube_tilt_rad, vacuum_lift_n, vacuum_sideways_n,
};
use crate::types::{Effort, Joint, JointKind, Link, Load, RobotConcept};

const STEEL_GPA: Constant = assumed("Stiffness of steel", 210.0, "GPa");
const ALU_GPA: Constant = assumed("Stiffness of aluminium", 69.0, "GPa");
const ALU_KG_M3: Constant = assumed("Weight of aluminium", 2700.0, "kg/m³");
const DROOP_LIMIT_MM: Constant = assumed("Most the arm tip may sag at full stretch", 2.0, "mm");
const GRIPPER_BASE_KG: Constant = assumed("Suction gripper, fixed part of its weight", 1.5, "kg");
const GRIPPER_PER_KG: Constant = assumed("Suction gripper, extra weight per kg lifted", 0.2, "");
const BEARING_STIFFNESS: Constant = assumed(
    "Tilt stiffness of an arm bearing, per kg of bearing",
    1.9e5,
    "N·m/rad",
);
const FLOOR_TILT_DEG: Constant = assumed("How far the column may lean from upright", 1.0, "°");
const ANCHOR_N: Constant = assumed("Pull one floor bolt may take", 5000.0, "N");
const ARM_CONTROLS_W: Constant = assumed("Controller and brakes of a fixed arm", 150.0, "W");
const CARRIAGE_KG: Constant = assumed("Lift carriage", 12.0, "kg");
const LIFT_DRIVE_KG: Constant = assumed("Lift motor and its gear", 10.0, "kg");
const RAIL_KG_PER_M: Constant = assumed("Guide rails on the column", 5.0, "kg/m");
const PLATE_THICK_M: Constant = assumed("Thickness of the steel foot plate", 0.025, "m");

const LEAST_TIPPING_RESERVE: Constant =
    assumed("Least tipping reserve of a bolted column", 1.5, "times");

/// Constants behind the column arm, on top of `physics::ARM_CONSTANTS`.
pub const COLUMN_ARM_CONSTANTS: &[Constant] = &[
    STEEL_GPA,
    ALU_GPA,
    STEEL_KG_M3,
    ALU_KG_M3,
    DROOP_LIMIT_MM,
    GRIPPER_BASE_KG,
    GRIPPER_PER_KG,
    BEARING_STIFFNESS,
    MODULE_BASE_KG,
    MODULE_KG_PER_NM,
    FLOOR_TILT_DEG,
    ANCHOR_N,
    ARM_CONTROLS_W,
    CARRIAGE_KG,
    LIFT_DRIVE_KG,
    RAIL_KG_PER_M,
    PLATE_THICK_M,
    LEAST_TIPPING_RESERVE,
];

/// Horizontal distance from the column centre to the shoulder axis, metres.
pub const SHOULDER_OFFSET_M: f64 = 0.30;
/// Half the side of the floor area kept free for the base plate, metres.
pub const BASE_HALF_M: f64 = 0.30;
/// Longest reach the column arm is offered with, metres from the shoulder.
pub const LONGEST_REACH_M: f64 = 2.2;
/// From the middle of the outer link down to the grip face, metres.
const GRIPPER_DROP_M: f64 = 0.25;
/// Straightest and tightest elbow angle, degrees.
const ELBOW_DEG: [f64; 2] = [15.0, 150.0];
/// Common square aluminium tube sizes for the arm.
const ARM_TUBES: [Tube; 8] = [
    tube(60, 4),
    tube(80, 4),
    tube(100, 4),
    tube(100, 6),
    tube(120, 5),
    tube(120, 8),
    tube(150, 6),
    tube(160, 10),
];
/// Common square steel tube sizes (EN 10219) for the column.
const COLUMN_TUBES: [Tube; 9] = [
    tube(100, 5),
    tube(120, 6),
    tube(140, 6),
    tube(150, 6),
    tube(160, 8),
    tube(180, 8),
    tube(200, 10),
    tube(250, 10),
    tube(300, 12),
];
/// Bearing sizes for shoulder and elbow, kg each.
const BEARINGS_KG: [[f64; 2]; 5] = [
    [3.0, 2.0],
    [5.0, 3.0],
    [9.0, 5.0],
    [15.0, 9.0],
    [21.0, 15.0],
];
/// Weight of the suction gripper for an item, kg.
pub fn gripper_mass_kg(item_kg: f64) -> f64 {
    GRIPPER_BASE_KG.value + GRIPPER_PER_KG.value * item_kg
}

/// What a column arm has to do, in the frame of its own base.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArmTask {
    pub job_id: String,
    pub item: Load,
    /// Grip point of the waiting item.
    pub pick: ToolPose,
    /// Grip points where items are put down.
    pub places: Vec<ToolPose>,
    /// Floor points the tool must be able to stand over: the pallet corners.
    pub corners: Vec<[f64; 2]>,
    /// The elbow bends to the left (`true`) or to the right.
    pub elbow_left: bool,
    pub items_per_h: f64,
    pub shift_h: f64,
    /// Lowest clear height, already on the safe side.
    pub ceiling_m: f64,
    /// Where the base stands in the world.
    pub base: Option<[f64; 3]>,
}

/// Tool speed, tool acceleration, lift speed, lift acceleration. The gentlest
/// step that keeps up with the line is used.
const PACE: [[f64; 4]; 6] = [
    [1.0, 1.0, 0.4, 1.0],
    [1.5, 2.0, 0.5, 1.0],
    [2.0, 3.0, 0.6, 1.5],
    [2.5, 4.0, 0.8, 2.0],
    [3.0, 5.0, 1.0, 2.5],
    [4.0, 6.0, 1.2, 3.0],
];

#[derive(Clone, Copy)]
struct ArmShape {
    link_m: f64,
    /// Lowest and highest grip point.
    tool_z: [f64; 2],
    /// Drop from the inner link to the outer link below it.
    stack_m: f64,
}

/// Sizes a column arm for a task.
///
/// # Errors
/// Says what stands in the way, with the needed and the available figure.
pub fn column_arm(task: &ArmTask) -> Result<RobotConcept, ConceptError> {
    if task.places.is_empty() {
        return Err(ConceptError::NotOffered);
    }
    let from_shoulder = |x: f64, y: f64| (x - SHOULDER_OFFSET_M).hypot(y);
    let tools = || task.places.iter().chain([&task.pick]);
    let far = tools()
        .map(|p| from_shoulder(p.xyz[0], p.xyz[1]))
        .chain(task.corners.iter().map(|c| from_shoulder(c[0], c[1])))
        .fold(0.0, f64::max);
    if far > LONGEST_REACH_M {
        return Err(ConceptError::TooFar {
            need_m: far,
            have_m: LONGEST_REACH_M,
        });
    }
    // 5 cm spare, reached with the elbow still bent 20 degrees.
    let link_m = (far + 0.05) / (2.0 * 10f64.to_radians().cos());
    let item_h = task.item.size_m[2];
    let low = tools().map(|p| p.xyz[2]).fold(f64::INFINITY, f64::min) - 0.02;
    let high = task
        .places
        .iter()
        .map(|p| task.pick.xyz[2].max(p.xyz[2] + item_h) + CARRY_CLEARANCE_M)
        .fold(0.0, f64::max)
        + 0.02;

    let need_s = 3600.0 / task.items_per_h * ARM_AVAILABILITY.value;
    let mut best_s = f64::INFINITY;
    for pace in PACE {
        let concept = lightest_arm(task, link_m, [low, high], pace)?;
        let times: Option<Vec<f64>> = task
            .places
            .iter()
            .map(|p| cycle_time_s(&concept, task.pick, *p, item_h))
            .collect();
        let Some(times) = times else {
            let near = tools()
                .map(|p| from_shoulder(p.xyz[0], p.xyz[1]))
                .fold(f64::INFINITY, f64::min);
            return Err(if near < inner_reach_m(link_m) {
                ConceptError::NoRoom {
                    what: "the arm to fold in front of the nearest point".to_string(),
                    need_m: inner_reach_m(link_m),
                    have_m: near,
                }
            } else {
                ConceptError::CannotTurn
            });
        };
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        if mean <= need_s {
            return Ok(with_energy(concept, task, mean, need_s));
        }
        best_s = best_s.min(mean);
    }
    Err(ConceptError::TooSlow { need_s, best_s })
}

/// Closest the tool can come to the shoulder axis, metres.
fn inner_reach_m(link_m: f64) -> f64 {
    2.0 * link_m * (ELBOW_DEG[1].to_radians() / 2.0).cos()
}

fn lightest_arm(
    task: &ArmTask,
    link_m: f64,
    tool_z: [f64; 2],
    pace: [f64; 4],
) -> Result<RobotConcept, ConceptError> {
    let mut best: Option<Sizing> = None;
    let mut stiffest = f64::INFINITY;
    for arm in ARM_TUBES {
        let shape = ArmShape {
            link_m,
            tool_z,
            stack_m: arm.side + 0.03,
        };
        for column in COLUMN_TUBES {
            for bearings in BEARINGS_KG {
                let s = size_arm(task, &shape, arm, column, bearings, pace);
                stiffest = stiffest.min(s.droop_m);
                let lighter = best.as_ref().is_none_or(|b| s.total_kg < b.total_kg);
                if s.droop_m * 1e3 <= DROOP_LIMIT_MM.value && lighter {
                    best = Some(s);
                }
            }
        }
    }
    let Some(sized) = best else {
        return Err(ConceptError::TooHeavy {
            droop_mm: stiffest * 1e3,
            limit_mm: DROOP_LIMIT_MM.value,
        });
    };
    let height = sized.column_m;
    if height + 0.10 > task.ceiling_m {
        return Err(ConceptError::TooTall {
            need_m: height + 0.10,
            have_m: task.ceiling_m,
        });
    }
    if sized.tip_bolted < LEAST_TIPPING_RESERVE.value {
        return Err(ConceptError::Unstable {
            what: "Even bolted down, the column could tip over.".to_string(),
            need: LEAST_TIPPING_RESERVE.value,
            have: sized.tip_bolted,
        });
    }
    Ok(build_arm(task, &sized, pace))
}

/// Everything about one pair of tubes, after the masses have settled.
struct Sizing {
    arm: Tube,
    column: Tube,
    shape: ArmShape,
    column_m: f64,
    plate_m: f64,
    gripper_kg: f64,
    /// Shoulder, elbow, wrist motor units.
    modules_kg: [f64; 3],
    tube_kg: f64,
    column_kg: f64,
    plate_kg: f64,
    /// Lift force, then shoulder, elbow and wrist torque, safety included.
    effort: [f64; 4],
    velocity: [f64; 4],
    accel: [f64; 4],
    /// Static moment the shoulder bearing holds at full stretch.
    shoulder_nm: f64,
    droop_m: f64,
    total_kg: f64,
    grip_n: f64,
    tip_free: f64,
    tip_bolted: f64,
}

fn size_arm(
    task: &ArmTask,
    shape: &ArmShape,
    arm: Tube,
    column: Tube,
    bearings_kg: [f64; 2],
    pace: [f64; 4],
) -> Sizing {
    let [tip_speed, tip_accel, lift_speed, lift_accel] = pace;
    let l = shape.link_m;
    let r = 2.0 * l;
    let payload = task.item.mass_kg;
    let gripper = gripper_mass_kg(payload);
    let arm_kg_m = arm.area_m2() * ALU_KG_M3.value;
    let tube_kg = arm_kg_m * l;
    let arm_ei = ALU_GPA.value * 1e9 * arm.second_moment_m4();
    let column_ei = STEEL_GPA.value * 1e9 * column.second_moment_m4();

    // Both joints turning together move the tip at ω·(2L) + ω·L.
    let omega = tip_speed / (3.0 * l);
    let alpha = tip_accel / (3.0 * l);
    let velocity = [lift_speed, omega, omega, 3.0];
    let accel = [lift_accel, alpha, alpha, 6.0];

    let drop = shape.stack_m + GRIPPER_DROP_M;
    let shoulder_top = shape.tool_z[1] + drop;
    let column_m = shoulder_top + 0.20;
    let column_kg = (column.area_m2() * STEEL_KG_M3.value + RAIL_KG_PER_M.value) * column_m;
    let plate_m = (column.side + 0.30).max(0.50);
    let plate_kg = plate_m * plate_m * PLATE_THICK_M.value * STEEL_KG_M3.value;

    let item = task.item.size_m;
    let spin = (payload * (item[0].powi(2) + item[1].powi(2)) + gripper * 0.18) / 12.0;
    let tilt = FLOOR_TILT_DEG.value.to_radians().sin();
    let sf = JOINT_SAFETY.value;

    let bearing = [bearings_kg[0], bearings_kg[1], 0.0];
    let mut modules = [0, 1, 2].map(|i| module_mass_kg(0.0) + bearing[i]);
    let mut effort = [0.0; 4];
    // Heavier motors need heavier motors. The weight settles within a few rounds.
    for _ in 0..50 {
        let tip = payload + gripper + modules[2];
        // Masses beyond the elbow and all masses, as (kg, distance from shoulder).
        let outer = [(tip, r), (tube_kg, 1.5 * l)];
        let inner = [(modules[1], l), (tube_kg, 0.5 * l)];
        let rod = tube_kg * l * l / 12.0;
        let m11: f64 = outer
            .iter()
            .chain(&inner)
            .map(|(m, d)| m * d * d)
            .sum::<f64>()
            + 2.0 * rod
            + spin;
        let m12: f64 = outer.iter().map(|(m, d)| m * d * (d - l)).sum::<f64>() + rod + spin;
        let m22: f64 = outer.iter().map(|(m, d)| m * (d - l).powi(2)).sum::<f64>() + rod + spin;
        let hold_1 = static_torque_nm(&outer) + static_torque_nm(&inner);
        let hold_2 = static_torque_nm(&outer.map(|(m, d)| (m, d - l)));
        let lifted =
            CARRIAGE_KG.value + modules.iter().sum::<f64>() + 2.0 * tube_kg + gripper + payload;
        effort = [
            sf * lifted * (G + accel[0]),
            sf * (m11 * alpha + m12 * alpha + spin * accel[3] + tilt * hold_1),
            sf * (m12 * alpha + m22 * alpha + spin * accel[3] + tilt * hold_2),
            sf * spin * (2.0 * alpha + accel[3]),
        ];
        let next = [0, 1, 2].map(|i| module_mass_kg(effort[i + 1]) + bearing[i]);
        let change: f64 = next.iter().zip(&modules).map(|(a, b)| (a - b).abs()).sum();
        modules = next;
        if change < 1e-6 {
            break;
        }
    }

    // Sag at full stretch. A bent elbow twists the inner tube instead, which
    // moves the tip less for a square tube, so straight is the worst case.
    let tip_n = (payload + gripper + modules[2]) * G;
    let w = arm_kg_m * G;
    let elbow_nm = tip_n * l + w * l * l / 2.0;
    let inner_end_n = tip_n + tube_kg * G + modules[1] * G;
    let shoulder_nm = inner_end_n * l + elbow_nm + w * l * l / 2.0;
    let on_carriage = (CARRIAGE_KG.value * 0.5 + modules[0]) * G * SHOULDER_OFFSET_M;
    let column_nm = shoulder_nm + (inner_end_n + tube_kg * G) * SHOULDER_OFFSET_M + on_carriage;
    let droop_m = tube_droop_m(arm_ei, l, tip_n, 0.0, w)
        + tube_droop_m(arm_ei, l, inner_end_n, elbow_nm, w)
        + tube_tilt_rad(arm_ei, l, inner_end_n, elbow_nm, w) * l
        + shoulder_nm / (BEARING_STIFFNESS.value * bearing[0]) * r
        + elbow_nm / (BEARING_STIFFNESS.value * bearing[1]) * l
        + column_nm * shoulder_top / column_ei * (r + SHOULDER_OFFSET_M);

    let base_kg = column_kg + plate_kg + LIFT_DRIVE_KG.value;
    let out_kg = payload + gripper + modules[1] + modules[2] + 2.0 * tube_kg;
    let total_kg = base_kg + CARRIAGE_KG.value + modules[0] + out_kg - payload;
    // Tipping about the front edge of the plate, arm straight out at the top,
    // while the arm stops hard.
    let edge = plate_m / 2.0;
    let moving_kg = out_kg + CARRIAGE_KG.value + modules[0];
    let push = column_nm - moving_kg * G * edge + out_kg * tip_accel * shoulder_top;
    let hold = base_kg * G * edge;
    let bolts = 2.0 * ANCHOR_N.value * (plate_m - 0.10);

    let whip = (tip_accel).hypot(5.0 * omega * omega * l);
    let grip_n = vacuum_lift_n(payload, lift_accel, VACUUM_SAFETY.value).max(vacuum_sideways_n(
        payload,
        whip,
        MU_VACUUM_DRY.value,
        VACUUM_SAFETY.value,
    ));
    Sizing {
        arm,
        column,
        shape: *shape,
        column_m,
        plate_m,
        gripper_kg: gripper,
        modules_kg: modules,
        tube_kg,
        column_kg,
        plate_kg,
        effort,
        velocity,
        accel,
        shoulder_nm,
        droop_m,
        total_kg,
        grip_n,
        tip_free: hold / push.max(1.0),
        tip_bolted: (hold + bolts) / push.max(1.0),
    }
}

/// Largest shoulder angle at which the inner link still passes the column.
fn shoulder_limit_rad(arm: Tube, column: Tube, link_m: f64) -> f64 {
    let half = column.side / 2.0;
    let need = arm.side / 2.0 + 0.03;
    let clear = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        (0..=40).all(|i| {
            let d = link_m * f64::from(i) / 40.0;
            let (x, y) = (SHOULDER_OFFSET_M + d * c, d * s);
            let gap = [(x.abs() - half).max(0.0), (y.abs() - half).max(0.0)];
            gap[0].hypot(gap[1]) >= need
        })
    };
    (90..=160)
        .map(f64::from)
        .take_while(|d| clear(*d))
        .last()
        .unwrap_or(90.0)
        .to_radians()
}

fn build_arm(task: &ArmTask, s: &Sizing, pace: [f64; 4]) -> RobotConcept {
    let ArmShape {
        link_m: l,
        tool_z,
        stack_m: stack,
    } = s.shape;
    let (a, col) = (s.arm.side, s.column.side);
    let drop = stack + GRIPPER_DROP_M;
    let start_z = tool_z[0] + drop;
    let front = SHOULDER_OFFSET_M / 2.0;
    let [m_shoulder, m_elbow, m_wrist] = s.modules_kg;
    let pad = [
        (task.item.size_m[0] * 0.8).min(0.4),
        (task.item.size_m[1] * 0.8).min(0.3),
        0.06,
    ];

    let links = vec![
        link(
            "base",
            &[
                Part::block(
                    s.plate_kg,
                    [0.0, 0.0, PLATE_THICK_M.value / 2.0],
                    [s.plate_m, s.plate_m, PLATE_THICK_M.value],
                ),
                Part::tube(
                    s.column_kg,
                    [0.0, 0.0, s.column_m / 2.0],
                    s.column,
                    s.column_m,
                    2,
                ),
                Part::block(
                    LIFT_DRIVE_KG.value,
                    [0.0, 0.0, s.column_m - 0.1],
                    [col, col, 0.2],
                ),
            ],
            vec![
                boxed(
                    [s.plate_m, s.plate_m, PLATE_THICK_M.value],
                    [0.0, 0.0, PLATE_THICK_M.value / 2.0],
                    "frame",
                ),
                boxed(
                    [col, col, s.column_m],
                    [0.0, 0.0, s.column_m / 2.0],
                    "frame",
                ),
            ],
        ),
        // The carriage frame sits on the shoulder axis.
        link(
            "carriage",
            &[
                Part::block(
                    CARRIAGE_KG.value,
                    [-front, 0.0, 0.0],
                    [0.10, col + 0.10, 0.30],
                ),
                Part::block(m_shoulder, [0.0; 3], [a, a, 0.15]),
            ],
            vec![
                boxed(
                    [SHOULDER_OFFSET_M - col / 2.0, col.max(a), 0.08],
                    [-(SHOULDER_OFFSET_M - col / 2.0) / 2.0, 0.0, a / 2.0 + 0.05],
                    "drive",
                ),
                drum(a * 0.6, a + 0.05, [0.0; 3], 0.0, "drive"),
            ],
        ),
        link(
            "inner_arm",
            &[
                Part::tube(s.tube_kg, [l / 2.0, 0.0, 0.0], s.arm, l, 0),
                Part::block(m_elbow, [l, 0.0, 0.0], [a, a, 0.12]),
            ],
            vec![
                boxed([l, a, a], [l / 2.0, 0.0, 0.0], "arm"),
                drum(a * 0.6, a + stack, [l, 0.0, -stack / 2.0], 0.0, "drive"),
            ],
        ),
        link(
            "outer_arm",
            &[
                Part::tube(s.tube_kg, [l / 2.0, 0.0, 0.0], s.arm, l, 0),
                Part::block(m_wrist, [l, 0.0, 0.0], [a, a, 0.10]),
            ],
            vec![boxed([l, a, a], [l / 2.0, 0.0, 0.0], "arm")],
        ),
        link(
            "gripper",
            &[Part::block(
                s.gripper_kg,
                [0.0, 0.0, -GRIPPER_DROP_M + 0.05],
                [0.30, 0.30, 0.10],
            )],
            vec![
                drum(
                    0.03,
                    GRIPPER_DROP_M - pad[2],
                    [0.0, 0.0, -(GRIPPER_DROP_M - pad[2]) / 2.0],
                    0.0,
                    "gripper",
                ),
                boxed(pad, [0.0, 0.0, -GRIPPER_DROP_M + pad[2] / 2.0], "gripper"),
            ],
        ),
        // A frame on the grip face, with no body.
        Link {
            name: "tool".to_string(),
            mass_kg: 0.0,
            com: [0.0; 3],
            inertia: [0.0; 3],
            visuals: Vec::new(),
        },
    ];

    let turn = shoulder_limit_rad(s.arm, s.column, l);
    let bend = ELBOW_DEG.map(f64::to_radians);
    let elbow = if task.elbow_left {
        bend
    } else {
        [-bend[1], -bend[0]]
    };
    let limits = [
        [0.0, tool_z[1] - tool_z[0]],
        [-turn, turn],
        elbow,
        [-std::f64::consts::PI, std::f64::consts::PI],
    ];
    let names = ["lift", "shoulder", "elbow", "wrist"];
    let origins = [
        [SHOULDER_OFFSET_M, 0.0, start_z],
        [0.0, 0.0, 0.0],
        [l, 0.0, -stack],
        [l, 0.0, 0.0],
    ];
    // The shoulder turns the inner arm on the carriage, so both share a frame.
    let mut joints: Vec<Joint> = (0..4)
        .map(|i| Joint {
            name: names[i].to_string(),
            parent: links[i].name.clone(),
            child: links[i + 1].name.clone(),
            kind: if i == 0 {
                JointKind::Prismatic
            } else {
                JointKind::Revolute
            },
            axis: [0.0, 0.0, 1.0],
            origin: origins[i],
            lower: limits[i][0],
            upper: limits[i][1],
            effort: s.effort[i],
            velocity: s.velocity[i],
            accel: s.accel[i],
            motor_w: motor_size_w(s.effort[i] * s.velocity[i] / DRIVE_EFFICIENCY.value),
        })
        .collect();
    joints.push(Joint {
        name: "tool_mount".to_string(),
        parent: "gripper".to_string(),
        child: "tool".to_string(),
        kind: JointKind::Fixed,
        axis: [0.0, 0.0, 1.0],
        origin: [0.0, 0.0, -GRIPPER_DROP_M],
        lower: 0.0,
        upper: 0.0,
        effort: 0.0,
        velocity: 0.0,
        accel: 0.0,
        motor_w: 0.0,
    });

    let reach = 2.0 * l * (bend[0] / 2.0).cos();
    let mass = task.item.mass_kg;
    let bolts = if s.tip_free < LEAST_TIPPING_RESERVE.value {
        "It would not be safe standing loose, so it must be bolted to the floor."
    } else {
        "Bolt it to the floor all the same."
    };
    let reasons = vec![
        format!(
            "Arm: two links of {l:.2} m reach {reach:.2} m from the shoulder. That covers {} with 5 cm to spare.",
            if task.corners.is_empty() {
                "the pick point and the put-down point"
            } else {
                "every pallet corner and the pick point"
            }
        ),
        format!(
            "Lift: the grip face travels from {:.2} m to {:.2} m above the floor, so a carried item clears {} by 5 cm. The column is {:.2} m tall and the lowest clear height is {:.2} m.",
            tool_z[0],
            tool_z[1],
            if task.corners.is_empty() {
                "both ends"
            } else {
                "the finished stack"
            },
            s.column_m,
            task.ceiling_m
        ),
        format!(
            "Tubes: aluminium {} for the arm and steel {} for the column. The tip sags {:.1} mm at full stretch with the item, against a limit of {:.0} mm.",
            s.arm.label(),
            s.column.label(),
            s.droop_m * 1e3,
            DROOP_LIMIT_MM.value
        ),
        format!(
            "Load: {mass:.1} kg of item and {:.1} kg of gripper. At full stretch the shoulder bearing holds {:.0} N·m. The column carries that, so the turning motors only have to speed the arm up.",
            s.gripper_kg, s.shoulder_nm
        ),
        format!(
            "Lift motor: {:.0} N with a safety factor of {}, at {:.1} m/s. It needs a brake that holds the arm when the power goes off.",
            s.effort[0], JOINT_SAFETY.value, s.velocity[0]
        ),
        format!(
            "Suction: {:.0} N, sized for the hardest sideways swing with a safety factor of {}. Film can leak, so try it on real packs.",
            s.grip_n, VACUUM_SAFETY.value
        ),
        format!(
            "Standing: tipping is held {:.1} times over with four floor bolts, and {:.1} times without. {bolts}",
            s.tip_bolted, s.tip_free
        ),
        format!(
            "Safety: the tool moves at up to {:.1} m/s. A person must not walk into that, so it needs a fence or a scanner, and a safety check by a specialist.",
            pace[0]
        ),
        "This is a computed idea. It has not been built or tested.".to_string(),
    ];
    RobotConcept {
        id: format!("concept-{}", task.job_id),
        name: "Made-to-measure column arm".to_string(),
        job_id: task.job_id.clone(),
        links,
        joints,
        mobile: false,
        base: task.base,
        total_mass_kg: s.total_kg,
        payload_kg: mass,
        reach_m: reach,
        height_range_m: tool_z,
        envelope_m: [
            s.plate_m / 2.0 + SHOULDER_OFFSET_M + a / 2.0 + inner_reach_m(l),
            s.plate_m.max(l),
            s.column_m,
        ],
        battery_wh: None,
        tip_over_factor: s.tip_bolted,
        effort: Effort {
            grip_force_n: Some(s.grip_n),
            traction_force_n: None,
            peak_joint_torque_nm: Some(s.shoulder_nm),
            ..Effort::default()
        },
        reasons,
    }
}

/// Adds the power figures, which need the real cycle.
fn with_energy(mut c: RobotConcept, task: &ArmTask, mean_s: f64, need_s: f64) -> RobotConcept {
    let eta = DRIVE_EFFICIENCY.value;
    let base_kg = c.links.first().map_or(0.0, |l| l.mass_kg);
    let moving_kg = c.total_mass_kg - base_kg;
    let mut joules = 0.0;
    for place in &task.places {
        let Some(steps) = arm_cycle(&c, task.pick, *place, task.item.size_m[2]) else {
            continue;
        };
        for step in &steps {
            let kg = moving_kg + if step.holding { task.item.mass_kg } else { 0.0 };
            let rise = step.joints.to[0] - step.joints.from[0];
            let (v, w1, w2) = (
                step.joints.top_speed(0),
                step.joints.top_speed(1),
                step.joints.top_speed(2),
            );
            // Torque over acceleration is inertia. Using the sized torque keeps
            // this on the high side: it includes the safety factor.
            let inertia = |i: usize| c.joints[i].effort / c.joints[i].accel;
            joules += (kg * G * rise.max(0.0)
                + 0.5 * kg * v * v
                + 0.5 * inertia(1) * w1 * w1
                + 0.5 * inertia(2) * w2 * w2)
                / eta;
        }
    }
    joules /= task.places.len().max(1) as f64;
    let idle_w = ARM_CONTROLS_W.value + VACUUM_PUMP_W.value;
    let average = joules * task.items_per_h / 3600.0 + idle_w;
    let working = |i: usize| c.joints[i].effort / JOINT_SAFETY.value * c.joints[i].velocity / eta;
    let peak = working(0).max(working(1) + working(2) + working(3)) + idle_w;
    c.effort.average_power_w = average;
    c.effort.peak_power_w = peak;
    c.effort.energy_per_shift_wh = average * task.shift_h;
    c.reasons.insert(
        2,
        format!(
            "Pace: one item takes {mean_s:.1} s on average. The line allows {need_s:.1} s after time for stops and pallet changes."
        ),
    );
    c.reasons.insert(
        3,
        format!(
            "Power: about {average:.0} W on average and {peak:.0} W at the most, or {:.1} kWh a shift.",
            average * task.shift_h / 1000.0
        ),
    );
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Walks out along the straight arm in small steps, adding up the bending
    /// from the real loads, instead of using beam formulas.
    #[test]
    fn sag_matches_a_step_by_step_walk_along_the_arm() {
        let pose = |x: f64, y: f64, z: f64| ToolPose {
            xyz: [x, y, z],
            yaw: 0.0,
        };
        let task = ArmTask {
            job_id: "t".to_string(),
            item: Load {
                mass_kg: 12.3,
                size_m: [0.34, 0.255, 0.30],
            },
            pick: pose(1.2, -0.6, 1.2),
            places: vec![pose(1.6, 0.8, 1.66)],
            corners: Vec::new(),
            elbow_left: true,
            items_per_h: 200.0,
            shift_h: 8.0,
            ceiling_m: 5.0,
            base: None,
        };
        let shape = ArmShape {
            link_m: 0.8,
            tool_z: [0.4, 2.0],
            stack_m: 0.15,
        };
        let (arm, column, bearings) = (tube(120, 5), tube(160, 8), [9.0, 5.0]);
        let s = size_arm(&task, &shape, arm, column, bearings, PACE[2]);

        let (l, r) = (0.8, 1.6);
        let ei = 69e9 * arm.second_moment_m4();
        let tube_n_m = s.tube_kg / l * G;
        let tip_n = (12.3 + s.gripper_kg + s.modules_kg[2]) * G;
        let elbow_n = s.modules_kg[1] * G;
        let bending = |x: f64| {
            let mut m = tip_n * (r - x) + tube_n_m * (r - x).powi(2) / 2.0;
            if x < l {
                m += elbow_n * (l - x);
            }
            m
        };
        // The column leans first, then the shoulder bearing gives a little.
        let carried = (CARRIAGE_KG.value * 0.5 + s.modules_kg[0]) * G * 0.30;
        let hanging = tip_n + elbow_n + tube_n_m * r;
        let column_nm = bending(0.0) + hanging * 0.30 + carried;
        let lean = column_nm * (2.0 + 0.15 + 0.25) / (210e9 * column.second_moment_m4());
        let mut tilt = lean + bending(0.0) / (1.9e5 * 9.0);
        let mut sag = lean * 0.30;
        let steps = 40_000;
        let h = r / f64::from(steps);
        for i in 0..steps {
            let x = (f64::from(i) + 0.5) * h;
            if i == steps / 2 {
                tilt += bending(l) / (1.9e5 * 5.0);
            }
            tilt += bending(x) / ei * h;
            sag += tilt * h;
        }
        assert!((s.droop_m - sag).abs() < 1e-3 * sag, "{} {sag}", s.droop_m);
        assert!((s.shoulder_nm - bending(0.0)).abs() < 1e-6);
        // Bending stress stays far below what the aluminium can take (about
        // 250 MPa), so stiffness is what sizes the tubes.
        let stress_mpa = bending(0.0) * 0.06 / arm.second_moment_m4() / 1e6;
        assert!(stress_mpa < 25.0, "{stress_mpa}");
    }
}
