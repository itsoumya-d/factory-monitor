//! Checks catalogue robots against a job on the confirmed floor.
//!
//! Every check carries the needed and the available figure. A figure the maker
//! does not publish makes a check `Unknown`, never `Pass`.

use site_scan::session::ConfirmedLayout;
use site_scan::types::StationKind;

use crate::cell::{ReachNeed, items_per_h, job_item, reach_need};
use crate::column_arm::gripper_mass_kg;
use crate::fleet::{delivery_cycle_s, fleet_load, units_needed};
use crate::kinematics::wrap;
use crate::lift_cart::SLOW_ZONE_SIDE_M;
use crate::physics::{
    ARM_AVAILABILITY, ARM_CYCLE_S, ASSUMED, BIG_ARM_CYCLE_S, Constant, FLEET_AVAILABILITY, LOAD_S,
    PERSON_CLEARANCE_M, SHARED_SPEED_M_S, SLOW_ZONE_M_S, SPEED_SHARE, TURN_RAD_S,
};
use crate::route::{Passage, RouteError, RouteMap, SHARP_RAD, WET_ZONE_M, dist, distance_to};
use crate::types::{Candidate, Check, Job, JobKind, Load, RobotSpec, Route, SiteBrief, Verdict};

/// How much longer than the robot a load on top may be.
pub const OVERHANG: Constant = Constant {
    name: "Load on top of a mobile robot, longest compared with the robot",
    value: 1.25,
    unit: "times",
    source: ASSUMED,
};
/// Floor a robot scrubber cleans in an hour: 0.5 m wide at 0.9 m/s, 70 % of the time.
pub const SCRUB_M2_PER_H: Constant = Constant {
    name: "Floor a robot scrubber cleans in an hour",
    value: 1100.0,
    unit: "m²",
    source: ASSUMED,
};
/// A truck cannot spin on the spot. From the turning radii of the OTTO Lifter
/// (1.4 times its length across) and the MiR1200 (1.6 times).
pub const TRUCK_TURN: Constant = Constant {
    name: "Circle a pallet truck needs to turn, compared with its length",
    value: 1.5,
    unit: "times",
    source: "https://res.cloudinary.com/wernerelectric/image/upload/f_pdf,q_auto:good/Yaskawa/OTTO-LIFTER-SPEC.pdf",
};
/// More robots than this on one job get in each other's way.
const MOST_UNITS: u32 = 8;

const ASK_MAKER: &str = " The maker does not give this figure. Ask before you buy.";

/// The confirmed floor, the owner's brief and the ways through.
#[derive(Clone, Copy)]
pub struct Site<'a> {
    pub layout: &'a ConfirmedLayout,
    pub brief: &'a SiteBrief,
    pub map: &'a RouteMap,
}

/// A checked robot, with the route it would take.
pub(crate) struct Checked {
    pub candidate: Candidate,
    pub route: Option<Route>,
    /// Share of its time one unit would be busy.
    pub busy: f64,
}

/// Checks every robot whose kind could do the job.
pub fn candidates(job: &Job, robots: &[RobotSpec], site: &Site) -> Vec<Candidate> {
    let need = reach_need(job, site.layout, site.brief, site.map, site.map);
    check_all(job, robots, need.as_ref(), site)
        .into_iter()
        .map(|c| c.candidate)
        .collect()
}

/// `need` is where an arm would stand, for the jobs that take one.
pub(crate) fn check_all(
    job: &Job,
    robots: &[RobotSpec],
    need: Option<&ReachNeed>,
    site: &Site,
) -> Vec<Checked> {
    let of_class = |classes: &'static [&'static str]| {
        robots
            .iter()
            .filter(move |r| classes.contains(&r.class.as_str()))
    };
    match &job.kind {
        JobKind::Palletise { .. } | JobKind::Tend { .. } => {
            let classes: &[&str] = if matches!(job.kind, JobKind::Tend { .. }) {
                &["cobot_arm", "scara", "mobile_manipulator", "humanoid"]
            } else {
                &["cobot_arm", "palletising_arm", "humanoid"]
            };
            of_class(classes)
                .map(|r| check_arm(job, r, need, site))
                .collect()
        }
        JobKind::Move { .. } => of_class(&[
            "amr",
            "amr_low_cost",
            "autonomous_pallet_truck",
            "autonomous_forklift",
            "humanoid",
        ])
        .map(|r| check_mobile(job, r, site))
        .collect(),
        JobKind::CleanFloor {
            area_m2,
            times_per_day,
        } => of_class(&["floor_scrubber"])
            .map(|r| check_scrubber(r, *area_m2, *times_per_day, site))
            .collect(),
        JobKind::Inspect { .. } | JobKind::HumanOnly { .. } => Vec::new(),
    }
}

fn check(
    name: &str,
    ok: Option<bool>,
    need: f64,
    have: Option<f64>,
    unit: &str,
    why: String,
) -> Check {
    Check {
        name: name.to_string(),
        verdict: match ok {
            Some(true) => Verdict::Pass,
            Some(false) => Verdict::Fail,
            None => Verdict::Unknown,
        },
        need,
        have,
        unit: unit.to_string(),
        why,
    }
}

/// Compares a need with a maker's figure that may be missing.
fn at_least(name: &str, need: f64, have: Option<f64>, unit: &str, why: String) -> Check {
    let ok = have.map(|h| h + 1e-9 >= need);
    let why = match ok {
        None => why + ASK_MAKER,
        _ => why,
    };
    check(name, ok, need, have, unit, why)
}

fn finish(robot: &RobotSpec, checks: Vec<Check>, units: Option<u32>, busy: f64) -> Checked {
    let has = |v| checks.iter().any(|c| c.verdict == v);
    let verdict = if has(Verdict::Fail) {
        Verdict::Fail
    } else if has(Verdict::Unknown) {
        Verdict::Unknown
    } else {
        Verdict::Pass
    };
    Checked {
        candidate: Candidate {
            robot_id: robot.id.clone(),
            name: format!("{} {}", robot.maker, robot.model),
            checks,
            verdict,
            units: units.filter(|_| verdict != Verdict::Fail),
        },
        route: None,
        busy,
    }
}

fn readiness(robot: &RobotSpec) -> Option<Check> {
    (robot.class == "humanoid").then(|| {
        check(
            "Ready for daily work",
            Some(false),
            1.0,
            Some(0.0),
            "",
            "Walking robots are still in trials, and the safety standard for them is a draft. We never suggest one for a real job today.".to_string(),
        )
    })
}

/// Splash rating as a number: 54 for `IP54`.
fn ip_number(robot: &RobotSpec) -> Option<f64> {
    robot
        .ip_rating
        .as_ref()?
        .trim_start_matches("IP")
        .parse()
        .ok()
}

/// Dust digit 5 and water digit 4 are the least for a splash zone.
pub(crate) fn splash_proof(robot: &RobotSpec) -> Option<bool> {
    ip_number(robot).map(|ip| ip >= 50.0 && ip % 10.0 >= 4.0)
}

fn splash_check(robot: &RobotSpec, place: &str) -> Check {
    let ok = splash_proof(robot);
    let mut why = format!(
        "{place} is within {WET_ZONE_M:.0} m of a wet machine, so IP54 or better is needed."
    );
    if ok.is_none() {
        why.push_str(ASK_MAKER);
    }
    check("Splash protection", ok, 54.0, ip_number(robot), "IP", why)
}

/// Whether a station is wet or stands in the splash zone of a wet machine.
fn in_splash_zone(layout: &ConfirmedLayout, id: &str) -> bool {
    let l = layout.layout();
    l.station(id).is_some_and(|s| {
        l.stations
            .iter()
            .filter(|w| w.kind == StationKind::WetMachine)
            .any(|w| {
                w.id == s.id
                    || s.footprint
                        .corners()
                        .iter()
                        .any(|c| distance_to(&w.footprint, *c) < WET_ZONE_M)
            })
    })
}

/// Items an arm of this class moves in an hour, stops included.
fn arm_items_per_h(class: &str) -> f64 {
    let cycle = if class == "palletising_arm" {
        BIG_ARM_CYCLE_S.value
    } else {
        ARM_CYCLE_S.value
    };
    3600.0 / cycle * ARM_AVAILABILITY.value
}

fn check_arm(job: &Job, robot: &RobotSpec, need: Option<&ReachNeed>, site: &Site) -> Checked {
    let mut checks: Vec<Check> = readiness(robot).into_iter().collect();
    let item = job_item(job).unwrap_or(Load {
        mass_kg: 0.0,
        size_m: [0.0; 3],
    });
    let gripper = gripper_mass_kg(item.mass_kg);
    checks.push(at_least(
        "Payload with gripper",
        item.mass_kg + gripper,
        robot.payload_kg,
        "kg",
        format!(
            "The item weighs {:.1} kg and its gripper about {gripper:.1} kg. The arm carries both.",
            item.mass_kg
        ),
    ));
    let reach = robot.reach_mm.map(|r| r / 1000.0);
    match need {
        Some(n) => {
            checks.push(at_least(
                "Reach",
                n.reach_m(),
                reach,
                "m",
                format!(
                    "From the best free place for its foot, the farthest item is {:.2} m out, on a pedestal of the right height.",
                    n.out_m
                ),
            ));
            checks.push(at_least(
                "Working height",
                n.height_m[1],
                reach.map(|r| n.top_for_m(r)),
                "m",
                format!(
                    "It has to work between {:.2} m and {:.2} m above the floor.",
                    n.height_m[0], n.height_m[1]
                ),
            ));
        }
        None => checks.push(check(
            "Room to stand",
            Some(false),
            0.6,
            Some(0.0),
            "m",
            "There is no free spot for the foot of an arm near both points.".to_string(),
        )),
    }
    let wet = match &job.kind {
        JobKind::Palletise {
            pick_station,
            pallet_station,
            ..
        } => [pick_station, pallet_station]
            .into_iter()
            .find(|s| in_splash_zone(site.layout, s)),
        JobKind::Tend { station, .. } => Some(station).filter(|s| in_splash_zone(site.layout, s)),
        _ => None,
    };
    if let Some(id) = wet {
        checks.push(splash_check(robot, &name_of(site.layout, id)));
    }
    let rate = items_per_h(job);
    let one = arm_items_per_h(&robot.class);
    checks.push(check(
        "Keeps up",
        Some(one >= rate),
        rate,
        Some(one),
        "items/h",
        "Only one arm can stand at one pick point, so one arm has to do it all.".to_string(),
    ));
    if robot.class == "palletising_arm" && site.brief.people_share_aisles {
        checks.push(check(
            "Fence",
            None,
            1.0,
            None,
            "",
            "This is a fast industrial arm. It needs a fence, and this plan has not drawn one. Ask a cell builder.".to_string(),
        ));
    }
    finish(robot, checks, Some(1), rate / one)
}

fn name_of(layout: &ConfirmedLayout, id: &str) -> String {
    layout
        .layout()
        .station(id)
        .map_or_else(|| id.replace('_', " "), |s| s.label.clone())
}

/// Free widths a mobile robot needs with a load on it, metres.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LaneNeed {
    /// Robot or load, whichever is wider.
    pub body_m: f64,
    /// For normal driving. With people about, this has 0.5 m free on each side.
    pub open_m: f64,
    /// In a marked slow zone at 0.3 m/s, if the maker allows one.
    pub slow_m: Option<f64>,
}

impl LaneNeed {
    /// What to ask the route map for, the comfortable lane first. `long_m` is the
    /// length of the robot with its load.
    pub fn passages(&self, long_m: f64, avoid_wet: bool) -> Vec<Passage> {
        let of = |width_m: f64| Passage {
            avoid_wet,
            ..Passage::new(width_m, self.body_m).with_length(long_m)
        };
        let mut widths = vec![self.open_m];
        if let Some(slow) = self.slow_m {
            // Room to turn on the spot is worth looking for before squeezing.
            let narrower = [2.0 * of(slow).sweep_m() + 0.05, slow];
            widths.extend(narrower.iter().filter(|w| **w >= slow && **w < self.open_m));
        }
        widths.into_iter().map(of).collect()
    }
}

/// Length of a robot from the catalogue with a load on it, metres. 0 when the
/// maker does not give it.
pub fn loaded_length_m(robot: &RobotSpec, load: &Load) -> f64 {
    let long = load.size_m[0].max(load.size_m[1]);
    robot.footprint_l_mm.map_or(0.0, |l| long.max(l / 1000.0))
}

/// Widths for a robot from the catalogue. `None` when its own width is missing.
pub fn lane_need(robot: &RobotSpec, load: &Load, people: bool) -> Option<LaneNeed> {
    let side = PERSON_CLEARANCE_M.value;
    let body_m = (robot.footprint_w_mm? / 1000.0).max(load.size_m[0].min(load.size_m[1]));
    let maker = robot.corridor_default_mm.map_or(0.0, |w| w / 1000.0);
    let open_m = if people {
        maker.max(body_m + 2.0 * side)
    } else {
        maker.max(body_m)
    };
    Some(LaneNeed {
        body_m,
        open_m,
        slow_m: robot
            .corridor_reduced_mm
            .map(|w| (w / 1000.0).max(body_m + 2.0 * SLOW_ZONE_SIDE_M.value)),
    })
}

/// Finds a route and says whether the aisles are wide enough for a robot.
fn check_aisles(
    robot: &RobotSpec,
    [from, to]: [&str; 2],
    w: &LaneNeed,
    passages: &[Passage],
    site: &Site,
) -> (Check, Option<Route>) {
    let people = if site.brief.people_share_aisles {
        format!(
            "People share the aisle, so there must be {} m free on each side.",
            PERSON_CLEARANCE_M.value
        )
    } else {
        "No people walk here.".to_string()
    };
    let mut failed = None;
    for passage in passages {
        let route = match site.map.route(from, to, passage) {
            Ok(route) => route,
            Err(e) => {
                failed = Some((passage, e));
                continue;
            }
        };
        let have = Some(route.min_width_m);
        let c = if passage.width_m >= w.open_m {
            let ok = robot.corridor_default_mm.map(|_| true);
            let mut why = format!("The way is wide enough. {people}");
            if ok.is_none() {
                why.push_str(
                    " The maker gives no aisle width for normal driving. Ask before you buy.",
                );
            }
            check("Aisle width", ok, w.open_m, have, "m", why)
        } else {
            let why = format!(
                "Only as a slow zone. The way is {:.2} m at its narrowest, less than the {:.2} m for normal driving. There the robot may do {} m/s at most, the floor must be marked, and nobody may stand in its way.",
                route.min_width_m, w.open_m, SLOW_ZONE_M_S.value
            );
            let slow = w.slow_m.unwrap_or(passage.width_m);
            check("Aisle width", Some(true), slow, have, "m", why)
        };
        return (c, Some(route));
    }
    let (mut need, mut have, mut turning) = (w.slow_m.unwrap_or(w.open_m), 0.0, false);
    if let Some((passage, RouteError::TooNarrow { need_m, have_m, .. })) = &failed {
        // Wide enough to drive through is not wide enough to turn.
        turning = (need_m - passage.width_m).abs() > 1e-9;
        (need, have) = (if turning { *need_m } else { need }, *have_m);
    }
    // Without a maker's figure for narrow aisles we cannot say no for sure,
    // as long as the robot itself would fit through.
    let ok = if w.slow_m.is_none() && have > w.body_m && !turning {
        None
    } else {
        Some(false)
    };
    let error = failed.map_or(String::new(), |(_, e)| e.to_string());
    let mut why = format!("{error} {people}");
    if ok.is_none() {
        why.push_str(" The maker gives no figure for narrow aisles. Ask before you buy.");
    }
    (check("Aisle width", ok, need, Some(have), "m", why), None)
}

fn check_mobile(job: &Job, robot: &RobotSpec, site: &Site) -> Checked {
    let JobKind::Move {
        from,
        to,
        load,
        trips_per_h,
    } = &job.kind
    else {
        return finish(robot, Vec::new(), None, 0.0);
    };
    let (layout, brief) = (site.layout, site.brief);
    let on_top = matches!(robot.class.as_str(), "amr" | "amr_low_cost");
    let mut checks: Vec<Check> = readiness(robot).into_iter().collect();
    checks.push(at_least(
        "Payload",
        load.mass_kg,
        robot.payload_kg,
        "kg",
        format!("One load weighs {:.0} kg.", load.mass_kg),
    ));
    let long = load.size_m[0].max(load.size_m[1]);
    if on_top {
        checks.push(at_least(
            "Load fits on top",
            long,
            robot.footprint_l_mm.map(|l| l / 1000.0 * OVERHANG.value),
            "m",
            "The load rides on the robot and may stick out only a little.".to_string(),
        ));
    }

    // Robots that are not splash-proof have to keep away from wet machines.
    let dry_only = splash_proof(robot) != Some(true);
    let mut route = None;
    match lane_need(robot, load, brief.people_share_aisles) {
        None => checks.push(check(
            "Aisle width",
            None,
            load.size_m[0].min(load.size_m[1]) + 2.0 * PERSON_CLEARANCE_M.value,
            None,
            "m",
            "The maker does not give the width of this robot. Ask before you buy.".to_string(),
        )),
        Some(w) => {
            let long = loaded_length_m(robot, load);
            let aisles =
                |avoid_wet| check_aisles(robot, [from, to], &w, &w.passages(long, avoid_wet), site);
            let (aisle, found) = aisles(dry_only);
            if found.is_some() {
                checks.push(aisle);
                route = found;
            } else {
                let (aisle, found) = aisles(false);
                // It gets through, but only past a wet machine.
                if dry_only && found.is_some() {
                    checks.push(splash_check(robot, "The only way"));
                }
                checks.push(aisle);
                route = found;
            }
            if let Some(r) = &route {
                checks.push(turning_check(robot, load, r, site.map));
            }
        }
    }

    // Goods that go to a door have to fit through it.
    let top = robot.height_mm.map(|h| {
        let h = h / 1000.0;
        if on_top {
            h + load.size_m[2]
        } else {
            h.max(load.size_m[2] + 0.2)
        }
    });
    let passes_under = |name: &str, have: Option<f64>, what: &str| {
        let mut why = format!("Robot and load together have to pass under {what}.");
        if top.is_none() {
            why.push_str(ASK_MAKER);
        } else if have.is_none() {
            why.push_str(" Nobody has measured that height yet. Measure it first.");
        }
        let need = top.unwrap_or(load.size_m[2]) + 0.1;
        let ok = top.and(have).map(|h| h >= need);
        check(name, ok, need, have, "m", why)
    };
    for id in [from, to] {
        let Some(door) = layout.layout().door(id) else {
            continue;
        };
        let name = id.replace('_', " ");
        // Without a door figure the narrow-aisle figure is the safe stand-in.
        let need = robot
            .door_default_mm
            .or(robot.corridor_reduced_mm)
            .map(|w| w / 1000.0);
        let have = layout.door_width_lower(id);
        let mut why = format!("The load has to go through the {name}.");
        if need.is_none() {
            why.push_str(ASK_MAKER);
        }
        checks.push(check(
            "Door width",
            need.zip(have).map(|(n, h)| h >= n),
            need.unwrap_or_else(|| load.size_m[0].min(load.size_m[1])),
            have,
            "m",
            why,
        ));
        checks.push(passes_under(
            "Door height",
            door.height_m,
            &format!("the top of the {name}"),
        ));
    }
    checks.push(passes_under(
        "Clear height",
        layout.ceiling_lower(),
        "the lowest beam or duct",
    ));
    if brief.floor_slope_pct > 0.0 {
        checks.push(at_least(
            "Slope",
            brief.floor_slope_pct,
            robot.max_slope_pct,
            "%",
            format!(
                "The floor slopes {} % at its steepest.",
                brief.floor_slope_pct
            ),
        ));
    }

    let mut busy = 0.0;
    let mut units = None;
    if let Some(r) = &route {
        let open = lane_need(robot, load, brief.people_share_aisles).map_or(0.0, |w| w.open_m);
        let cycle = robot
            .max_speed_m_s
            .map(|v| trip_s(r, v, open, brief.people_share_aisles, site.map));
        let n = cycle.map(|c| units_needed(*trips_per_h, c, FLEET_AVAILABILITY.value));
        busy = cycle.map_or(0.0, |c| {
            fleet_load(*trips_per_h, c, FLEET_AVAILABILITY.value, 1.0)
        });
        units = n;
        checks.push(check(
            "Keeps up",
            n.map(|n| n <= MOST_UNITS),
            *trips_per_h,
            cycle.map(|c| 3600.0 / c * FLEET_AVAILABILITY.value),
            "trips/h",
            match (cycle, n) {
                (Some(c), Some(n)) => format!(
                    "One round trip takes about {:.1} minutes with loading, so {n} needed.",
                    c / 60.0
                ),
                _ => "The maker does not give the speed. Ask before you buy.".to_string(),
            },
        ));
    }
    Checked {
        route,
        ..finish(robot, checks, units, busy)
    }
}

/// A robot has to turn round near both ends of its way.
fn turning_check(robot: &RobotSpec, load: &Load, route: &Route, map: &RouteMap) -> Check {
    let long = load.size_m[0].max(load.size_m[1]);
    let wide = load.size_m[0].min(load.size_m[1]);
    let need = robot
        .footprint_l_mm
        .zip(robot.footprint_w_mm)
        .map(|(l, w)| {
            let (l, w) = (l / 1000.0, w / 1000.0);
            if matches!(
                robot.class.as_str(),
                "autonomous_forklift" | "autonomous_pallet_truck"
            ) {
                TRUCK_TURN.value * l
            } else {
                l.max(long).hypot(w.max(wide))
            }
        });
    let room_near = |p: &[f64; 2]| {
        let step = 0.1;
        (-25..=25)
            .flat_map(|ix| (-25..=25).map(move |iy| (ix, iy)))
            .map(|(ix, iy)| [p[0] + step * f64::from(ix), p[1] + step * f64::from(iy)])
            .filter(|q| dist(*p, *q) <= 2.5)
            .map(|q| map.width_at(q))
            .fold(0.0, f64::max)
    };
    let have = route
        .points
        .first()
        .into_iter()
        .chain(route.points.last())
        .map(room_near)
        .fold(f64::INFINITY, f64::min);
    check(
        "Room to turn",
        need.map(|n| have >= n),
        need.unwrap_or(long),
        Some(have),
        "m",
        "It needs a free circle near each end to turn round with its load.".to_string(),
    )
}

/// Seconds for one delivery and the way back: creeping through narrow stretches
/// and up to the stations, and turning on the spot where the way bends.
pub(crate) fn trip_s(
    route: &Route,
    top_speed_m_s: f64,
    open_width_m: f64,
    people: bool,
    map: &RouteMap,
) -> f64 {
    let top = if people {
        top_speed_m_s.min(SHARED_SPEED_M_S.value)
    } else {
        top_speed_m_s
    };
    let average = SPEED_SHARE.value * top;
    let slow_m = slow_length_m(route, open_width_m, map);
    delivery_cycle_s(route.length_m, average, LOAD_S.value, LOAD_S.value)
        + (2.0 * slow_m + 4.0 * dock_m(route))
            * (1.0 / SLOW_ZONE_M_S.value - 1.0 / average).max(0.0)
        + turning_rad(route) / TURN_RAD_S.value
}

/// Mean length of the last straight bit up to a station. It is driven four times
/// in a round trip, in and out at both ends.
fn dock_m(route: &Route) -> f64 {
    match route.points.as_slice() {
        [a, b, .., c, d] => (dist(*a, *b) + dist(*c, *d)) / 2.0,
        _ => 0.0,
    }
}

/// How far the robot turns on the spot in a round trip, radians. It comes to a
/// station nose first and leaves it backwards, which makes half a turn at each.
fn turning_rad(route: &Route) -> f64 {
    let heading = |p: [f64; 2], q: [f64; 2]| (q[1] - p[1]).atan2(q[0] - p[0]);
    let lane = &route.points[1..route.points.len().max(2) - 1];
    let bends = lane
        .windows(3)
        .map(|w| wrap(heading(w[1], w[2]) - heading(w[0], w[1])).abs())
        .filter(|turn| *turn > SHARP_RAD);
    2.0 * std::f64::consts::PI + 2.0 * bends.sum::<f64>()
}

/// Length of the lane that is narrower than a robot needs for normal driving.
/// The docking legs at both ends are counted by [`dock_m`].
fn slow_length_m(route: &Route, open_width_m: f64, map: &RouteMap) -> f64 {
    let lane = route
        .points
        .get(1..route.points.len().saturating_sub(1))
        .unwrap_or_default();
    lane.windows(2)
        .map(|w| {
            let len = dist(w[0], w[1]);
            let n = (len / 0.05).ceil().max(1.0) as usize;
            let narrow = (0..n)
                .filter(|i| {
                    let t = (*i as f64 + 0.5) / n as f64;
                    map.width_at(crate::route::lerp(w[0], w[1], t)) < open_width_m
                })
                .count();
            len * narrow as f64 / n as f64
        })
        .sum()
}

fn check_scrubber(robot: &RobotSpec, area_m2: f64, times_per_day: f64, site: &Site) -> Checked {
    let brief = site.brief;
    let hours = area_m2 * times_per_day / brief.shifts_per_day.max(1.0) / SCRUB_M2_PER_H.value;
    let mut checks = vec![at_least(
        "Running time",
        hours,
        robot.runtime_h,
        "h per shift",
        format!("Cleaning {area_m2:.0} m² takes about {hours:.1} h of each shift."),
    )];
    if brief.floor_slope_pct > 0.0 {
        checks.push(at_least(
            "Slope",
            brief.floor_slope_pct,
            robot.max_slope_pct,
            "%",
            format!(
                "The floor slopes {} % at its steepest.",
                brief.floor_slope_pct
            ),
        ));
    }
    if site
        .layout
        .layout()
        .stations
        .iter()
        .any(|s| s.kind == StationKind::WetMachine)
    {
        checks.push(splash_check(robot, "Part of the floor"));
    }
    finish(robot, checks, Some(1), hours / brief.shift_h)
}
