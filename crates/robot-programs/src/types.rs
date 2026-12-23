//! The small robot language that Claude (or a person) writes, and what the
//! simulator says about it.
//!
//! Claude never writes raw motor commands. It writes a [`Plan`] made of known
//! steps that name confirmed stations; Rust checks it, simulates it, and only
//! then turns it into VDA 5050, a Nav2 behaviour tree or URScript.

/// A program for one robot or one fleet of identical robots.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Plan {
    pub id: String,
    /// Job this carries out.
    pub job_id: String,
    /// Catalogue id, or the id of a robot concept.
    pub robot_id: String,
    pub units: u32,
    /// Repeated until the shift ends.
    pub steps: Vec<Step>,
    /// Go and charge when the battery falls to this, 0 to 1. Mobile only.
    #[cfg_attr(feature = "serde", serde(default))]
    pub charge_below: Option<f64>,
    /// Leave the charger at this level, 0 to 1.
    #[cfg_attr(feature = "serde", serde(default))]
    pub charge_until: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "snake_case", tag = "do", deny_unknown_fields)
)]
pub enum Step {
    /// Drive to a station. `max_speed_m_s` may only lower the safe limit.
    GoTo {
        station: String,
        #[cfg_attr(feature = "serde", serde(default))]
        max_speed_m_s: Option<f64>,
    },
    /// Take a load on board at the current station.
    Load {
        seconds: f64,
    },
    /// Put the load down at the current station.
    Unload {
        seconds: f64,
    },
    /// Arm: take the next item at a station.
    Pick {
        station: String,
        height_m: f64,
    },
    /// Arm: put the item in the next free slot of the pallet pattern.
    PlaceOnPallet {
        station: String,
    },
    /// Arm: put the item down at a station.
    PlaceAt {
        station: String,
        height_m: f64,
    },
    /// Wait for a signal such as `"case_ready"` or `"pallet_full"`.
    WaitFor {
        signal: String,
        timeout_s: f64,
    },
    Wait {
        seconds: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Severity {
    Warning,
    Error,
}

/// Something wrong with a program, worded so that Claude can fix it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Finding {
    pub severity: Severity,
    /// Zero-based step the finding is about, if it is about one.
    pub step: Option<usize>,
    /// Stable code such as `gap_too_narrow`.
    pub code: String,
    pub message: String,
}

/// How one robot spent a simulated shift. Shares are 0 to 1 of the whole time.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RobotReport {
    /// Name with a number, as in the findings.
    pub name: String,
    pub robot_id: String,
    pub job_ids: Vec<String>,
    /// Driving, loading and standing for people. The same as in `utilisation`.
    pub busy: f64,
    /// Standing because another robot was in the way.
    pub blocked: f64,
    /// Standing because of people. Part of `busy`.
    pub held_by_people: f64,
    pub charging: f64,
    /// Nothing to do yet.
    pub waiting: f64,
    /// Lowest charge of its battery, 0 to 1. `None` for a fixed arm, or when the
    /// maker gives no battery size.
    pub lowest_battery: Option<f64>,
    /// Hours a full battery would last at this pace, worn as in the options.
    pub battery_lasts_h: Option<f64>,
    pub charge_visits: u32,
}

/// Position of every moving thing at one instant, for the viewer.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TrackFrame {
    pub t_s: f64,
    /// Per mobile robot: x, y, yaw, battery 0..1, load on board 0/1,
    /// state code (see `sim::RobotState`).
    pub mobiles: Vec<[f64; 6]>,
    /// Per arm: joint values in the order of the concept's moving joints,
    /// then 1 when holding an item.
    pub arms: Vec<Vec<f64>>,
    /// Per walking person: x, y.
    pub people: Vec<[f64; 2]>,
    /// Items on each pallet.
    pub pallets: Vec<u32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SimReport {
    pub simulated_s: f64,
    /// Always `true`: this never ran on a real robot.
    pub simulated: bool,
    /// Robot touched a machine, a wall, another robot or a person.
    pub collisions: u32,
    /// Times a robot stopped for somebody in its way.
    pub protective_stops: u32,
    /// Closest that anybody came to a robot while it moved, metres from body to
    /// body.
    pub closest_person_m: Option<f64>,
    /// The same for robots that stood still. People squeeze past those.
    #[cfg_attr(feature = "serde", serde(default))]
    pub closest_person_standing_m: Option<f64>,
    pub trips_done: u32,
    pub items_produced: u32,
    pub items_stacked: u32,
    pub pallets_finished: u32,
    /// Most items waiting at any time.
    pub worst_backlog: u32,
    pub lowest_battery: Option<f64>,
    pub charge_visits: u32,
    /// Busy share of each robot, 0 to 1, in the order of `robots`.
    pub utilisation: Vec<f64>,
    /// The same with names, and what else each robot did. Mobile robots first.
    #[cfg_attr(feature = "serde", serde(default))]
    pub robots: Vec<RobotReport>,
    pub kept_up: bool,
    pub findings: Vec<Finding>,
}
