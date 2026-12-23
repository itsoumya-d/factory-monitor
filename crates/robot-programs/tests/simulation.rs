//! Whole simulated shifts: good programs pass, bad ones and broken robots do not.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::*;
use robot_planner::kinematics::moving_joints;
use robot_programs::author::{Prefer, template_plans};
use robot_programs::sim::{Cast, Fault, RobotState, SimError, SimOptions, SimRun, simulate};
use robot_programs::types::{SimReport, Step, TrackFrame};
use site_scan::types::StationKind;

type P2 = [f64; 2];

fn shift(site: &Site, prefer: Prefer, hours: f64) -> SimRun {
    let world = site.world();
    let plans = template_plans(&world, prefer);
    let r = run(&plans, &world, &options(&world, hours));
    println!(
        "{} {prefer:?} {hours} h: {}",
        site.brief.site,
        summary(&r.report)
    );
    r
}

fn summary(r: &SimReport) -> String {
    format!(
        "collisions {}, stops {}, closest person {:.2} m, trips {}, items {}/{}, pallets {}, backlog {}, lowest battery {:.2}, charges {}, busy {:.2?}, kept up {}",
        r.collisions,
        r.protective_stops,
        r.closest_person_m.unwrap_or(f64::NAN),
        r.trips_done,
        r.items_stacked,
        r.items_produced,
        r.pallets_finished,
        r.worst_backlog,
        r.lowest_battery.unwrap_or(f64::NAN),
        r.charge_visits,
        r.utilisation,
        r.kept_up
    )
}

fn passes(r: &SimReport) {
    assert_eq!(r.collisions, 0);
    assert!(r.kept_up);
    assert!(r.simulated);
    assert!(errors(&r.findings).is_empty(), "{:?}", r.findings);
    // People were about, and the robots did stop for them.
    assert!(r.protective_stops > 0);
    assert!(r.closest_person_m.unwrap() > 0.0);
}

#[test]
fn a_full_shift_in_the_workshop_passes() {
    for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
        let r = shift(&WORKSHOP, prefer, 8.0).report;
        passes(&r);
        // One boxed purifier every 5 minutes for 8 hours, 18 on a pallet.
        assert_eq!(r.items_produced, 96);
        assert!(r.items_stacked >= 95);
        assert_eq!(r.pallets_finished, 96 / 18);
        // Kits to two benches, 6 an hour each, and a pallet now and then.
        assert!((96..=96 + 6).contains(&r.trips_done), "{}", r.trips_done);
    }
}

#[test]
fn a_full_shift_in_the_bottling_plant_passes() {
    for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
        let r = shift(&BOTTLING, prefer, 8.0).report;
        passes(&r);
        // 5 cases a minute for 480 minutes, 60 on a pallet.
        assert_eq!(r.items_produced, 2400);
        assert!(r.items_stacked >= 2400 - 60);
        assert!((39..=40).contains(&r.pallets_finished));
        // The small robot cannot do the whole shift on one charge.
        assert!(r.charge_visits >= 1);
        assert!(r.lowest_battery.unwrap() > 0.1);
        // There is only one pallet place, and the report owns up to it.
        assert!(codes(&r.findings).contains(&"one_pallet_place"));
    }
}

#[test]
fn two_hours_in_the_large_plant_pass() {
    for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
        let r = shift(&LARGE, prefer, 2.0).report;
        passes(&r);
        // Two lines with 7.5 cases a minute each for 120 minutes.
        assert_eq!(r.items_produced, 1800);
        assert!(r.items_stacked >= 1800 - 2 * 60);
    }
}

/// Every site, a full shift, three different crowds. Run it after a change to the
/// simulator with `cargo test -p robot-programs --test simulation -- --ignored`.
#[test]
#[ignore = "takes about two minutes"]
fn full_shifts_pass_on_every_site_with_different_people() {
    for site in [&*WORKSHOP, &*BOTTLING, &*LARGE] {
        let world = site.world();
        for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
            let plans = template_plans(&world, prefer);
            for seed in 1..=3 {
                let o = SimOptions {
                    seed,
                    track_s: [0.0, 0.0],
                    ..SimOptions::for_world(&world)
                };
                let r = run(&plans, &world, &o).report;
                println!(
                    "{} {prefer:?} seed {seed}: {}",
                    site.brief.site,
                    summary(&r)
                );
                println!("  {:?}", codes(&r.findings));
                passes(&r);
            }
        }
    }
}

// ---- The tracks, judged by geometry that the simulator does not use ----

/// Corners of a rectangle.
fn corners(at: P2, yaw: f64, size: P2) -> [P2; 4] {
    let (s, c) = yaw.sin_cos();
    [[1.0, 1.0], [1.0, -1.0], [-1.0, -1.0], [-1.0, 1.0]].map(|k| {
        let (x, y) = (k[0] * size[0] / 2.0, k[1] * size[1] / 2.0);
        [at[0] + c * x - s * y, at[1] + s * x + c * y]
    })
}

/// How far two rectangles reach into each other, by the separating axis theorem.
/// Zero or less when they do not touch.
fn overlap(a: &[P2; 4], b: &[P2; 4]) -> f64 {
    let mut least = f64::INFINITY;
    for r in [a, b] {
        for i in 0..2 {
            let e = [r[i + 1][0] - r[i][0], r[i + 1][1] - r[i][1]];
            let len = e[0].hypot(e[1]);
            let span = |q: &[P2; 4]| {
                let on = q.map(|p| (p[0] * e[0] + p[1] * e[1]) / len);
                (
                    on.iter().copied().fold(f64::INFINITY, f64::min),
                    on.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                )
            };
            let (p, q) = (span(a), span(b));
            least = least.min(p.1.min(q.1) - p.0.max(q.0));
        }
    }
    least
}

fn distance_to_rect(p: P2, at: P2, yaw: f64, size: P2) -> f64 {
    let (s, c) = yaw.sin_cos();
    let d = [p[0] - at[0], p[1] - at[1]];
    let local = [c * d[0] + s * d[1], -s * d[0] + c * d[1]];
    let out = |v: f64, half: f64| (v.abs() - half).max(0.0);
    out(local[0], size[0] / 2.0).hypot(out(local[1], size[1] / 2.0))
}

fn body(cast: &Cast, frame: &TrackFrame, i: usize) -> (P2, f64, P2) {
    let [x, y, yaw, _, load, _] = frame.mobiles[i];
    let c = &cast.mobiles[i];
    let mut size = c.size_m;
    if load > 0.5 {
        let long = c.load_m[0].max(c.load_m[1]);
        let wide = c.load_m[0].min(c.load_m[1]);
        size = [size[0].max(long), size[1].max(wide)];
    }
    ([x, y], yaw, size)
}

/// Goes through every recorded frame. Returns the closest that a robot came to a
/// person.
fn judge(site: &Site, r: &SimRun) -> f64 {
    let layout = site.layout.layout();
    // A pallet spot is a mark on the floor, everything else is solid.
    let solid: Vec<[P2; 4]> = layout
        .stations
        .iter()
        .filter(|s| s.kind != StationKind::PalletSpot)
        .map(|s| {
            let f = &s.footprint;
            corners(f.center, f.yaw, [2.0 * f.half[0], 2.0 * f.half[1]])
        })
        .collect();
    let (cast, frames) = (&r.cast, &r.frames);
    let mut closest = f64::INFINITY;
    for (k, f) in frames.iter().enumerate() {
        assert!((f.t_s - 0.2 * k as f64).abs() < 1e-9, "5 frames a second");
        for i in 0..f.mobiles.len() {
            let (at, yaw, size) = body(cast, f, i);
            let shape = corners(at, yaw, size);
            for s in &solid {
                let deep = overlap(&shape, s);
                assert!(
                    deep < 0.002,
                    "robot {i} is {deep:.3} m inside a machine at {} s",
                    f.t_s
                );
            }
            for j in 0..i {
                let (a, y, z) = body(cast, f, j);
                let deep = overlap(&shape, &corners(a, y, z));
                assert!(
                    deep < 0.002,
                    "robots {i} and {j} overlap by {deep:.3} m at {} s",
                    f.t_s
                );
            }
            if let Some(before) = k.checked_sub(1).map(|b| &frames[b].mobiles[i]) {
                let went = (at[0] - before[0]).hypot(at[1] - before[1]);
                assert!(went <= 1.2 * 0.2 + 0.0015, "faster than 1.2 m/s: {went}");
                if went > 1e-9 {
                    for p in &f.people {
                        let gap = distance_to_rect(*p, at, yaw, size) - cast.person_radius_m;
                        closest = closest.min(gap);
                    }
                }
            }
        }
    }
    closest
}

#[test]
fn recorded_robots_never_touch_anything_and_keep_the_speed_limit() {
    for (site, prefer) in [
        (&*WORKSHOP, Prefer::MadeToMeasure),
        (&*BOTTLING, Prefer::MadeToMeasure),
        (&*LARGE, Prefer::Bought),
    ] {
        let world = site.world();
        let mut o = options(&world, 0.75);
        o.track_s = [0.0, 2700.0];
        let r = run(&template_plans(&world, prefer), &world, &o);
        assert_eq!(r.frames.len(), 2700 * 5);
        assert_eq!(r.frames[0].people.len(), o.people);
        assert_eq!(r.frames[0].mobiles.len(), r.cast.mobiles.len());
        let closest = judge(site, &r);
        println!(
            "{}: closest moving robot to a person {closest:.3} m",
            site.brief.site
        );
        assert!(closest > 0.0);
        let moved = |f: &TrackFrame| {
            f.mobiles
                .iter()
                .any(|m| m[5] == f64::from(RobotState::Driving as u8))
        };
        let busy = r.frames.iter().filter(|f| moved(f)).count();
        assert!(busy > 300, "robots drove in only {busy} frames");
    }
}

#[test]
fn a_made_to_measure_arm_moves_within_the_limits_of_its_joints() {
    let site = &*BOTTLING;
    let world = site.world();
    let r = run(
        &[concept(site, "stack_cases")],
        &world,
        &options(&world, 0.25),
    );
    let arm = world
        .assignment("stack_cases")
        .unwrap()
        .concept
        .as_ref()
        .unwrap();
    let joints = moving_joints(arm);
    assert_eq!(joints.len(), 4);
    let mut top = [0.0_f64; 4];
    let mut held = 0;
    for w in r.frames.windows(2) {
        let (a, b) = (&w[0].arms[0], &w[1].arms[0]);
        assert_eq!(a.len(), 5, "four joints and whether it holds an item");
        held += usize::from(a[4] > 0.5);
        for (i, j) in joints.iter().enumerate() {
            assert!(
                b[i] >= j.lower - 1e-6 && b[i] <= j.upper + 1e-6,
                "{} at {}",
                j.name,
                b[i]
            );
            top[i] = top[i].max((b[i] - a[i]).abs() / 0.2 / j.velocity);
        }
    }
    // Tracks are rounded to a thousandth, which can look like 0.5 % too fast.
    assert!(top.iter().all(|t| *t <= 1.005), "{top:?}");
    assert!(top[1] > 0.3, "the shoulder has to swing: {top:?}");
    // It carries an item for a good part of the time, but never all of it.
    let share = held as f64 / r.frames.len() as f64;
    assert!((0.1..0.9).contains(&share), "{share}");
    // 75 cases come in 15 minutes. The pallet is full after 12, and the change
    // takes 60 s by hand and 30 s for an empty one. By then about 7 cases wait,
    // and the arm (6.7 a minute) catches up by 1.7 a minute: about 5 are left.
    assert_eq!(r.report.items_produced, 75);
    assert!(
        (68..=72).contains(&r.report.items_stacked),
        "{}",
        r.report.items_stacked
    );
    assert!(codes(&r.report.findings).contains(&"one_pallet_place"));
}

#[test]
fn a_bought_arm_is_only_a_cycle_time_and_says_so() {
    let site = &*BOTTLING;
    let world = site.world();
    let r = run(
        &[bought(site, "stack_cases")],
        &world,
        &options(&world, 0.25),
    );
    assert!(codes(&r.report.findings).contains(&"no_joint_model"));
    assert_eq!(r.cast.arms[0].joints, 0);
}

// ---- Things that have to go wrong ----

#[test]
fn robots_that_ignore_people_hit_them() {
    let world = WORKSHOP.world();
    let plans = template_plans(&world, Prefer::MadeToMeasure);
    let mut o = options(&world, 1.0);
    o.faults = vec![Fault::IgnorePeople];
    let r = run(&plans, &world, &o).report;
    println!("{} collisions when people are ignored", r.collisions);
    assert!(r.collisions > 0);
    assert_eq!(r.protective_stops, 0);
    let said = errors(&r.findings);
    let hit = said.iter().find(|f| f.code == "collision").unwrap();
    assert!(hit.message.contains("touched a person"), "{}", hit.message);
    // The same hour with working scanners.
    o.faults.clear();
    assert_eq!(run(&plans, &world, &o).report.collisions, 0);
}

#[test]
fn robots_that_ignore_each_other_collide() {
    let world = LARGE.world();
    let mut o = options(&world, 0.5);
    o.faults = vec![Fault::IgnoreRobots];
    let r = run(&template_plans(&world, Prefer::Bought), &world, &o).report;
    println!("{} collisions when robots are ignored", r.collisions);
    assert!(r.collisions > 0);
    assert!(codes(&r.findings).contains(&"collision"));
}

#[test]
fn robots_that_never_make_way_block_each_other() {
    let world = WORKSHOP.world();
    let plans = template_plans(&world, Prefer::MadeToMeasure);
    let mut o = options(&world, 1.0);
    o.faults = vec![Fault::NeverMakeWay];
    let r = run(&plans, &world, &o).report;
    assert!(errors(&r.findings).iter().any(|f| f.code == "deadlock"));
    assert!(!r.kept_up);
    assert_eq!(
        r.collisions, 0,
        "blocked robots stand still, they do not crash"
    );
}

#[test]
fn twice_the_cases_pile_up() {
    let site = &*BOTTLING;
    let brief = faster(site, "stack_cases", 2.0);
    let world = site.world_with(&brief);
    let plans = template_plans(&world, Prefer::Bought);
    let at = |hours| run(&plans, &world, &options(&world, hours)).report;
    let (one, two) = (at(1.0), at(2.0));
    println!("twice the cases, 2 h: {}", summary(&two));
    assert_eq!(two.items_produced, 1200);
    assert!(!two.kept_up);
    assert!(
        two.worst_backlog > one.worst_backlog + 50,
        "it keeps growing"
    );
    assert_eq!(two.items_produced - two.items_stacked, two.worst_backlog);
    assert!(
        errors(&two.findings)
            .iter()
            .any(|f| f.code == "cannot_keep_up")
    );
}

#[test]
fn a_robot_that_never_charges_runs_flat() {
    let site = &*BOTTLING;
    let world = site.world();
    let mut plan = bought(site, "preforms");
    (plan.charge_below, plan.charge_until) = (None, None);
    let mut o = options(&world, 16.0);
    o.people = 0;
    let r = run(&[plan.clone()], &world, &o).report;
    println!("no charging, 16 h: {}", summary(&r));
    assert_eq!(r.lowest_battery, Some(0.0));
    assert_eq!(r.charge_visits, 0);
    let said = errors(&r.findings);
    assert!(said.iter().any(|f| f.code == "battery_flat"), "{said:?}");
    assert!(!r.kept_up, "nobody carries preforms any more");

    // With the charging station the same robot gets through the same time.
    (plan.charge_below, plan.charge_until) = (Some(0.3), Some(0.8));
    let r = run(&[plan], &world, &o).report;
    assert!(r.kept_up && r.lowest_battery.unwrap() > 0.2);
    assert!(errors(&r.findings).is_empty(), "{:?}", r.findings);
}

#[test]
fn standing_still_costs_what_the_electronics_draw() {
    // A job with a load every 100 hours: the robot drives there once and waits.
    let site = &*BOTTLING;
    let mut brief = site.brief.clone();
    let robot_planner::types::JobKind::Move { trips_per_h, .. } = &mut brief
        .jobs
        .iter_mut()
        .find(|j| j.id == "preforms")
        .unwrap()
        .kind
    else {
        panic!()
    };
    *trips_per_h = 0.01;
    let world = site.world_with(&brief);
    let mut plan = bought(site, "preforms");
    plan.steps[1] = Step::WaitFor {
        signal: "load_ready".to_string(),
        timeout_s: 7200.0,
    };
    let mut o = options(&world, 5.0);
    o.people = 0;
    let r = run(&[plan], &world, &o).report;
    let spec = site.robots.iter().find(|r| r.id == "mir250").unwrap();
    // 90 W for 5 h out of a battery that has aged to 80 %.
    let left = 1.0 - 90.0 * 5.0 / (0.8 * spec.battery_wh.unwrap());
    let got = r.lowest_battery.unwrap();
    println!("battery after 5 h of standing: {got:.3}, by hand {left:.3}");
    assert!((got - left).abs() < 0.03, "{got} against {left}");
}

#[test]
fn a_program_that_does_not_wait_drives_off_empty() {
    let site = &*BOTTLING;
    let world = site.world();
    let mut plan = bought(site, "preforms");
    plan.steps.remove(1);
    let r = run(&[plan], &world, &options(&world, 1.0)).report;
    assert!(
        errors(&r.findings)
            .iter()
            .any(|f| f.code == "load_not_ready")
    );

    let mut arm = concept(site, "stack_cases");
    arm.steps.remove(0);
    let r = run(&[arm], &world, &options(&world, 0.5)).report;
    assert!(
        errors(&r.findings)
            .iter()
            .any(|f| f.code == "nothing_gripped")
    );
}

#[test]
fn a_full_pallet_stops_the_arm_until_it_is_gone() {
    // A robot that comes for the pallet only after a long pause.
    let site = &*BOTTLING;
    let world = site.world();
    let stack = bought(site, "stack_cases");
    let mut fetch = bought(site, "store_pallets");
    let quick = run(
        &[stack.clone(), fetch.clone()],
        &world,
        &options(&world, 1.5),
    )
    .report;
    fetch.steps.insert(1, Step::Wait { seconds: 600.0 });
    fetch.steps.insert(1, Step::Wait { seconds: 600.0 });
    fetch.units = 1;
    let slow = run(&[stack, fetch], &world, &options(&world, 1.5)).report;
    assert!(
        quick.kept_up && quick.worst_backlog < 15,
        "{}",
        quick.worst_backlog
    );
    assert!(!slow.kept_up);
    assert!(slow.worst_backlog > 40, "{}", slow.worst_backlog);
}

#[test]
fn a_robot_that_does_not_fit_cannot_start() {
    let world = WORKSHOP.world();
    let mut plan = bought(&WORKSHOP, "kits");
    plan.robot_id = "otto-100".to_string();
    let e = simulate(&[plan], &world, &SimOptions::for_world(&world)).unwrap_err();
    let SimError::CannotStart { plan, why } = &e;
    assert_eq!(plan, "kits-template");
    assert!(why.contains("1.50"), "{why}");
}

#[test]
fn a_run_that_is_too_short_does_not_pretend_to_know() {
    let world = BOTTLING.world();
    let plans = template_plans(&world, Prefer::Bought);
    let r = run(&plans, &world, &options(&world, 0.02)).report;
    assert!(codes(&r.findings).contains(&"run_too_short"));
}

#[test]
fn the_same_seed_gives_the_same_shift() {
    let world = WORKSHOP.world();
    let plans = template_plans(&world, Prefer::MadeToMeasure);
    let mut o = options(&world, 0.25);
    let first = run(&plans, &world, &o);
    assert!(run(&plans, &world, &o) == first);
    o.seed = 2;
    let other = run(&plans, &world, &o);
    assert!(other.frames != first.frames);
    assert_eq!(other.report.collisions, 0);
}
