//! Puts a whole proposal together.

use site_scan::session::ConfirmedLayout;

use crate::automation::{SHARE_CONSTANTS, automatable_share, stays_human, total_share};
use crate::cell::{
    PALLET_HEIGHT_M, ReachNeed, USUAL_WORK_HEIGHT_M, arm_for, foot, job_item, reach_need,
};
use crate::chargers::{CHARGER_CONSTANTS, ChargeNeed, can_use, plan_chargers};
use crate::column_arm::{COLUMN_ARM_CONSTANTS, gripper_mass_kg};
use crate::concept::ConceptError;
use crate::coverage::{NEEDED_DBM, WIFI_CONSTANTS, is_strong_enough, weakest_rssi_dbm};
use crate::fit::{
    Checked, OVERHANG, SCRUB_M2_PER_H, Site, TRUCK_TURN, check_all, lane_need, loaded_length_m,
    splash_proof, trip_s,
};
use crate::fleet::{
    STARTS_PER_TRIP, average_drive_w, chargers_needed, fleet_load, units_among_others, units_needed,
};
use crate::lift_cart::{
    BY_HAND_KG, CART_CONSTANTS, CART_NAME, CartTask, cart_lane_need, cart_length_m,
    concept_lane_need, lift_cart, stand_height_m, top_speed_m_s,
};
use crate::physics::{
    ARM_CONSTANTS, ASSUMED, CELL_COST, CHARGER_USE, CRR, Constant, DRIVE_ACCEL, DRIVE_EFFICIENCY,
    FLEET_AVAILABILITY, MOBILE_AUX_W, MOBILE_CONSTANTS, MU_VACUUM_DRY, SHARED_SPEED_M_S,
    SLOW_ZONE_M_S, VACUUM_SAFETY, static_torque_nm, traction_force_n, vacuum_lift_n,
    vacuum_sideways_n,
};
use crate::route::{Passage, RouteMap};
use crate::types::{
    Assignment, Assumption, ChargerSite, Effort, Job, JobKind, Load, NoCharger, Proposal,
    RobotConcept, RobotSpec, Route, SiteBrief, Verdict,
};

/// Charger power used when the maker gives none.
const USUAL_CHARGER_W: Constant = Constant {
    name: "Charger power when the maker gives none",
    value: 1500.0,
    unit: "W",
    source: ASSUMED,
};
/// Power of an arm when the maker gives none.
const USUAL_ARM_W: Constant = Constant {
    name: "Average power of an arm when the maker gives none",
    value: 500.0,
    unit: "W",
    source: ASSUMED,
};
/// Acceleration used for the suction of a bought arm.
const ARM_SWING_ACCEL: Constant = Constant {
    name: "Hardest swing of a bought arm with an item",
    value: 5.0,
    unit: "m/s²",
    source: ASSUMED,
};
/// Above this many robots one more charger stands by.
const SPARE_CHARGER_ABOVE: u32 = 3;
/// Below this share of busy time a robot is hard to justify.
const IDLE_BELOW: f64 = 0.25;
/// Above this share a single robot has no slack for a bad day.
const BUSY_ABOVE: f64 = 0.85;

/// Works out robots, chargers and what stays with people for a confirmed site.
///
/// It takes only a [`ConfirmedLayout`], so nothing can be planned on sizes that
/// nobody has checked.
pub fn propose(layout: &ConfirmedLayout, brief: &SiteBrief, robots: &[RobotSpec]) -> Proposal {
    let mut warnings = Vec::new();
    if brief.shift_h <= 0.0 {
        warnings.push("The shift length is missing, so energy figures are zero.".to_string());
    }

    // Arms first: once their feet are on the floor, the lanes go round them.
    let mut map = RouteMap::new(layout);
    let mut arms: Vec<Option<ArmPlan>> = Vec::new();
    for job in &brief.jobs {
        let is_arm_job = matches!(job.kind, JobKind::Palletise { .. } | JobKind::Tend { .. })
            && impossible_figure(job).is_none();
        arms.push(is_arm_job.then(|| {
            let floor = map.clone();
            let concept = arm_for(job, layout, &floor, brief);
            if let Some(base) = concept.as_ref().ok().and_then(|a| a.base) {
                map = map.with_obstacle(&foot(base));
            }
            // A bought arm may use the same floor: only one of the two is built.
            let need = reach_need(job, layout, brief, &floor, &map);
            if let Some(n) = &need {
                map = map.with_obstacle(&foot(n.base));
            }
            ArmPlan { concept, need }
        }));
    }
    let mut plans: Vec<Plan> = Vec::new();
    let mut lanes = map.clone();
    for (job, arm) in brief.jobs.iter().zip(arms) {
        let site = Site {
            layout,
            brief,
            map: &lanes,
        };
        let plan = assign(job, arm, robots, &site, &mut warnings);
        if let Some((route, fleet)) = plan.assignment.route.as_ref().zip(plan.fleet.as_ref()) {
            lanes = lanes.with_traffic_of(route, &fleet.passages);
        }
        plans.push(plan);
    }

    for p in &mut plans {
        let a = &mut p.assignment;
        for r in a.route.iter_mut().chain(&mut a.concept_route) {
            r.min_rssi_dbm = weakest_rssi_dbm(layout, &brief.access_points, &r.points);
        }
    }
    warn_about_wifi(&plans, brief, &mut warnings);
    suggest_one_cart(&brief.jobs, &mut plans);

    let bought = fleets(plans.iter().filter_map(|p| p.fleet.as_ref()));
    warn_about_sharing(&bought, &mut warnings);
    let instead = fleets(plans.iter().filter_map(|p| p.instead.as_ref()));
    let mut power = Power::default();
    for f in &bought {
        power.add(f, &bought, layout, &map, &mut warnings);
    }
    for f in &instead {
        power.add_instead(f, &instead, layout, &map);
    }
    let Power {
        chargers,
        no_charger,
        mut connected_load_w,
        ..
    } = power;
    let day_h = brief.shift_h * brief.shifts_per_day;
    if day_h > brief.shift_h {
        for p in &mut plans {
            last_the_day(p, &no_charger, day_h);
        }
    }
    connected_load_w += plans
        .iter()
        .filter(|p| p.fleet.is_none())
        .filter_map(|p| {
            Some(p.assignment.effort.as_ref()?.peak_power_w * f64::from(p.assignment.units))
        })
        .sum::<f64>();

    let assignments: Vec<Assignment> = plans.into_iter().map(|p| p.assignment).collect();
    let automated_share = total_share(&brief.jobs, &assignments);
    warn_about_concepts(&brief.jobs, &assignments, &mut warnings);
    Proposal {
        site: brief.site.clone(),
        provenance: layout.layout().provenance.clone(),
        stays_human: stays_human(&brief.jobs, &assignments),
        assumptions: assumptions(brief, &assignments, robots),
        assignments,
        chargers,
        no_charger,
        automated_share,
        connected_load_w,
        warnings,
    }
}

/// The made-to-measure arm for a job, and where a bought one would stand.
struct ArmPlan {
    concept: Result<RobotConcept, ConceptError>,
    need: Option<ReachNeed>,
}

/// A job's assignment and, for mobile robots, what the fleet needs to know.
struct Plan {
    assignment: Assignment,
    fleet: Option<Fleet>,
    /// Made-to-measure carts that could do the job instead of the chosen product.
    instead: Option<Fleet>,
    /// What the made-to-measure cart was sized for.
    cart_task: Option<CartTask>,
}

#[derive(Clone)]
struct Fleet {
    /// Several made-to-measure carts of one size count as one kind of robot.
    robot_ids: Vec<String>,
    name: String,
    /// Robots needed when the same robots do all jobs in the list.
    units: u32,
    /// Robots that charge here. Carts are built for one job each.
    built: u32,
    /// Work to do, in robots.
    load: f64,
    average_w: f64,
    charger_w: f64,
    robot_m: [f64; 2],
    /// What it needs of a lane with its load on, the comfortable width first.
    passages: Vec<Passage>,
    lanes: Vec<Vec<[f64; 2]>>,
    jobs: Vec<String>,
}

fn assign(
    job: &Job,
    arm: Option<ArmPlan>,
    robots: &[RobotSpec],
    site: &Site,
    warnings: &mut Vec<String>,
) -> Plan {
    if let Some(figure) = impossible_figure(job) {
        let note = format!("We cannot plan this job. {figure} is missing or cannot be right.");
        warnings.push(format!(
            "{}: {figure} is missing or cannot be right.",
            job.label
        ));
        return Plan {
            assignment: Assignment {
                job_id: job.id.clone(),
                candidates: Vec::new(),
                chosen: None,
                base: None,
                units: 0,
                concept_units: None,
                concept_route: None,
                route: None,
                effort: None,
                concept: None,
                automatable: 0.0,
                note,
            },
            fleet: None,
            instead: None,
            cart_task: None,
        };
    }
    let (arm, need) = arm.map_or((None, None), |a| (Some(a.concept), a.need));
    let mut checked = check_all(job, robots, need.as_ref(), site);
    // Fewest robots first, then the smallest one that will do.
    let strength = |c: &Checked| {
        spec(robots, &c.candidate.robot_id)
            .and_then(|r| r.payload_kg)
            .unwrap_or(f64::INFINITY)
    };
    let best = checked
        .iter()
        .enumerate()
        .filter(|(_, c)| c.candidate.verdict == Verdict::Pass)
        .min_by(|(_, a), (_, b)| {
            a.candidate
                .units
                .cmp(&b.candidate.units)
                .then(strength(a).total_cmp(&strength(b)))
        })
        .map(|(i, _)| i);
    let chosen = best.map(|i| {
        let c = &mut checked[i];
        (c.candidate.clone(), c.route.take(), c.busy)
    });

    let (concept, cart) = match (&job.kind, arm) {
        (JobKind::Move { .. }, _) => match cart_for(job, site) {
            Ok((c, r, task)) => {
                let fleet = cart_fleet(job, &c, &r, site);
                (Ok(c), Some((r, task, fleet)))
            }
            Err(e) => (Err(e), None),
        },
        (_, Some(arm)) => (arm, None),
        _ => (Err(ConceptError::NotOffered), None),
    };
    let (cart_route, cart_task, cart_fleet) = match cart {
        Some((r, task, fleet)) => (Some(r), Some(task), Some(fleet)),
        None => (None, None, None),
    };

    let people = site.brief.people_share_aisles;
    let mut note = Vec::new();
    let mut units = 0;
    let mut effort = None;
    let mut route = None;
    let mut fleet = None;
    if let Some((c, r, busy)) = chosen.as_ref() {
        units = c.units.unwrap_or(1);
        route.clone_from(r);
        note.push(format!("{} passes every check on paper.", c.name));
        if let Some(robot) = spec(robots, &c.robot_id) {
            let e = product_effort(job, robot, r.as_ref(), site);
            let average = e.average_power_w;
            effort = Some(e);
            let drives_under = matches!(robot.class.as_str(), "amr" | "amr_low_cost")
                && job_item(job).is_some_and(|l| l.mass_kg > BY_HAND_KG);
            let open = job_item(job)
                .and_then(|l| lane_need(robot, &l, site.brief.people_share_aisles))
                .map_or(0.0, |n| n.open_m);
            if r.as_ref().is_some_and(|r| r.min_width_m < open) {
                note.push(format!(
                    "Part of its way is a slow zone: {} m/s at most, on marked floor, with nobody standing there.",
                    SLOW_ZONE_M_S.value
                ));
            }
            if drives_under {
                let high = robot.height_mm.map_or(String::new(), |h| {
                    let least = stand_height_m(h / 1000.0);
                    format!(", with its underside at least {least:.2} m above the floor")
                });
                note.push(format!(
                    "It carries loads on its back, so ask the maker for a lift top, and put a stand at both ends for the load{high}."
                ));
            }
            fleet = r
                .as_ref()
                .map(|r| product_fleet(job, robot, r, average, (*busy, units), people));
        }
        if *busy < IDLE_BELOW {
            note.push(format!(
                "It would be busy only {:.0} % of the time, so work out the payback before you buy.",
                100.0 * busy
            ));
        } else if *busy > BUSY_ABOVE && units == 1 {
            note.push(format!(
                "It would be busy {:.0} % of the time, which leaves little room. Have the seller prove the speed in a trial.",
                100.0 * busy
            ));
        }
    } else if let Ok(c) = &concept {
        note.push(if checked.is_empty() {
            "No robot in the catalogue is made for this.".to_string()
        } else {
            "No robot in the catalogue passes every check, so here is a made-to-measure idea."
                .to_string()
        });
        units = cart_fleet.as_ref().map_or(1, |f| f.units);
        effort = Some(c.effort.clone());
        fleet = cart_fleet.clone();
        route = cart_route.clone();
    } else if matches!(
        job.kind,
        JobKind::Move { .. } | JobKind::Palletise { .. } | JobKind::Tend { .. }
    ) {
        note.push("No robot fits this job on this floor.".to_string());
        warnings.push(format!("{}: no robot fits.", job.label));
    }
    let maybe: Vec<&str> = checked
        .iter()
        .filter(|c| c.candidate.verdict == Verdict::Unknown)
        .map(|c| c.candidate.name.as_str())
        .collect();
    if units == 0 && !maybe.is_empty() {
        note.push(format!(
            "Ask the maker about the missing figures of: {}.",
            maybe.join(", ")
        ));
    }
    match (&job.kind, &concept) {
        (JobKind::Inspect { .. }, _) => {
            note.push("A fixed camera can watch for this. It does not need a robot.".to_string())
        }
        (JobKind::HumanOnly { reason }, _) => note.push(format!("Stays with people. {reason}")),
        (_, Err(e)) if *e != ConceptError::NotOffered => {
            note.push(format!("No made-to-measure robot: {e}"));
        }
        _ => {}
    }
    if units > 0 {
        note.extend(arm_notes(job, site));
    }

    let chosen_product = chosen.is_some();
    let arm_or_cart = concept.as_ref().ok();
    let concept_units = arm_or_cart.map(|_| cart_fleet.as_ref().map_or(1, |f| f.units));
    let possible = units > 0 || matches!(job.kind, JobKind::Inspect { .. });
    Plan {
        assignment: Assignment {
            job_id: job.id.clone(),
            candidates: checked.into_iter().map(|c| c.candidate).collect(),
            base: need.filter(|_| chosen.is_some()).map(|n| n.base),
            chosen: chosen.map(|(c, _, _)| c.robot_id),
            units,
            concept_units,
            concept_route: cart_route,
            route,
            effort,
            concept: concept.ok(),
            automatable: if possible {
                automatable_share(&job.kind)
            } else {
                0.0
            },
            note: note.join(" "),
        },
        instead: cart_fleet.filter(|_| chosen_product),
        cart_task,
        fleet,
    }
}

/// The first figure of a job that no real job can have, in plain words.
fn impossible_figure(job: &Job) -> Option<&'static str> {
    let good = |v: f64| v.is_finite() && v > 0.0;
    let load_is_bad = |l: &Load| !good(l.mass_kg) || !l.size_m.iter().all(|s| good(*s));
    let (load, rate) = match &job.kind {
        JobKind::Move {
            load, trips_per_h, ..
        } => (Some(load), *trips_per_h),
        JobKind::Palletise {
            item,
            items_per_min,
            pallet_m,
            stack_height_m,
            ..
        } => {
            if !good(pallet_m[0]) || !good(pallet_m[1]) || !good(*stack_height_m) {
                return Some("The size of the pallet or the stack");
            }
            (Some(item), *items_per_min)
        }
        JobKind::Tend {
            item, cycles_per_h, ..
        } => (Some(item), *cycles_per_h),
        JobKind::Inspect { checks_per_h, .. } => (None, *checks_per_h),
        JobKind::CleanFloor {
            area_m2,
            times_per_day,
        } => (None, area_m2 * times_per_day),
        JobKind::HumanOnly { .. } => (None, 1.0),
    };
    if load.is_some_and(load_is_bad) {
        Some("The weight or size of the load")
    } else if !good(rate) {
        Some("How often it has to be done")
    } else {
        None
    }
}

fn spec<'a>(robots: &'a [RobotSpec], id: &str) -> Option<&'a RobotSpec> {
    robots.iter().find(|r| r.id == id)
}

/// Things an arm needs around it that are easy to forget.
fn arm_notes(job: &Job, site: &Site) -> Vec<String> {
    let mut out = Vec::new();
    let pick = match &job.kind {
        JobKind::Palletise { pick_station, .. } => pick_station,
        JobKind::Tend { station, .. } => station,
        _ => return out,
    };
    if let Some(s) = site.layout.layout().station(pick) {
        let work = s.work_height_m.unwrap_or(USUAL_WORK_HEIGHT_M.value);
        if s.height_m > work + 0.15 {
            out.push(format!(
                "Put a short table or rollers at the outlet of {}, {work:.2} m high, so the arm can reach the item from above.",
                s.label
            ));
        }
    }
    out.push(format!(
        "Plan for about {} times the price of the arm: the gripper, the stand, safety and fitting cost more than the arm itself.",
        CELL_COST.value
    ));
    if site.brief.people_share_aisles {
        out.push(
            "People walk here, so a specialist must check the safety of the arm at its working speed. Expect a scanner or a fence."
                .to_string(),
        );
    }
    out
}

/// Forces and power of a bought robot on this job. Average power is the
/// maker's figure where there is one.
fn product_effort(job: &Job, robot: &RobotSpec, route: Option<&Route>, site: &Site) -> Effort {
    let brief = site.brief;
    let Some(item) = job_item(job) else {
        let w = robot.power_avg_w.unwrap_or(0.0);
        return Effort {
            peak_power_w: robot.power_peak_w.unwrap_or(w),
            average_power_w: w,
            energy_per_shift_wh: w * brief.shift_h,
            ..Effort::default()
        };
    };
    if route.is_some() {
        let total = robot.robot_mass_kg.unwrap_or(0.0) + item.mass_kg;
        let force = traction_force_n(total, brief.floor_slope_pct, DRIVE_ACCEL.value, CRR.value);
        let speed = robot
            .max_speed_m_s
            .unwrap_or(SHARED_SPEED_M_S.value)
            .min(SHARED_SPEED_M_S.value);
        let trips = match &job.kind {
            JobKind::Move { trips_per_h, .. } => *trips_per_h,
            _ => 0.0,
        };
        let average = robot.power_avg_w.unwrap_or_else(|| {
            let way = route.map_or(0.0, |r| r.length_m);
            let empty = total - item.mass_kg;
            average_drive_w(total, empty, way, speed, STARTS_PER_TRIP, CRR.value, trips)
        });
        return Effort {
            grip_force_n: None,
            traction_force_n: Some(force),
            peak_joint_torque_nm: None,
            peak_power_w: force * speed / DRIVE_EFFICIENCY.value + MOBILE_AUX_W.value,
            average_power_w: average,
            energy_per_shift_wh: average * brief.shift_h,
        };
    }
    let a = ARM_SWING_ACCEL.value;
    let grip = vacuum_lift_n(item.mass_kg, a, VACUUM_SAFETY.value).max(vacuum_sideways_n(
        item.mass_kg,
        a,
        MU_VACUUM_DRY.value,
        VACUUM_SAFETY.value,
    ));
    let out_m = robot.reach_mm.unwrap_or(0.0) / 1000.0;
    let carried = item.mass_kg + gripper_mass_kg(item.mass_kg);
    let average = robot.power_avg_w.unwrap_or(USUAL_ARM_W.value);
    Effort {
        grip_force_n: Some(grip),
        traction_force_n: None,
        // The load alone, arm straight out. The maker's load diagram decides.
        peak_joint_torque_nm: Some(static_torque_nm(&[(carried, out_m)])),
        peak_power_w: robot.power_peak_w.unwrap_or(2.0 * average),
        average_power_w: average,
        energy_per_shift_wh: average * brief.shift_h,
    }
}

fn product_fleet(
    job: &Job,
    robot: &RobotSpec,
    route: &Route,
    average_w: f64,
    (busy, units): (f64, u32),
    people: bool,
) -> Fleet {
    let size = |v: Option<f64>| v.unwrap_or(1000.0) / 1000.0;
    let robot_m = [size(robot.footprint_l_mm), size(robot.footprint_w_mm)];
    let passages = job_item(job).and_then(|load| {
        let dry_only = splash_proof(robot) != Some(true);
        Some(lane_need(robot, &load, people)?.passages(loaded_length_m(robot, &load), dry_only))
    });
    Fleet {
        robot_ids: vec![robot.id.clone()],
        name: format!("{} {}", robot.maker, robot.model),
        units,
        built: units,
        load: busy,
        average_w,
        charger_w: robot.charge_power_w.unwrap_or(USUAL_CHARGER_W.value),
        passages: passages.unwrap_or_default(),
        robot_m,
        lanes: vec![route.points.clone()],
        jobs: vec![job.label.clone()],
    }
}

/// Designs a cart for a carrying job, with the route it will take.
fn cart_for(job: &Job, site: &Site) -> Result<(RobotConcept, Route, CartTask), ConceptError> {
    let JobKind::Move {
        from,
        to,
        load,
        trips_per_h,
    } = &job.kind
    else {
        return Err(ConceptError::NotOffered);
    };
    let people = site.brief.people_share_aisles;
    let lanes = cart_lane_need(load, people).passages(cart_length_m(load), false);
    let route = (site.map.first_route(from, to, &lanes))
        .map_err(|e| ConceptError::NoRoute(e.to_string()))?;
    let work = |id: &str| site.layout.layout().station(id)?.work_height_m;
    let task = CartTask {
        job_id: job.id.clone(),
        load: *load,
        narrowest_m: route.min_width_m,
        narrowest_label: route
            .narrowest_gap
            .as_ref()
            .and_then(|g| site.map.gap_label(g))
            .unwrap_or_else(|| "the narrowest place on the way".to_string()),
        people_share_aisles: people,
        slope_pct: site.brief.floor_slope_pct,
        one_way_m: route.length_m,
        trips_per_h: *trips_per_h,
        shift_h: site.brief.shift_h,
        battery_h: None,
        work_heights_m: work(from).zip(work(to)).map(|(a, b)| [a, b]),
    };
    Ok((lift_cart(&task)?, route, task))
}

/// Gives a cart that has no charger a battery for the whole day.
fn last_the_day(plan: &mut Plan, no_charger: &[NoCharger], day_h: f64) {
    let (Some(task), Some(cart)) = (&plan.cart_task, &mut plan.assignment.concept) else {
        return;
    };
    if !no_charger.iter().any(|n| n.robot_id == cart.id) {
        return;
    }
    let bigger = lift_cart(&CartTask {
        battery_h: Some(day_h),
        ..task.clone()
    });
    // The lane is the same, so only the weight of the battery could rule it out.
    // Then the smaller one stays, and the simulation shows how long it lasts.
    if let Ok(bigger) = bigger {
        if plan.assignment.chosen.is_none() {
            plan.assignment.effort = Some(bigger.effort.clone());
        }
        *cart = bigger;
    }
}

fn cart_fleet(job: &Job, c: &RobotConcept, route: &Route, site: &Site) -> Fleet {
    let people = site.brief.people_share_aisles;
    let need = job_item(job).map(|load| (concept_lane_need(c, &load, people), load));
    let trips_per_h = match &job.kind {
        JobKind::Move { trips_per_h, .. } => *trips_per_h,
        _ => 0.0,
    };
    let open = need.filter(|_| people).map_or(0.0, |(n, _)| n.open_m);
    let speed = top_speed_m_s(c).unwrap_or(SHARED_SPEED_M_S.value);
    let cycle = trip_s(route, speed, open, people, site.map);
    let (available, average_w) = (FLEET_AVAILABILITY.value, c.effort.average_power_w);
    let charger_w = USUAL_CHARGER_W.value;
    let is_move = |j: &&Job| matches!(j.kind, JobKind::Move { .. });
    let units = if site.brief.jobs.iter().filter(is_move).count() > 1 {
        units_among_others(trips_per_h, cycle, available, average_w, charger_w)
    } else {
        units_needed(trips_per_h, cycle, available)
    };
    Fleet {
        robot_ids: vec![c.id.clone()],
        name: c.name.clone(),
        units,
        built: units,
        load: fleet_load(trips_per_h, cycle, available, 1.0),
        average_w,
        charger_w,
        robot_m: [c.envelope_m[0], c.envelope_m[1]],
        passages: need.map_or(Vec::new(), |(n, load)| {
            n.passages(cart_length_m(&load), false)
        }),
        lanes: vec![route.points.clone()],
        jobs: vec![job.label.clone()],
    }
}

/// Charging stations, and who has none.
#[derive(Default)]
struct Power {
    chargers: Vec<ChargerSite>,
    /// Share of its time that each charger is still free when carts are built
    /// instead of bought robots.
    free: Vec<f64>,
    no_charger: Vec<NoCharger>,
    connected_load_w: f64,
}

impl Power {
    fn need(f: &Fleet, all: &[Fleet]) -> ChargeNeed {
        let mut count = chargers_needed(f.built, f.average_w, f.charger_w);
        if f.built > SPARE_CHARGER_ABOVE {
            count += 1;
        }
        let others = all.iter().filter(|o| o.robot_ids != f.robot_ids);
        ChargeNeed {
            serves: f.robot_ids.clone(),
            robot_m: f.robot_m,
            chargers: count,
            lanes: f.lanes.clone(),
            passages: f.passages.clone(),
            other_lanes: others
                .flat_map(|o| {
                    let body = o.passages.first().map_or(o.robot_m[1], |p| p.body_m);
                    o.lanes.iter().map(move |l| (l.clone(), body / 2.0 + 0.1))
                })
                .collect(),
        }
    }

    /// Finds chargers for a kind of robot that the plan suggests.
    fn add(
        &mut self,
        f: &Fleet,
        all: &[Fleet],
        layout: &ConfirmedLayout,
        map: &RouteMap,
        warnings: &mut Vec<String>,
    ) {
        let need = Self::need(f, all);
        self.connected_load_w += f64::from(need.chargers) * f.charger_w;
        let next_id = self.chargers.len() + 1;
        let found = plan_chargers(layout, map, &need, next_id, &self.chargers);
        if let Some(missing) = found.missing {
            warnings.push(format!(
                "{} needs {} charging station{} and {}. {missing}. Clear some wall, or choose another robot.",
                f.name,
                need.chargers,
                if need.chargers == 1 { "" } else { "s" },
                match found.sites.len() {
                    0 => "none fits".to_string(),
                    n => format!("only {n} can be placed"),
                }
            ));
            if found.sites.is_empty() {
                self.lacks(f, &missing);
            }
        }
        self.free.extend(found.sites.iter().map(|_| 1.0));
        self.chargers.extend(found.sites);
    }

    /// Finds chargers for carts that could be built instead of a bought robot.
    /// They may use a spot that is planned already, because only one of the two
    /// kinds will be there.
    fn add_instead(&mut self, f: &Fleet, all: &[Fleet], layout: &ConfirmedLayout, map: &RouteMap) {
        let mut need = Self::need(f, all);
        let busy = f64::from(f.built) * f.average_w / (f.charger_w * CHARGER_USE.value);
        let share = busy / f64::from(need.chargers);
        for (site, free) in self.chargers.iter_mut().zip(&mut self.free) {
            if need.chargers > 0 && *free >= share && can_use(layout, map, &need, site) {
                need.chargers -= 1;
                *free -= share;
                site.serves.extend(f.robot_ids.iter().cloned());
                site.why.push(format!(
                    "The {} for this job can charge here too, if you have it built instead: {}.",
                    f.name.to_lowercase(),
                    f.jobs.join("; ")
                ));
            }
        }
        let found_one = need.chargers < Self::need(f, all).chargers;
        if need.chargers == 0 {
            return;
        }
        let next_id = self.chargers.len() + 1;
        let mut found = plan_chargers(layout, map, &need, next_id, &self.chargers);
        for site in &mut found.sites {
            site.why.push(format!(
                "You need it only if you have the {} built.",
                f.name.to_lowercase()
            ));
        }
        if let Some(missing) = found
            .missing
            .filter(|_| found.sites.is_empty() && !found_one)
        {
            self.lacks(f, &missing);
        }
        self.free.extend(found.sites.iter().map(|_| 1.0 - share));
        self.chargers.extend(found.sites);
    }

    fn lacks(&mut self, f: &Fleet, why: &str) {
        self.no_charger
            .extend(f.robot_ids.iter().map(|id| NoCharger {
                robot_id: id.clone(),
                why: why.to_string(),
            }));
    }
}

/// The same product on several jobs is one fleet that can share the work.
fn fleets<'a>(of_jobs: impl Iterator<Item = &'a Fleet>) -> Vec<Fleet> {
    let mut out: Vec<Fleet> = Vec::new();
    for f in of_jobs {
        let same = |o: &&mut Fleet| {
            let alike = o.name == f.name
                && o.robot_m
                    .iter()
                    .zip(&f.robot_m)
                    .all(|(a, b)| (a - b).abs() < 0.01);
            o.robot_ids == f.robot_ids || alike
        };
        match out.iter_mut().find(same) {
            Some(o) => {
                if o.robot_ids != f.robot_ids {
                    o.robot_ids.extend(f.robot_ids.iter().cloned());
                }
                o.average_w = o.average_w.max(f.average_w);
                o.load += f.load;
                o.built += f.built;
                o.lanes.extend(f.lanes.iter().cloned());
                o.jobs.extend(f.jobs.iter().cloned());
            }
            None => out.push(f.clone()),
        }
    }
    for f in &mut out {
        // One "trip" an hour that takes the whole load of all jobs.
        f.units = units_needed(1.0, f.load * 3600.0, 1.0);
        if f.name != CART_NAME {
            f.built = f.units;
        }
    }
    out
}

/// Points out when the cart drawn for one job would also do another job that
/// now gets a robot of its own.
fn suggest_one_cart(jobs: &[Job], plans: &mut [Plan]) {
    let cart = |p: &Plan| p.assignment.concept.as_ref().filter(|c| c.mobile).cloned();
    for i in 0..plans.len() {
        let Some(own) = cart(&plans[i]).filter(|_| plans[i].assignment.chosen.is_none()) else {
            continue;
        };
        let does = |other: &RobotConcept| {
            let sizes = other.envelope_m.iter().zip(&own.envelope_m);
            other.payload_kg <= own.payload_kg
                && sizes.into_iter().all(|(a, b)| (a - b).abs() < 0.01)
        };
        let also: Vec<&str> = jobs
            .iter()
            .zip(plans.iter())
            .filter(|(_, p)| p.assignment.chosen.is_some() && cart(p).is_some_and(|c| does(&c)))
            .map(|(j, _)| j.label.as_str())
            .collect();
        if !also.is_empty() {
            let more = format!(" The same cart could also do: {}.", also.join("; "));
            plans[i].assignment.note.push_str(&more);
        }
    }
}

fn warn_about_sharing(fleets: &[Fleet], warnings: &mut Vec<String>) {
    for f in fleets.iter().filter(|f| f.jobs.len() > 1) {
        warnings.push(format!(
            "{} can share these jobs: {}. One robot for each job would be too many.",
            match f.units {
                1 => format!("One {}", f.name),
                n => format!("{n} robots of the kind {}", f.name),
            },
            f.jobs.join("; ")
        ));
    }
}

fn warn_about_wifi(plans: &[Plan], brief: &SiteBrief, warnings: &mut Vec<String>) {
    let routes = || plans.iter().filter_map(|p| p.assignment.route.as_ref());
    if routes().next().is_none() {
        return;
    }
    if brief.access_points.is_empty() {
        warnings.push(
            "No Wi-Fi access points were given, so the signal along the lanes is unknown. Mobile robots need it all the way.".to_string(),
        );
        return;
    }
    for r in routes() {
        if let Some(rssi) = r.min_rssi_dbm.filter(|s| !is_strong_enough(*s)) {
            warnings.push(format!(
                "Predicted Wi-Fi is weak on the way from {} to {}: {:.0} dBm, give or take {:.0}. Nine points out of ten should be above {:.0} dBm. Walk the way with a meter before you buy.",
                r.from.replace('_', " "), r.to.replace('_', " "), rssi[0], rssi[1], NEEDED_DBM.value
            ));
        }
    }
}

fn warn_about_concepts(jobs: &[Job], assignments: &[Assignment], warnings: &mut Vec<String>) {
    let all: f64 = jobs.iter().map(|j| j.labour_min_per_shift).sum();
    let on_ideas: f64 = jobs
        .iter()
        .zip(assignments)
        .filter(|(_, a)| a.chosen.is_none() && a.concept.is_some())
        .map(|(j, a)| j.labour_min_per_shift * a.automatable)
        .sum();
    if all > 0.0 && on_ideas > 0.0 {
        warnings.push(format!(
            "{:.0} % of the work counted as automated depends on made-to-measure robots that nobody has built yet.",
            100.0 * on_ideas / all
        ));
    }
}

/// Every figure behind the proposal that nobody measured on site.
fn assumptions(
    brief: &SiteBrief,
    assignments: &[Assignment],
    robots: &[RobotSpec],
) -> Vec<Assumption> {
    let any = |f: fn(&JobKind) -> bool| brief.jobs.iter().any(|j| f(&j.kind));
    let mut used: Vec<Constant> = SHARE_CONSTANTS.to_vec();
    if any(|k| matches!(k, JobKind::Move { .. })) {
        used.extend(MOBILE_CONSTANTS);
        used.extend(CART_CONSTANTS);
        used.extend(CHARGER_CONSTANTS);
        used.extend([OVERHANG, TRUCK_TURN, USUAL_CHARGER_W]);
        used.extend(WIFI_CONSTANTS);
    }
    if any(|k| matches!(k, JobKind::Palletise { .. } | JobKind::Tend { .. })) {
        used.extend(ARM_CONSTANTS);
        used.extend(COLUMN_ARM_CONSTANTS);
        used.extend([
            PALLET_HEIGHT_M,
            USUAL_WORK_HEIGHT_M,
            USUAL_ARM_W,
            ARM_SWING_ACCEL,
        ]);
    }
    if any(|k| matches!(k, JobKind::CleanFloor { .. })) {
        used.push(SCRUB_M2_PER_H);
    }
    let mut out: Vec<Assumption> = Vec::new();
    for c in used {
        if !out.iter().any(|a| a.name == c.name) {
            out.push(c.assumption());
        }
    }
    let given = |name: &str, value: String| Assumption {
        name: name.to_string(),
        value,
        source: "the brief for this site".to_string(),
    };
    out.push(given("Floor slope", format!("{} %", brief.floor_slope_pct)));
    out.push(given(
        "Shifts",
        format!("{} a day, {} h each", brief.shifts_per_day, brief.shift_h),
    ));
    out.push(given(
        "Loads, rates and minutes of work for every job",
        format!("{} jobs", brief.jobs.len()),
    ));
    for a in assignments {
        let Some(r) = a.chosen.as_ref().and_then(|id| spec(robots, id)) else {
            continue;
        };
        let name = format!("Figures of the {} {}", r.maker, r.model);
        if !out.iter().any(|o| o.name == name) {
            out.push(Assumption {
                name,
                value: if r.derived_fields.is_empty() {
                    "as the maker gives them".to_string()
                } else {
                    format!(
                        "as the maker gives them; we worked out: {}",
                        r.derived_fields.join(", ")
                    )
                },
                source: r.source_url.clone().unwrap_or_else(|| ASSUMED.to_string()),
            });
        }
    }
    out
}
