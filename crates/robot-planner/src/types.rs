//! Inputs and outputs of the robot planner.

use site_scan::types::Provenance;

/// One robot from the catalogue. `None` means the maker's figure was not
/// found. A missing figure is never treated as a pass.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct RobotSpec {
    pub id: String,
    pub maker: String,
    pub model: String,
    pub class: String,
    pub availability: Option<String>,
    pub payload_kg: Option<f64>,
    pub reach_mm: Option<f64>,
    pub repeatability_mm: Option<f64>,
    pub robot_mass_kg: Option<f64>,
    pub footprint_l_mm: Option<f64>,
    pub footprint_w_mm: Option<f64>,
    pub height_mm: Option<f64>,
    pub corridor_default_mm: Option<f64>,
    pub corridor_reduced_mm: Option<f64>,
    pub door_default_mm: Option<f64>,
    pub door_reduced_mm: Option<f64>,
    pub max_speed_m_s: Option<f64>,
    pub battery_wh: Option<f64>,
    pub runtime_h: Option<f64>,
    pub charge_time_h: Option<f64>,
    pub charge_power_w: Option<f64>,
    pub power_avg_w: Option<f64>,
    pub power_peak_w: Option<f64>,
    pub max_slope_pct: Option<f64>,
    pub ip_rating: Option<String>,
    /// Names of the fields we computed instead of reading from the maker.
    pub derived_fields: Vec<String>,
    /// First source URL, for the "where does this come from" link.
    pub source_url: Option<String>,
}

/// Box-shaped thing to be handled.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Load {
    pub mass_kg: f64,
    /// Length, width, height in metres.
    pub size_m: [f64; 3],
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "kind"))]
pub enum JobKind {
    /// Carry a load between two stations.
    Move {
        from: String,
        to: String,
        load: Load,
        trips_per_h: f64,
    },
    /// Stack items from a pick point onto a pallet.
    Palletise {
        pick_station: String,
        pallet_station: String,
        item: Load,
        items_per_min: f64,
        /// Length and width of the pallet, metres.
        pallet_m: [f64; 2],
        /// Top of the finished stack above the floor.
        stack_height_m: f64,
    },
    /// Load and unload a machine.
    Tend {
        station: String,
        item: Load,
        cycles_per_h: f64,
    },
    Inspect {
        station: String,
        checks_per_h: f64,
    },
    CleanFloor {
        area_m2: f64,
        times_per_day: f64,
    },
    /// Work we do not hand to a robot, with the reason.
    HumanOnly {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Job {
    pub id: String,
    pub label: String,
    pub kind: JobKind,
    /// Minutes of people's time this takes per shift today.
    pub labour_min_per_shift: f64,
}

/// What the plan is for. Anything the owner did not state is an assumption
/// and must be listed in [`Proposal::assumptions`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SiteBrief {
    pub site: String,
    pub shift_h: f64,
    pub shifts_per_day: f64,
    /// People walk in the same aisles as the robots.
    pub people_share_aisles: bool,
    /// Steepest floor slope a robot must cross, percent.
    pub floor_slope_pct: f64,
    /// Wi-Fi access points as (x, y, z) in metres.
    pub access_points: Vec<[f64; 3]>,
    pub jobs: Vec<Job>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Verdict {
    Pass,
    Fail,
    /// The maker's figure is missing: ask before buying.
    Unknown,
}

/// One pass/fail reason, with the numbers that decided it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Check {
    pub name: String,
    pub verdict: Verdict,
    pub need: f64,
    pub have: Option<f64>,
    pub unit: String,
    /// Plain words for the owner.
    pub why: String,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Candidate {
    pub robot_id: String,
    pub name: String,
    pub checks: Vec<Check>,
    /// Worst of the checks.
    pub verdict: Verdict,
    /// Units needed to keep up with the job, when it can do the job at all.
    pub units: Option<u32>,
}

/// A path over the confirmed floor.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Route {
    pub from: String,
    pub to: String,
    pub points: Vec<[f64; 2]>,
    pub length_m: f64,
    /// Narrowest free width along the way.
    pub min_width_m: f64,
    /// Gap id where it is narrowest, when it runs through a named gap.
    pub narrowest_gap: Option<String>,
    /// Weakest predicted Wi-Fi signal along the way, dBm, with one sigma.
    pub min_rssi_dbm: Option<[f64; 2]>,
}

/// Forces, power and energy for a robot doing a job. All computed.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Effort {
    /// Force to grip or lift the item, newtons.
    pub grip_force_n: Option<f64>,
    /// Force at the wheels while speeding up on the steepest slope.
    pub traction_force_n: Option<f64>,
    /// Highest static torque at the worst joint.
    pub peak_joint_torque_nm: Option<f64>,
    pub peak_power_w: f64,
    pub average_power_w: f64,
    pub energy_per_shift_wh: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChargerSite {
    pub id: String,
    /// Marker position, against a wall.
    pub position: [f64; 2],
    /// Direction the robot faces when docked, radians.
    pub yaw: f64,
    pub serves: Vec<String>,
    /// Extra distance per charge visit.
    pub detour_m: f64,
    pub why: Vec<String>,
}

/// A mobile robot of the proposal that has no charger, and the reason.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoCharger {
    pub robot_id: String,
    /// One plain sentence without a full stop.
    pub why: String,
}

/// A link of the made-to-measure robot, as a box or cylinder.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "shape"))]
pub enum Shape {
    Box {
        size: [f64; 3],
    },
    /// Along the local z axis.
    Cylinder {
        radius: f64,
        length: f64,
    },
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Visual {
    pub shape: Shape,
    /// Centre of the shape in the link frame.
    pub at: [f64; 3],
    /// Turn of the shape in the link frame: roll, pitch, yaw in radians.
    #[cfg_attr(feature = "serde", serde(default))]
    pub rpy: [f64; 3],
    /// `"frame" | "drive" | "arm" | "gripper" | "sensor" | "battery"`.
    pub role: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum JointKind {
    Fixed,
    Prismatic,
    Revolute,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Joint {
    pub name: String,
    pub parent: String,
    pub child: String,
    pub kind: JointKind,
    pub axis: [f64; 3],
    /// Child frame in the parent frame at joint value 0.
    pub origin: [f64; 3],
    pub lower: f64,
    pub upper: f64,
    /// N for prismatic, N·m for revolute. What the motor must deliver.
    pub effort: f64,
    /// m/s or rad/s.
    pub velocity: f64,
    /// Acceleration the motors were sized for, m/s² or rad/s².
    #[cfg_attr(feature = "serde", serde(default))]
    pub accel: f64,
    /// Continuous motor power to buy, watts.
    pub motor_w: f64,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Link {
    pub name: String,
    pub mass_kg: f64,
    pub com: [f64; 3],
    /// Principal moments about the centre of mass, kg·m².
    pub inertia: [f64; 3],
    pub visuals: Vec<Visual>,
}

/// A concept for a robot sized to this factory. It is a starting point for a
/// mechanical engineer, not a manufacturing drawing.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RobotConcept {
    pub id: String,
    pub name: String,
    pub job_id: String,
    pub links: Vec<Link>,
    pub joints: Vec<Joint>,
    /// Wheels and battery exist only on a mobile base.
    pub mobile: bool,
    /// Where a fixed robot stands: x, y and yaw in the world.
    #[cfg_attr(feature = "serde", serde(default))]
    pub base: Option<[f64; 3]>,
    pub total_mass_kg: f64,
    pub payload_kg: f64,
    pub reach_m: f64,
    /// Lowest and highest gripper height above the floor.
    pub height_range_m: [f64; 2],
    /// Length, width, height folded up.
    pub envelope_m: [f64; 3],
    pub battery_wh: Option<f64>,
    /// Tipping moment held divided by tipping moment applied. Must be ≥ 1.5.
    pub tip_over_factor: f64,
    pub effort: Effort,
    /// The formulas and numbers behind each choice, in plain words.
    pub reasons: Vec<String>,
}

/// What is suggested for one job.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Assignment {
    pub job_id: String,
    pub candidates: Vec<Candidate>,
    /// Best passing product, if any passed.
    pub chosen: Option<String>,
    /// Where the chosen product stands when it is an arm: x, y and yaw. A
    /// made-to-measure arm has its own place in [`RobotConcept::base`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub base: Option<[f64; 3]>,
    pub units: u32,
    /// How many of the made-to-measure robot the job takes.
    #[cfg_attr(feature = "serde", serde(default))]
    pub concept_units: Option<u32>,
    /// Way of the made-to-measure cart, which is narrower than a bought robot and
    /// can stop elsewhere. `None` for arms.
    #[cfg_attr(feature = "serde", serde(default))]
    pub concept_route: Option<Route>,
    pub route: Option<Route>,
    pub effort: Option<Effort>,
    /// Offered when nothing on the market fits, or as an alternative.
    pub concept: Option<RobotConcept>,
    /// Share of this job a robot can take over, 0 to 1.
    pub automatable: f64,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Assumption {
    pub name: String,
    pub value: String,
    /// Source URL, or `"assumption"`.
    pub source: String,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct HumanTask {
    pub label: String,
    pub reason: String,
    pub labour_min_per_shift: f64,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Proposal {
    pub site: String,
    pub provenance: Provenance,
    pub assignments: Vec<Assignment>,
    pub chargers: Vec<ChargerSite>,
    /// Robots that a program may use and that no charger could be placed for.
    #[cfg_attr(feature = "serde", serde(default))]
    pub no_charger: Vec<NoCharger>,
    /// Share of today's handling minutes that can move to machines, 0 to 1.
    pub automated_share: f64,
    pub stays_human: Vec<HumanTask>,
    /// Electrical load to plan for.
    pub connected_load_w: f64,
    pub assumptions: Vec<Assumption>,
    pub warnings: Vec<String>,
}
