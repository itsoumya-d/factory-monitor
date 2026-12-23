//! A low cart that lifts and carries one load, sized for the narrowest place
//! on its way.

use crate::concept::{
    ConceptError, ENDLESS_RAD, Part, STEEL_KG_M3, assumed, boxed, drum, link, module_mass_kg,
    motor_size_w, tube,
};
use crate::fit::LaneNeed;
use crate::fleet::{STARTS_PER_TRIP, average_drive_w, battery_for_shift_wh};
use crate::physics::{
    BRAKE_DECEL, CRR, Constant, DRIVE_ACCEL, DRIVE_EFFICIENCY, G, JOINT_SAFETY, MOBILE_AUX_W,
    MU_DRY, PERSON_CLEARANCE_M, SHARED_SPEED_M_S, SLOW_ZONE_M_S, adhesion_limit_n,
    traction_force_n,
};
use crate::types::{Effort, Joint, JointKind, Load, RobotConcept};

const PACK_WH_PER_KG: Constant = assumed("Battery energy per kg of pack", 130.0, "Wh/kg");
const TIP_SHARE: Constant = assumed(
    "Least tipping reserve of a cart while braking",
    2.0,
    "times",
);
pub const SLOW_ZONE_SIDE_M: Constant = Constant {
    name: "Free space on each side in a slow zone, as the MiR250 asks for",
    value: 0.16,
    unit: "m",
    source: "https://www.hartfiel.com/wp-content/uploads/2024/04/MiR250-Specs.pdf",
};

/// Constants behind the cart, on top of `physics::MOBILE_CONSTANTS`.
pub const CART_CONSTANTS: &[Constant] = &[STEEL_KG_M3, PACK_WH_PER_KG, TIP_SHARE, SLOW_ZONE_SIDE_M];

const WHEEL_RADIUS_M: f64 = 0.10;
pub(crate) const CART_NAME: &str = "Made-to-measure lift cart";

/// What a cart has to do.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CartTask {
    pub job_id: String,
    pub load: Load,
    /// Narrowest place on the way, already on the safe side.
    pub narrowest_m: f64,
    pub narrowest_label: String,
    pub people_share_aisles: bool,
    pub slope_pct: f64,
    pub one_way_m: f64,
    pub trips_per_h: f64,
    pub shift_h: f64,
    /// Hours the battery has to last without a charger. One shift when nothing is
    /// said.
    #[cfg_attr(feature = "serde", serde(default))]
    pub battery_h: Option<f64>,
    /// Work height at both ends, when both are known.
    pub work_heights_m: Option<[f64; 2]>,
}

/// Narrowest cart that still has room for two drive wheels, metres.
const MIN_CART_WIDTH_M: f64 = 0.50;
const DECK_STROKE_M: f64 = 0.06;
const LOW_DECK_M: f64 = 0.28;
/// Heavier loads are not lifted by hand (ISO 11228-1). They wait on a stand,
/// and the cart drives in under them.
pub const BY_HAND_KG: f64 = 25.0;
/// Room for the legs of the stand on each side of the cart, metres.
const STAND_LEG_M: f64 = 0.10;
/// Free height between the lowered deck and a load on its stand, metres.
const UNDER_LOAD_M: f64 = 0.02;

/// Height above the floor for the underside of a load that a robot of this height
/// drives in under, metres.
pub fn stand_height_m(robot_height_m: f64) -> f64 {
    robot_height_m + UNDER_LOAD_M
}

/// Free width a cart for this load needs, first with people walking past it
/// and then in a slow zone, metres.
pub fn cart_width_needs_m(load: &Load) -> [f64; 2] {
    let body = load.size_m[1].min(load.size_m[0]).max(MIN_CART_WIDTH_M);
    [
        body + 2.0 * PERSON_CLEARANCE_M.value,
        body + 2.0 * SLOW_ZONE_SIDE_M.value,
    ]
}

/// Width a cart for this load gets where there is room for it, metres. A small
/// load gets a cart of 0.6 m, which stands better. A cart that drives in under its
/// load has to pass between the legs of the stand.
fn best_width_m(load: &Load) -> f64 {
    if load.mass_kg > BY_HAND_KG {
        (load.size_m[0].min(load.size_m[1]) - 2.0 * STAND_LEG_M).max(MIN_CART_WIDTH_M)
    } else {
        0.60
    }
}

/// Lanes to look for before the cart is drawn.
pub(crate) fn cart_lane_need(load: &Load, people: bool) -> LaneNeed {
    let [open, slow] = cart_width_needs_m(load);
    LaneNeed {
        body_m: best_width_m(load).max(load.size_m[0].min(load.size_m[1])),
        open_m: if people { open } else { slow },
        slow_m: Some(slow),
    }
}

/// Free widths a drawn cart needs with this load on it.
pub fn concept_lane_need(cart: &RobotConcept, load: &Load, people: bool) -> LaneNeed {
    let body_m = cart.envelope_m[1].max(load.size_m[0].min(load.size_m[1]));
    let slow = body_m + 2.0 * SLOW_ZONE_SIDE_M.value;
    LaneNeed {
        body_m,
        open_m: if people {
            body_m + 2.0 * PERSON_CLEARANCE_M.value
        } else {
            slow
        },
        slow_m: Some(slow),
    }
}

/// Length of a cart for this load, metres.
pub fn cart_length_m(load: &Load) -> f64 {
    (load.size_m[0].max(load.size_m[1]) + 0.10).max(0.80)
}

/// Sizes a low cart that carries a load through the narrowest confirmed gap.
///
/// # Errors
/// Says what stands in the way, with the needed and the available figure.
pub fn lift_cart(task: &CartTask) -> Result<RobotConcept, ConceptError> {
    let [need_open, need_slow] = cart_width_needs_m(&task.load);
    let slow = task.people_share_aisles && task.narrowest_m < need_open;
    if task.narrowest_m < need_slow {
        return Err(ConceptError::NoRoom {
            what: format!("a cart with this load at {}", task.narrowest_label),
            need_m: need_slow,
            have_m: task.narrowest_m,
        });
    }
    let side = if slow || !task.people_share_aisles {
        SLOW_ZONE_SIDE_M.value
    } else {
        PERSON_CLEARANCE_M.value
    };
    // The load rides lengthways.
    let from_stand = task.load.mass_kg > BY_HAND_KG;
    let width = best_width_m(&task.load).min(task.narrowest_m - 2.0 * side);
    let length = cart_length_m(&task.load);
    let speed = SHARED_SPEED_M_S.value;

    // A deck at bench height saves lifting, if the cart stays steady with it.
    let bench = task
        .work_heights_m
        .map(|[a, b]| a.min(b).clamp(LOW_DECK_M, 0.95) - DECK_STROKE_M)
        .filter(|h| *h > LOW_DECK_M && !from_stand);
    let mut last = None;
    for deck in bench.into_iter().chain([LOW_DECK_M]) {
        let concept = build_cart(task, [length, width, deck], speed, slow, side);
        if concept.tip_over_factor >= TIP_SHARE.value {
            let total = concept.total_mass_kg + task.load.mass_kg;
            let need = traction_force_n(total, task.slope_pct, DRIVE_ACCEL.value, CRR.value);
            // Two middle wheels on springs carry half the weight.
            let have = adhesion_limit_n(total / 2.0, task.slope_pct, MU_DRY.value);
            if need > have {
                return Err(ConceptError::Unstable {
                    what: "The drive wheels would slip on this slope.".to_string(),
                    need,
                    have,
                });
            }
            return Ok(concept);
        }
        last = Some(concept.tip_over_factor);
    }
    Err(ConceptError::Unstable {
        what: "The load is too tall for a cart this size. It could tip while braking.".to_string(),
        need: TIP_SHARE.value,
        have: last.unwrap_or(0.0),
    })
}

fn build_cart(
    task: &CartTask,
    [length, width, deck]: [f64; 3],
    speed: f64,
    slow: bool,
    side: f64,
) -> RobotConcept {
    let load = task.load.mass_kg;
    let (plate, bar) = match load {
        m if m <= 300.0 => (0.004, tube(40, 3)),
        m if m <= 1000.0 => (0.008, tube(60, 4)),
        _ => (0.012, tube(80, 5)),
    };
    let steel = STEEL_KG_M3.value;
    let ring = 2.0 * (length + width) + 2.0 * width;
    let deck_kg = length * width * plate * steel;
    let legs = 4.0 * (deck - 0.15).max(0.0);
    let frame_kg = (2.0 * ring + legs) * bar.area_m2() * steel;
    let casters_kg = 4.0 * if load <= 300.0 { 1.0 } else { 3.0 };
    let electronics_kg = 10.0;
    let lift_kg = 8.0 + 0.02 * load;

    let battery_h = task.battery_h.unwrap_or(task.shift_h);
    let (mut battery_wh, mut wheel_kg) = (500.0, 4.0);
    let (mut own_kg, mut force, mut average) = (0.0, 0.0, 0.0);
    for _ in 0..50 {
        let body_kg = deck_kg
            + frame_kg
            + casters_kg
            + electronics_kg
            + lift_kg
            + battery_wh / PACK_WH_PER_KG.value;
        let next = body_kg + 2.0 * wheel_kg;
        let settled = (next - own_kg).abs() < 1e-6;
        own_kg = next;
        force = traction_force_n(own_kg + load, task.slope_pct, DRIVE_ACCEL.value, CRR.value);
        let torque = JOINT_SAFETY.value * force * WHEEL_RADIUS_M / 2.0;
        wheel_kg = 1.5 + module_mass_kg(torque);
        average = average_drive_w(
            own_kg + load,
            own_kg,
            task.one_way_m,
            speed,
            STARTS_PER_TRIP,
            CRR.value,
            task.trips_per_h,
        );
        battery_wh = (battery_for_shift_wh(average, battery_h) / 100.0).ceil() * 100.0;
        if settled {
            break;
        }
    }

    // Tipping over the front wheels while braking down the slope, and over the
    // side wheels in a 1.5 m bend.
    let low_kg = own_kg - deck_kg;
    let load_z = deck + task.load.size_m[2] / 2.0;
    let total = own_kg + load;
    let cg_z = (low_kg * deck * 0.5 + deck_kg * deck + load * load_z) / total;
    let slope_g = G * task.slope_pct / 100.0;
    let along = G * (length / 2.0 - 0.10) / (cg_z * (BRAKE_DECEL.value + slope_g));
    let across = G * (width / 2.0 - 0.04) / (cg_z * (speed * speed / 1.5 + slope_g));
    let tip = along.min(across);

    let torque = JOINT_SAFETY.value * force * WHEEL_RADIUS_M / 2.0;
    let spin = speed / WHEEL_RADIUS_M;
    let eta = DRIVE_EFFICIENCY.value;
    let wheel_motor = motor_size_w(torque * spin / eta);
    let lift_n = JOINT_SAFETY.value * (load + deck_kg) * G;
    let lift_speed = 0.02;
    let body_kg = low_kg - 2.0 * wheel_kg;
    let track = width / 2.0 - 0.03;
    let body_h = deck - 0.10;

    let wheel = |name: &str, y: f64| {
        (
            link(
                name,
                &[Part::block(wheel_kg, [0.0; 3], [0.2, 0.05, 0.2])],
                vec![drum(
                    WHEEL_RADIUS_M,
                    0.05,
                    [0.0; 3],
                    std::f64::consts::FRAC_PI_2,
                    "drive",
                )],
            ),
            Joint {
                name: format!("{name}_axle"),
                parent: "chassis".to_string(),
                child: name.to_string(),
                kind: JointKind::Revolute,
                axis: [0.0, 1.0, 0.0],
                origin: [0.0, y, WHEEL_RADIUS_M],
                lower: -ENDLESS_RAD,
                upper: ENDLESS_RAD,
                effort: torque,
                velocity: spin,
                accel: DRIVE_ACCEL.value / WHEEL_RADIUS_M,
                motor_w: wheel_motor,
            },
        )
    };
    let (left, left_axle) = wheel("left_wheel", track);
    let (right, right_axle) = wheel("right_wheel", -track);
    let links = vec![
        link(
            "chassis",
            &[Part::block(
                body_kg,
                [0.0, 0.0, 0.05 + body_h / 2.0],
                [length, width, body_h],
            )],
            vec![
                boxed(
                    [length, width - 0.12, body_h],
                    [0.0, 0.0, 0.05 + body_h / 2.0],
                    "frame",
                ),
                boxed(
                    [length * 0.4, width * 0.6, 0.10],
                    [-length * 0.2, 0.0, 0.12],
                    "battery",
                ),
                drum(0.05, 0.08, [length / 2.0 - 0.06, 0.0, 0.19], 0.0, "sensor"),
                drum(0.05, 0.08, [-length / 2.0 + 0.06, 0.0, 0.19], 0.0, "sensor"),
            ],
        ),
        link(
            "deck",
            &[Part::block(deck_kg, [0.0; 3], [length, width, plate])],
            vec![boxed([length, width, 0.03], [0.0, 0.0, -0.015], "frame")],
        ),
        left,
        right,
    ];
    let lift = Joint {
        name: "deck_lift".to_string(),
        parent: "chassis".to_string(),
        child: "deck".to_string(),
        kind: JointKind::Prismatic,
        axis: [0.0, 0.0, 1.0],
        origin: [0.0, 0.0, deck],
        lower: 0.0,
        upper: DECK_STROKE_M,
        effort: lift_n,
        velocity: lift_speed,
        accel: 0.1,
        motor_w: motor_size_w(lift_n * lift_speed / eta),
    };

    let zone = if slow {
        format!(
            "{} leaves only {side:.2} m on each side, so the cart may do at most {} m/s there. Paint the floor, and nobody may stand in it while the cart passes.",
            sentence(&task.narrowest_label),
            SLOW_ZONE_M_S.value
        )
    } else if task.people_share_aisles {
        format!(
            "{} is {:.2} m wide on the safe side, so there is at least {side:.1} m free on each side for people.",
            sentence(&task.narrowest_label),
            task.narrowest_m
        )
    } else {
        format!(
            "{} leaves {side:.2} m on each side. No people may walk there.",
            sentence(&task.narrowest_label)
        )
    };
    let reasons = vec![
        format!("Width: the cart is {width:.2} m wide. {zone}"),
        if load > BY_HAND_KG {
            format!(
                "Deck: {deck:.2} m high. The load has to wait on a stand at both ends, with its underside {:.2} m above the floor. The cart drives in under it and lifts it {:.0} mm. A pallet that is stacked on such a stand ends up that much higher too.",
                stand_height_m(deck),
                (DECK_STROKE_M - UNDER_LOAD_M) * 1e3
            )
        } else {
            format!(
                "Deck: {deck:.2} m high, and it lifts {:.0} mm. Somebody or a roller table puts the load on it.",
                DECK_STROKE_M * 1e3
            )
        },
        format!(
            "Push: {force:.0} N gets {total:.0} kg moving on a {:.1} % slope. Each wheel motor gives {torque:.1} N·m with a safety factor of {}.",
            task.slope_pct, JOINT_SAFETY.value
        ),
        format!(
            "Battery: about {average:.0} W on average for {battery_h:.0} h. With 80 % of the pack in use and a worn pack at 80 %, that takes {battery_wh:.0} Wh. {}",
            if task.battery_h.is_some() {
                "There is no place for a charging station, so it has to last the whole day."
            } else {
                "It charges at a station when it runs low."
            }
        ),
        format!(
            "Steady: tipping while braking or turning is held {tip:.1} times over. The least we accept is {}.",
            TIP_SHARE.value
        ),
        "Safety: it needs certified floor scanners and a safety check by a specialist before it may drive near people.".to_string(),
        "This is a computed idea. It has not been built or tested.".to_string(),
    ];
    RobotConcept {
        id: format!("concept-{}", task.job_id),
        name: CART_NAME.to_string(),
        job_id: task.job_id.clone(),
        links,
        joints: vec![lift, left_axle, right_axle],
        mobile: true,
        base: None,
        total_mass_kg: own_kg,
        payload_kg: load,
        reach_m: 0.0,
        height_range_m: [deck, deck + DECK_STROKE_M],
        envelope_m: [length, width, deck],
        battery_wh: Some(battery_wh),
        tip_over_factor: tip,
        effort: Effort {
            grip_force_n: Some(load * G),
            traction_force_n: Some(force),
            peak_joint_torque_nm: Some(torque / JOINT_SAFETY.value),
            peak_power_w: force * speed / eta + MOBILE_AUX_W.value,
            average_power_w: average,
            energy_per_shift_wh: average * task.shift_h,
        },
        reasons,
    }
}

fn sentence(label: &str) -> String {
    let mut chars = label.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

/// Top speed of a mobile concept, metres per second.
pub fn top_speed_m_s(c: &RobotConcept) -> Option<f64> {
    c.joints
        .iter()
        .find(|j| c.mobile && j.upper >= ENDLESS_RAD)
        .map(|j| j.velocity * WHEEL_RADIUS_M)
}
