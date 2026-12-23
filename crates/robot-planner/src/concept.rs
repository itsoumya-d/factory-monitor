//! What the made-to-measure robots share: why one cannot be drawn, tubes,
//! motors and how parts add up to a link.
//!
//! Two shapes only: a column with a level two-link arm for stacking and
//! tending ([`crate::column_arm`]), and a low cart for carrying
//! ([`crate::lift_cart`]). Each is a starting point for a mechanical engineer.
//! Nothing here has been built or tested.

use std::fmt;

use crate::physics::{ASSUMED, Constant};
use crate::types::{Link, Shape, Visual};

pub(crate) const fn assumed(name: &'static str, value: f64, unit: &'static str) -> Constant {
    Constant {
        name,
        value,
        unit,
        source: ASSUMED,
    }
}

pub(crate) const STEEL_KG_M3: Constant = assumed("Weight of steel", 7850.0, "kg/m³");
pub(crate) const MODULE_BASE_KG: Constant =
    assumed("Joint motor unit, fixed part of its weight", 2.0, "kg");
pub(crate) const MODULE_KG_PER_NM: Constant = assumed(
    "Joint motor unit, extra weight per N·m it gives",
    0.02,
    "kg",
);

/// A turn limit this large means the joint turns for ever, like a wheel.
pub(crate) const ENDLESS_RAD: f64 = 1.0e6;

/// Why a made-to-measure robot could not be drawn, with the numbers.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ConceptError {
    /// Something does not fit between the machines.
    NoRoom {
        what: String,
        need_m: f64,
        have_m: f64,
    },
    TooTall {
        need_m: f64,
        have_m: f64,
    },
    /// The points to serve are further apart than one arm can reach.
    TooFar {
        need_m: f64,
        have_m: f64,
    },
    TooSlow {
        need_s: f64,
        best_s: f64,
    },
    /// No standard tube is stiff enough.
    TooHeavy {
        droop_mm: f64,
        limit_mm: f64,
    },
    /// It would fall over or slide.
    Unstable {
        what: String,
        need: f64,
        have: f64,
    },
    /// A joint would have to turn further than the column allows.
    CannotTurn,
    /// The scan saw no roof, so nobody knows how tall a robot may be.
    NoCeiling,
    NoRoute(String),
    UnknownStation(String),
    /// This kind of work gets no made-to-measure robot.
    NotOffered,
}

impl fmt::Display for ConceptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRoom {
                what,
                need_m,
                have_m,
            } => write!(
                f,
                "There is no room for {what}. It needs {need_m:.2} m and there is {have_m:.2} m."
            ),
            Self::TooTall { need_m, have_m } => write!(
                f,
                "The column would be {need_m:.2} m tall and the lowest clear height is {have_m:.2} m."
            ),
            Self::TooFar { need_m, have_m } => write!(
                f,
                "The points are too far apart for one arm. It would have to reach {need_m:.2} m, and {have_m:.2} m is the most we draw."
            ),
            Self::TooSlow { need_s, best_s } => write!(
                f,
                "One arm is too slow. Each item may take {need_s:.1} s and the arm needs {best_s:.1} s, counting one move after the other."
            ),
            Self::TooHeavy { droop_mm, limit_mm } => write!(
                f,
                "The item is too heavy at this reach. The stiffest standard tube still sags {droop_mm:.1} mm, and {limit_mm:.1} mm is the limit."
            ),
            Self::Unstable { what, need, have } => {
                write!(f, "{what} It needs {need:.2} and has {have:.2}.")
            }
            Self::CannotTurn => write!(
                f,
                "From this spot the arm would have to swing into its own column to reach every point."
            ),
            Self::NoCeiling => write!(
                f,
                "The scan did not see the roof. Measure the lowest clear height first."
            ),
            Self::NoRoute(why) => write!(f, "{why}"),
            Self::UnknownStation(id) => {
                write!(f, "There is no confirmed station called {id}.")
            }
            Self::NotOffered => write!(f, "We do not draw a robot for this kind of work."),
        }
    }
}

impl std::error::Error for ConceptError {}

/// Square tube, outer side and wall in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Tube {
    pub(crate) side: f64,
    pub(crate) wall: f64,
}

pub(crate) const fn tube(side_mm: u32, wall_mm: u32) -> Tube {
    Tube {
        side: side_mm as f64 / 1000.0,
        wall: wall_mm as f64 / 1000.0,
    }
}

/// Common servo motor sizes, watts.
pub(crate) const MOTOR_W: [f64; 13] = [
    50.0, 100.0, 200.0, 400.0, 750.0, 1000.0, 1500.0, 2000.0, 3000.0, 4400.0, 5500.0, 7500.0,
    11000.0,
];

impl Tube {
    pub(crate) fn inner(self) -> f64 {
        self.side - 2.0 * self.wall
    }
    pub(crate) fn area_m2(self) -> f64 {
        self.side.powi(2) - self.inner().powi(2)
    }
    pub(crate) fn second_moment_m4(self) -> f64 {
        (self.side.powi(4) - self.inner().powi(4)) / 12.0
    }
    pub(crate) fn label(self) -> String {
        format!(
            "{:.0} x {:.0} x {:.0} mm",
            self.side * 1e3,
            self.side * 1e3,
            self.wall * 1e3
        )
    }
}

pub(crate) fn motor_size_w(needed_w: f64) -> f64 {
    MOTOR_W
        .into_iter()
        .find(|m| *m >= needed_w)
        .unwrap_or(needed_w)
}

pub(crate) fn module_mass_kg(torque_nm: f64) -> f64 {
    MODULE_BASE_KG.value + MODULE_KG_PER_NM.value * torque_nm
}

/// A solid part of a link: mass, centre and own moments of inertia.
#[derive(Clone, Copy)]
pub(crate) struct Part {
    pub(crate) kg: f64,
    pub(crate) at: [f64; 3],
    pub(crate) inertia: [f64; 3],
}

impl Part {
    pub(crate) fn block(kg: f64, at: [f64; 3], size: [f64; 3]) -> Self {
        let [a, b, c] = size.map(|s| s * s / 12.0);
        Self {
            kg,
            at,
            inertia: [kg * (b + c), kg * (a + c), kg * (a + b)],
        }
    }

    /// Square tube along `x` (axis 0) or `z` (axis 2).
    pub(crate) fn tube(kg: f64, at: [f64; 3], t: Tube, length: f64, axis: usize) -> Self {
        let round = (t.side.powi(2) + t.inner().powi(2)) / 12.0;
        let across = kg * (length * length / 12.0 + round);
        let mut inertia = [across; 3];
        inertia[axis] = kg * 2.0 * round;
        Self { kg, at, inertia }
    }
}

pub(crate) fn link(name: &str, parts: &[Part], visuals: Vec<Visual>) -> Link {
    let mass: f64 = parts.iter().map(|p| p.kg).sum();
    let com = [0, 1, 2].map(|i| parts.iter().map(|p| p.kg * p.at[i]).sum::<f64>() / mass);
    let inertia = [0, 1, 2].map(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        parts
            .iter()
            .map(|p| {
                p.inertia[i] + p.kg * ((p.at[j] - com[j]).powi(2) + (p.at[k] - com[k]).powi(2))
            })
            .sum()
    });
    Link {
        name: name.to_string(),
        mass_kg: mass,
        com,
        inertia,
        visuals,
    }
}

pub(crate) fn boxed(size: [f64; 3], at: [f64; 3], role: &str) -> Visual {
    Visual {
        shape: Shape::Box { size },
        at,
        rpy: [0.0; 3],
        role: role.to_string(),
    }
}

pub(crate) fn drum(radius: f64, length: f64, at: [f64; 3], roll: f64, role: &str) -> Visual {
    Visual {
        shape: Shape::Cylinder { radius, length },
        at,
        rpy: [roll, 0.0, 0.0],
        role: role.to_string(),
    }
}
