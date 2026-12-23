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
    // A MiR600 keeps 0.35 m free on its sides while it drives. People squeeze past
    // robots that stand, and that is counted by itself.
    assert!(
        r.closest_person_m.unwrap() >= 0.25,
        "{:?}",
        r.closest_person_m
    );
    assert!(r.closest_person_standing_m.unwrap() < r.closest_person_m.unwrap());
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
        // The report says which robot did what.
        assert_eq!(r.robots.len(), r.utilisation.len());
        assert_eq!(
            r.robots.iter().map(|x| x.charge_visits).sum::<u32>(),
            r.charge_visits
        );
        let small = r.robots.iter().find(|x| x.job_ids == ["preforms"]).unwrap();
        assert!(small.name.ends_with("no. 1") && small.charge_visits >= 1);
        for (x, busy) in r.robots.iter().zip(&r.utilisation) {
            assert_eq!(x.busy, *busy);
            let all = x.busy + x.blocked + x.charging + x.waiting;
            assert!((all - 1.0).abs() < 1e-6, "{} adds up to {all}", x.name);
        }
        // There is only one pallet place, and the report owns up to it.
        assert!(codes(&r.findings).contains(&"one_pallet_place"));
    }
}

#[test]
fn hours_in_the_large_plant_pass() {
    for (prefer, hours) in [(Prefer::Bought, 2.0), (Prefer::MadeToMeasure, 1.0)] {
        let r = shift(&LARGE, prefer, hours).report;
        passes(&r);
        // Two lines with 7.5 cases a minute each.
        assert_eq!(r.items_produced, (900.0 * hours) as u32);
        assert!(r.items_stacked >= r.items_produced - 2 * 60);
    }
}

/// The bottling plant runs two shifts. A cart sized for one has to charge in time.
#[test]
fn both_shifts_of_the_bottling_plant_pass() {
    for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
        let r = shift(&BOTTLING, prefer, 16.0).report;
        passes(&r);
        assert!(
            r.lowest_battery.unwrap() > 0.5,
            "short stops at the charger"
        );
        // A case comes every 12 s. A cart that is there in time takes the pallet
        // away in less than 90 s with loading, and gives the arm an empty one. So
        // charging must fit in between two pallets.
        assert!(r.worst_backlog <= 9, "{prefer:?}: {}", r.worst_backlog);
        for x in r.robots.iter().filter(|x| x.lowest_battery.is_some()) {
            assert!(x.charge_visits > 0, "{x:?}");
        }
    }
}

#[test]
fn a_battery_is_judged_by_the_whole_day() {
    // Nowhere to charge, and two shifts of 8 hours.
    let site = &*BOTTLING;
    let mut proposal = site.proposal.clone();
    for c in &mut proposal.chargers {
        c.serves.retain(|id| id != "mir250");
    }
    proposal.no_charger.push(robot_planner::types::NoCharger {
        robot_id: "mir250".to_string(),
        why: "All walls are full".to_string(),
    });
    let world = robot_programs::World::new(&site.layout, &site.brief, &proposal, &site.robots);
    let plan = robot_programs::author::template_plan(&world, "preforms", Prefer::Bought).unwrap();
    assert_eq!(plan.charge_below, None);
    let r = run(&[plan], &world, &options(&world, 2.0)).report;
    let said = errors(&r.findings);
    let small = said.iter().find(|f| f.code == "battery_too_small").unwrap();
    // 1,630 Wh worn to 80 % at 90 to 125 W.
    let lasts = r.robots[0].battery_lasts_h.unwrap();
    assert!((1304.0 / 125.0..1304.0 / 90.0).contains(&lasts), "{lasts}");
    let hours = format!("about {lasts:.1} hours");
    assert!(small.message.contains(&hours), "{}", small.message);
    assert!(
        small.message.contains("16 hours a day"),
        "{}",
        small.message
    );
    assert!(
        small.message.contains("All walls are full."),
        "{}",
        small.message
    );

    // With a charger two hours prove nothing about the second shift, unless the
    // robot has been seen to charge.
    let world = site.world();
    let mut plan = bought(site, "preforms");
    plan.charge_below = Some(0.3);
    let short = run(&[plan], &world, &options(&world, 2.0)).report;
    let unseen = short
        .findings
        .iter()
        .find(|f| f.code == "charging_not_seen");
    assert!(unseen.unwrap().message.contains("16 hours a day"));
    assert!(errors(&short.findings).is_empty(), "{:?}", short.findings);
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
                // Five frames a second are too few to see it brake, so only those count
                // where it goes on moving.
                let goes_on = frames.get(k + 1).is_some_and(|n| {
                    let n = &n.mobiles[i];
                    (n[0] - at[0]).hypot(n[1] - at[1]) > 1e-9
                });
                if went > 1e-9 && goes_on {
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
        // Frames are rounded to a millimetre.
        assert!(closest >= 0.248, "{closest}");
        // The report looks 20 times a second and may not claim more room than this.
        assert!(r.report.closest_person_m.unwrap() <= closest + 0.002);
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
    // Closer than 25 cm to a moving robot is a mistake, with robot, place and time.
    let near = said.iter().find(|f| f.code == "person_very_close").unwrap();
    for words in ["cart no. ", " at x ", " after "] {
        assert!(near.message.contains(words), "{}", near.message);
    }
    // The same hour with working scanners.
    o.faults.clear();
    assert_eq!(run(&plans, &world, &o).report.collisions, 0);
}

/// The MiR250 is not splash-proof, and the test rig is wet. Three of them have to
/// go round each other and the MiR600, more than there is room for.
#[test]
fn detours_keep_out_of_the_splash_zone() {
    let world = WORKSHOP.world();
    let mut o = options(&world, 2.0);
    (o.shared, o.track_s) = (vec![("mir250".to_string(), 3)], [0.0, 7200.0]);
    let mut plans = template_plans(&world, Prefer::Bought);
    for p in plans.iter_mut().filter(|p| p.robot_id == "mir250") {
        p.units = 2;
    }
    let r = run(&plans, &world, &o);
    assert_eq!(r.cast.mobiles.len(), 4);
    for (f, m) in r
        .frames
        .iter()
        .flat_map(|f| f.mobiles.iter().map(move |m| (f, m)))
    {
        assert!(!world.map.is_wet([m[0], m[1]]), "after {} s: {m:?}", f.t_s);
    }
    assert!(!codes(&r.report.findings).contains(&"no_way"));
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
    let stuck = |site: &Site| {
        let world = site.world();
        let mut o = options(&world, 0.75);
        o.faults = vec![Fault::NeverMakeWay];
        let r = run(&template_plans(&world, Prefer::MadeToMeasure), &world, &o).report;
        assert_eq!(
            r.collisions, 0,
            "blocked robots stand still, they do not crash"
        );
        assert!(!r.kept_up);
        r
    };
    let message = |r: &SimReport, code: &str| {
        let said = errors(&r.findings);
        let f = said.iter().find(|f| f.code == code);
        f.unwrap_or_else(|| panic!("no {code}: {said:?}"))
            .message
            .clone()
    };
    // Two carts face each other, and both places are named.
    let r = stuck(&LARGE);
    let said = message(&r, "deadlock");
    assert_eq!(said.matches("stands at x").count(), 2, "{said}");

    // One cart keeps another out. The backlog is blamed on that robot and that
    // place, and nobody is told to buy more carts.
    let r = stuck(&WORKSHOP);
    let said = message(&r, "cannot_keep_up");
    for words in [
        "no. 2 was busy",
        "in each other's way",
        "behind Made-to-measure lift cart no. 1",
    ] {
        assert!(said.contains(words), "{words} is not in: {said}");
    }
    assert!(!said.contains("Use more"), "{said}");
    let kept_out = &r.robots[1];
    assert!(kept_out.blocked > 0.9, "{kept_out:?}");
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
    let flat = said.iter().find(|f| f.code == "battery_flat").unwrap();
    assert!(
        flat.message.contains("Set charge_below and charge_until"),
        "{}",
        flat.message
    );
    assert!(!r.kept_up, "nobody carries preforms any more");
    let behind = said.iter().find(|f| f.code == "cannot_keep_up").unwrap();
    assert!(
        behind.message.contains("no. 1 ran flat"),
        "{}",
        behind.message
    );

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
    plan.charge_below = Some(0.1);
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

#[test]
fn an_idle_robot_does_not_stand_in_the_door() {
    // One cart for two jobs: it stores pallets, and takes others to the door.
    let site = &*BOTTLING;
    let world = site.world();
    let mut o = options(&world, 1.0);
    o.track_s = [0.0, 3600.0];
    let mut plans = ["stack_cases", "store_pallets", "dispatch"].map(|job| bought(site, job));
    plans[1].robot_id = plans[2].robot_id.clone();
    o.shared = vec![(plans[2].robot_id.clone(), 1)];
    let r = run(&plans, &world, &o);
    assert_eq!(r.cast.mobiles.len(), 1);
    // The door is in the wall at x 24. People need the floor in front of it.
    let door = site.layout.layout().door("dispatch_door").unwrap();
    let sides = [door.a[1].min(door.b[1]), door.a[1].max(door.b[1])];
    let (mut came, mut idle, mut longest) = (0, 0, 0);
    for f in &r.frames {
        let [x, y, _, _, _, state] = f.mobiles[0];
        let in_the_way = door.a[0] - x < 2.0 && y > sides[0] && y < sides[1];
        came += usize::from(in_the_way);
        let works = [RobotState::Loading, RobotState::Driving];
        let stands = in_the_way && !works.map(|s| s as u8).contains(&(state as u8));
        idle = if stands { idle + 1 } else { 0 };
        longest = longest.max(idle);
    }
    println!(
        "{} s at the door, {} s of that idle at a time",
        came / 5,
        longest / 5
    );
    assert!(came > 0, "it delivered something");
    assert!(
        longest <= 10 * 5,
        "it stood in the door for {} s",
        longest / 5
    );
}

#[test]
fn a_run_names_the_jobs_that_nobody_wrote_a_program_for() {
    let site = &*BOTTLING;
    let world = site.world();
    let mut own = bought(site, "preforms");
    own.id = "mine-1".to_string();
    let r = run(
        &[own, bought(site, "stack_cases")],
        &world,
        &options(&world, 0.3),
    )
    .report;
    let label = |job: &str| site.job(job).label.clone();
    let said = |code: &str| {
        let f = r.findings.iter().find(|f| f.code == code);
        f.unwrap_or_else(|| panic!("no {code}")).message.clone()
    };
    let standard = said("standard_program");
    assert!(standard.contains(&label("stack_cases")) && !standard.contains(&label("preforms")));
    let without = said("job_without_program");
    assert!(without.contains(&label("store_pallets")) && without.contains(&label("dispatch")));
    assert!(!without.contains(&label("preforms")));
}
