//! The formulas and the numbers behind them.
//!
//! Every number that is not measured on site is a [`Constant`] with a unit and
//! a source, so a proposal can list exactly what it leaned on.

use crate::types::Assumption;

/// Standard gravity, m/s².
pub const G: f64 = 9.81;

/// A number we did not measure on site, and where it came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Constant {
    pub name: &'static str,
    pub value: f64,
    pub unit: &'static str,
    /// Source URL, or [`ASSUMED`].
    pub source: &'static str,
}

impl Constant {
    pub fn assumption(&self) -> Assumption {
        let value = if self.unit.is_empty() {
            format!("{}", self.value)
        } else {
            format!("{} {}", self.value, self.unit)
        };
        Assumption {
            name: self.name.to_string(),
            value,
            source: self.source.to_string(),
        }
    }
}

pub const ASSUMED: &str = "assumption";

const fn constant(
    name: &'static str,
    value: f64,
    unit: &'static str,
    source: &'static str,
) -> Constant {
    Constant {
        name,
        value,
        unit,
        source,
    }
}

const MIR250: &str = "https://www.hartfiel.com/wp-content/uploads/2024/04/MiR250-Specs.pdf";
const MIR1200: &str = "https://www.konicaminolta.com.au/wp-content/uploads/2025/06/MiR1200-Pallet-Jack-Specifications-2.101.pdf";
const MIR600_GUIDE: &str =
    "https://jk.solemedia.de/fileadmin/user_upload/MiR600_User_Guide_2.0_en.pdf";
const GT_3691: &str = "https://www.gt-engineering.it/en/insights/machinery-safety/norma-iso-3691-4-2020-gt-engineering/";
const TUV_AGV: &str = "https://tuv-rheinlandprod-media.e-spirit.cloud/f117df9a-386d-4f14-b01c-221f621297b3/example-media/industrial-lifecycle/tuv-rheinland-automatic-guided-vehicles-whitepaper-en_neu.pdf";
const SCHMALZ_FORCE: &str = "https://www.schmalz.com/en/vacuum-knowledge/the-vacuum-system-and-its-components/system-design-calculation-example/theoretical-holding-force-of-a-suction-cup";
const SCHMALZ_PUMP: &str = "https://www.schmalz.com/en/career-company/latest/news/energy-saving-in-vacuum-automation-pump-instead-of-ejector";
const JOINT_SF: &str = "https://openelab.io/da/blogs/learn/robot-actuator-sizing-guide-torque-speed-gear-ratio-kv-encoder-and-voltage";
const ROBOTIQ_KITS: &str =
    "https://blog.robotiq.com/hubfs/Palletizing_Solution_ComparativeChart_EN.pdf";
const MIT_ROBOTS: &str = "https://mit-serc.pubpub.org/pub/puzzle-of-missing-robots/release/1";
const FLEET_NOTES: &str = "https://studylib.net/doc/27403470/ie455---lecture-6";

// Driving.
pub const CRR: Constant = constant(
    "Rolling resistance, plastic wheel on smooth concrete",
    0.02,
    "",
    ASSUMED,
);
pub const MU_DRY: Constant = constant("Grip of the drive wheels on a dry floor", 0.4, "", ASSUMED);
pub const DRIVE_EFFICIENCY: Constant = constant("Motor and gearbox efficiency", 0.75, "", ASSUMED);
pub const DRIVE_ACCEL: Constant =
    constant("How hard a mobile robot speeds up", 0.3, "m/s²", MIR250);
pub const TURN_RAD_S: Constant = constant(
    "How fast a mobile robot turns on the spot",
    0.6,
    "rad/s",
    ASSUMED,
);
pub const BRAKE_DECEL: Constant = constant(
    "How hard a mobile robot brakes, from its safety field sizes",
    1.2,
    "m/s²",
    MIR600_GUIDE,
);
pub const MOBILE_AUX_W: Constant = constant(
    "Computer and sensors on a mobile robot, from its standby time",
    90.0,
    "W",
    MIR250,
);

// Room for people beside a moving robot.
pub const PERSON_CLEARANCE_M: Constant = constant(
    "Free space on each side of a robot where people walk (ISO 3691-4, quoted)",
    0.5,
    "m",
    GT_3691,
);
pub const SLOW_ZONE_M_S: Constant =
    constant("Top speed in a marked narrow stretch", 0.3, "m/s", TUV_AGV);
pub const SHARED_SPEED_M_S: Constant = constant(
    "Top speed where people walk; faster needs a closed-off zone",
    1.2,
    "m/s",
    GT_3691,
);

// Gripping.
pub const MU_VACUUM_DRY: Constant =
    constant("Grip of a suction cup on dry film", 0.5, "", SCHMALZ_FORCE);
pub const VACUUM_SAFETY: Constant = constant(
    "Safety factor for suction on wrapped packs",
    2.0,
    "",
    SCHMALZ_FORCE,
);
pub const VACUUM_PUMP_W: Constant = constant("Electric vacuum pump", 55.0, "W", SCHMALZ_PUMP);

// Fixed arms.
pub const JOINT_SAFETY: Constant =
    constant("Safety factor on every joint motor", 1.5, "", JOINT_SF);
pub const ARM_CYCLE_S: Constant = constant(
    "Pick and place time of a palletising cobot (10 per minute)",
    6.0,
    "s",
    ROBOTIQ_KITS,
);
pub const BIG_ARM_CYCLE_S: Constant = constant(
    "Pick and place time of a large fenced palletiser",
    3.6,
    "s",
    ASSUMED,
);
pub const GRIP_S: Constant = constant("Time to grip an item", 0.6, "s", ASSUMED);
pub const RELEASE_S: Constant = constant("Time to let an item go", 0.4, "s", ASSUMED);
pub const ARM_AVAILABILITY: Constant = constant(
    "Share of the time an arm really works, after stops and pallet changes",
    0.8,
    "",
    ASSUMED,
);

pub const CELL_COST: Constant = constant(
    "Cost of a finished robot cell, compared with the arm alone",
    4.0,
    "times",
    MIT_ROBOTS,
);

// Fleets, batteries and chargers.
pub const FLEET_AVAILABILITY: Constant = constant(
    "Share of the time a mobile robot is ready to work",
    0.9,
    "",
    ASSUMED,
);
pub const TRAFFIC_FACTOR: Constant = constant(
    "Time left after mobile robots wait for each other",
    0.85,
    "",
    FLEET_NOTES,
);
pub const SPEED_SHARE: Constant =
    constant("Average speed as a share of top speed", 0.55, "", ASSUMED);
pub const LOAD_S: Constant = constant(
    "Time to take a load on, or put it down, as for the MiR1200",
    45.0,
    "s",
    MIR1200,
);
pub const USABLE_DEPTH: Constant = constant(
    "Part of the battery that is used, 90 % down to 10 %",
    0.8,
    "",
    MIR250,
);
pub const END_OF_LIFE: Constant = constant("Battery left when it is worn out", 0.8, "", MIR250);
pub const CHARGER_USE: Constant =
    constant("Share of the time a charger may be busy", 0.5, "", ASSUMED);

/// Constants behind any mobile robot suggestion.
pub const MOBILE_CONSTANTS: &[Constant] = &[
    CRR,
    MU_DRY,
    DRIVE_EFFICIENCY,
    DRIVE_ACCEL,
    TURN_RAD_S,
    BRAKE_DECEL,
    MOBILE_AUX_W,
    PERSON_CLEARANCE_M,
    SLOW_ZONE_M_S,
    SHARED_SPEED_M_S,
    FLEET_AVAILABILITY,
    TRAFFIC_FACTOR,
    SPEED_SHARE,
    LOAD_S,
    USABLE_DEPTH,
    END_OF_LIFE,
    CHARGER_USE,
];

/// Constants behind any arm suggestion.
pub const ARM_CONSTANTS: &[Constant] = &[
    MU_VACUUM_DRY,
    VACUUM_SAFETY,
    VACUUM_PUMP_W,
    JOINT_SAFETY,
    ARM_CYCLE_S,
    BIG_ARM_CYCLE_S,
    GRIP_S,
    RELEASE_S,
    ARM_AVAILABILITY,
    CELL_COST,
];

fn slope_angle(slope_pct: f64) -> f64 {
    (slope_pct / 100.0).atan()
}

/// Force to keep a mass rolling, newtons.
pub fn rolling_force_n(mass_kg: f64, slope_pct: f64, crr: f64) -> f64 {
    crr * mass_kg * G * slope_angle(slope_pct).cos()
}

/// Force to push a mass up a slope, newtons.
pub fn grade_force_n(mass_kg: f64, slope_pct: f64) -> f64 {
    mass_kg * G * slope_angle(slope_pct).sin()
}

/// `F = Crr·m·g·cos θ + m·g·sin θ + m·a`, newtons.
pub fn traction_force_n(mass_kg: f64, slope_pct: f64, accel_m_s2: f64, crr: f64) -> f64 {
    rolling_force_n(mass_kg, slope_pct, crr)
        + grade_force_n(mass_kg, slope_pct)
        + mass_kg * accel_m_s2
}

/// Electrical power for a force at a speed, watts.
pub fn electrical_power_w(force_n: f64, speed_m_s: f64, efficiency: f64) -> f64 {
    force_n * speed_m_s / efficiency
}

/// Most force the drive wheels can pass to the floor before they slip.
pub fn adhesion_limit_n(mass_on_drive_wheels_kg: f64, slope_pct: f64, mu: f64) -> f64 {
    mu * mass_on_drive_wheels_kg * G * slope_angle(slope_pct).cos()
}

/// Clear floor a moving robot watches in front of it, metres.
///
/// Our fit to the MiR600 field table, used as a planning default for robots of
/// that kind. It is not a safety calculation for a real robot.
pub fn protective_field_m(speed_m_s: f64) -> f64 {
    0.208 + 0.428 * speed_m_s + 0.420 * speed_m_s * speed_m_s
}

/// Fastest speed whose protective field still fits in `free_m`. Zero when not
/// even standing still leaves enough room.
pub fn speed_for_field_m_s(free_m: f64) -> f64 {
    let c = 0.208 - free_m;
    if c >= 0.0 {
        return 0.0;
    }
    (-0.428 + (0.428_f64.powi(2) - 4.0 * 0.420 * c).sqrt()) / (2.0 * 0.420)
}

/// Suction needed to lift an item straight up, newtons.
pub fn vacuum_lift_n(mass_kg: f64, accel_m_s2: f64, safety: f64) -> f64 {
    mass_kg * (G + accel_m_s2) * safety
}

/// Suction needed when a level cup carries an item sideways, newtons.
pub fn vacuum_sideways_n(mass_kg: f64, accel_m_s2: f64, mu: f64, safety: f64) -> f64 {
    mass_kg * (G + accel_m_s2 / mu) * safety
}

/// Squeeze needed to hold an item by friction alone, newtons.
pub fn friction_grip_n(mass_kg: f64, mu: f64) -> f64 {
    2.0 * mass_kg * G / mu
}

/// Static torque about a point from masses at horizontal distances, N·m.
pub fn static_torque_nm(mass_at_kg_m: &[(f64, f64)]) -> f64 {
    mass_at_kg_m.iter().map(|(m, r)| m * G * r).sum()
}

/// Droop at the tip of a tube held at one end, metres: a load at the tip, a
/// moment at the tip and the tube's own weight.
pub fn tube_droop_m(
    ei_n_m2: f64,
    length_m: f64,
    tip_load_n: f64,
    tip_moment_nm: f64,
    weight_n_per_m: f64,
) -> f64 {
    let l = length_m;
    (tip_load_n * l.powi(3) / 3.0 + tip_moment_nm * l * l / 2.0 + weight_n_per_m * l.powi(4) / 8.0)
        / ei_n_m2
}

/// How far the end of a tube tilts under the same loads, radians.
pub fn tube_tilt_rad(
    ei_n_m2: f64,
    length_m: f64,
    tip_load_n: f64,
    tip_moment_nm: f64,
    weight_n_per_m: f64,
) -> f64 {
    let l = length_m;
    (tip_load_n * l * l / 2.0 + tip_moment_nm * l + weight_n_per_m * l.powi(3) / 6.0) / ei_n_m2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(got: f64, want: f64, tol: f64) {
        assert!((got - want).abs() <= tol, "got {got}, want {want}");
    }

    #[test]
    fn mir250_full_load_matches_the_hand_calculation() {
        let m = 97.0 + 250.0;
        close(rolling_force_n(m, 0.0, CRR.value), 68.0, 0.5);
        close(m * DRIVE_ACCEL.value, 104.0, 0.5);
        close(grade_force_n(m, 5.0), 170.0, 0.5);
        close(traction_force_n(m, 5.0, 0.3, CRR.value), 342.0, 1.0);
        let cruise = electrical_power_w(rolling_force_n(m, 0.0, CRR.value), 2.0, 0.75);
        close(cruise, 182.0, 1.0);
    }

    #[test]
    fn protective_field_matches_the_maker_table() {
        for (v, field) in [
            (0.3, 0.374),
            (0.8, 0.813),
            (1.2, 1.325),
            (1.7, 2.150),
            (2.1, 2.962),
        ] {
            close(protective_field_m(v), field, 0.016);
            close(speed_for_field_m_s(protective_field_m(v)), v, 1e-9);
        }
        assert_eq!(speed_for_field_m_s(0.1), 0.0);
    }

    #[test]
    fn grip_forces_match_the_maker_formulas() {
        close(vacuum_lift_n(12.2, 5.0, 2.0), 362.0, 1.0);
        close(vacuum_sideways_n(12.2, 5.0, 0.5, 2.0), 484.0, 1.0);
        close(friction_grip_n(20.7, 0.2), 2030.0, 2.0);
    }

    #[test]
    fn payload_torque_matches_the_worked_example() {
        close(static_torque_nm(&[(12.4 + 4.0, 1.5)]), 241.0, 0.5);
    }

    #[test]
    fn droop_agrees_with_numerical_integration_of_the_bending_curve() {
        let (ei, l, p, m, w) = (2.0e5, 0.8, 160.0, 120.0, 50.0);
        let steps = 20_000;
        let h = l / f64::from(steps);
        let (mut tilt, mut droop) = (0.0, 0.0);
        for i in 0..steps {
            let left = l - (f64::from(i) + 0.5) * h;
            tilt += (p * left + m + w * left * left / 2.0) / ei * h;
            droop += tilt * h;
        }
        close(tube_droop_m(ei, l, p, m, w), droop, droop * 1e-3);
        close(tube_tilt_rad(ei, l, p, m, w), tilt, tilt * 1e-3);
    }

    #[test]
    fn half_the_weight_on_the_drive_wheels_is_enough_to_climb_five_percent() {
        let need = traction_force_n(347.0, 5.0, 0.3, CRR.value);
        assert!(adhesion_limit_n(347.0 / 2.0, 5.0, MU_DRY.value) > need);
        // On a wet floor (grip 0.15) the same robot slips.
        assert!(adhesion_limit_n(347.0 / 2.0, 5.0, 0.15) < need);
    }
}
