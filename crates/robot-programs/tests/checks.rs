//! Every kind of mistake is caught, under its own code.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::*;
use robot_programs::author::{Prefer, template_plan, template_plans};
use robot_programs::check::{check, has_errors};
use robot_programs::types::{Plan, Severity, Step};

fn go(station: &str) -> Step {
    Step::GoTo {
        station: station.to_string(),
        max_speed_m_s: None,
    }
}

fn wait_for(signal: &str) -> Step {
    Step::WaitFor {
        signal: signal.to_string(),
        timeout_s: 600.0,
    }
}

fn pick(station: &str, height_m: f64) -> Step {
    Step::Pick {
        station: station.to_string(),
        height_m,
    }
}

#[test]
fn the_plain_programs_have_no_mistakes() {
    for site in [&*WORKSHOP, &*BOTTLING, &*LARGE] {
        for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
            let world = site.world();
            let plans = template_plans(&world, prefer);
            assert!(plans.len() >= 4);
            for p in plans {
                let found = check(&p, &world);
                // What the owner has to know or to put up is a word, not a stop.
                let told = ["no_charger", "needs_stand", "arm_needs_guard"];
                assert!(codes(&found).iter().all(|c| told.contains(c)), "{found:?}");
                assert!(!has_errors(&found));
            }
        }
    }
}

/// Breaks a good program in one way and expects exactly one kind of error.
fn breaks(site: &Site, good: &Plan, code: &str, spoil: impl Fn(&mut Plan)) -> String {
    let mut p = good.clone();
    spoil(&mut p);
    let found = check(&p, &site.world());
    let wrong = errors(&found);
    assert!(!wrong.is_empty(), "{code} was not caught");
    assert!(wrong.iter().all(|f| f.code == code), "{code}: {wrong:?}");
    wrong[0].message.clone()
}

#[test]
fn mistakes_in_any_program_are_caught() {
    let site = &*BOTTLING;
    let good = bought(site, "preforms");
    breaks(site, &good, "empty_plan", |p| p.steps.clear());
    breaks(site, &good, "too_many_steps", |p| {
        p.steps = vec![Step::Wait { seconds: 1.0 }; 41];
    });
    breaks(site, &good, "bad_id", |p| p.id = "../x".to_string());
    let said = breaks(site, &good, "unknown_job", |p| {
        p.job_id = "nope".to_string()
    });
    assert!(said.contains("preforms") && said.contains("stack_cases"));
    let said = breaks(site, &good, "unknown_robot", |p| {
        p.robot_id = "r2d2".to_string()
    });
    assert!(said.contains("mir250"), "{said}");
    breaks(site, &good, "job_not_for_robots", |p| {
        p.job_id = "changeover".to_string()
    });
    breaks(site, &good, "wrong_robot_for_job", |p| {
        p.robot_id = "ur20".to_string()
    });
    for bad in [0.0, -5.0, 1e9, f64::NAN, f64::INFINITY] {
        breaks(site, &good, "wait_never_ends", |p| {
            p.steps[1] = Step::WaitFor {
                signal: "load_ready".to_string(),
                timeout_s: bad,
            };
        });
    }
    breaks(site, &good, "wait_never_ends", |p| {
        p.steps.push(Step::Wait { seconds: 1e5 });
    });
}

#[test]
fn mistakes_of_mobile_robots_are_caught() {
    let site = &*BOTTLING;
    let good = bought(site, "preforms");
    // The planner chose this robot for the job, and the job goes from here to there.
    assert_eq!(good.robot_id, "mir250");
    let (from, to) = ("preform_store", "blow_moulder");
    assert_eq!(good.steps[0], go(from));

    for bad in [10.0, f64::NAN, 1e4] {
        breaks(site, &good, "bad_loading_time", |p| {
            p.steps[2] = Step::Load { seconds: bad }
        });
    }
    for bad in [0.0, -1.0, f64::NAN] {
        breaks(site, &good, "bad_speed", |p| {
            p.steps[0] = Step::GoTo {
                station: from.to_string(),
                max_speed_m_s: Some(bad),
            };
        });
    }
    let said = breaks(site, &good, "too_fast", |p| {
        p.steps[3] = Step::GoTo {
            station: to.to_string(),
            max_speed_m_s: Some(2.0),
        };
    });
    assert!(said.contains("2 and the limit is 1.2"), "{said}");
    let said = breaks(site, &good, "unknown_station", |p| {
        p.steps[3] = go("blow_molder")
    });
    assert!(said.contains("blow_moulder"), "{said}");
    breaks(site, &good, "wrong_station", |p| {
        p.steps[3] = go("labeller")
    });
    breaks(site, &good, "unload_without_load", |p| {
        p.steps.remove(2);
    });
    breaks(site, &good, "already_loaded", |p| {
        p.steps.insert(2, Step::Load { seconds: 45.0 });
    });
    breaks(site, &good, "load_left_on_board", |p| {
        p.steps.pop();
    });
    breaks(site, &good, "job_not_done", |p| p.steps.truncate(2));
    breaks(site, &good, "unknown_signal", |p| {
        p.steps[1] = wait_for("bell")
    });
    breaks(site, &good, "wrong_step_for_robot", |p| {
        p.steps.insert(2, pick(from, 1.0))
    });
    breaks(site, &good, "bad_units", |p| p.units = 0);
    breaks(site, &good, "bad_units", |p| p.units = 9);
    breaks(site, &good, "charge_levels_missing", |p| {
        p.charge_below = None
    });
    for (below, until) in [(0.8, 0.3), (0.02, 0.8), (0.3, 1.0), (f64::NAN, 0.8)] {
        breaks(site, &good, "bad_charge_levels", |p| {
            p.charge_below = Some(below);
            p.charge_until = Some(until);
        });
    }
    breaks(site, &good, "figure_missing", |p| {
        p.robot_id = "addverb-flowt-1000".to_string();
        (p.charge_below, p.charge_until) = (None, None);
    });
    breaks(site, &good, "no_charger", |p| {
        p.robot_id = "mir600".to_string()
    });

    // A wait that runs out would start the round again, with the load on board.
    let said = breaks(site, &good, "wait_with_load", |p| {
        p.steps.insert(3, wait_for("load_ready"))
    });
    assert!(said.contains("start again"), "{said}");

    // Without a wait nothing is wrong yet, but it may drive off empty.
    let mut hasty = good.clone();
    hasty.steps.remove(1);
    let found = check(&hasty, &site.world());
    assert_eq!(codes(&found), ["no_wait_before_load"]);
    assert_eq!(found[0].severity, Severity::Warning);
    assert_eq!(found[0].step, Some(1));
}

#[test]
fn robots_keep_away_from_emergency_exits_and_wait_in_no_door() {
    let site = &*BOTTLING;
    let good = bought(site, "dispatch");
    assert_eq!(good.steps[3], go("dispatch_door"));
    let said = breaks(site, &good, "blocks_exit", |p| {
        p.steps.push(go("exit_south"))
    });
    assert!(said.contains("exit_south is an emergency exit"), "{said}");

    // Its own door is fine for unloading, and for nothing else.
    let said = breaks(site, &good, "blocks_exit", |p| {
        p.steps.push(Step::Wait { seconds: 60.0 })
    });
    assert!(said.contains("dispatch_door"), "{said}");
    breaks(site, &good, "blocks_exit", |p| {
        // The round begins where the last one ended: in the door.
        p.steps.swap(0, 1)
    });

    // Nobody has named the doors of a fresh scan yet, so all of them are exits. The
    // door of the job is still allowed.
    let mut layout = site.layout.layout().clone();
    for d in &mut layout.doors {
        d.is_exit = true;
    }
    let scene = site_scan::scene::preset("bottling_plant").unwrap();
    let layout = site_scan::scene::confirm_simulated(layout, &scene).unwrap();
    let world = robot_programs::World::new(&layout, &site.brief, &site.proposal, &site.robots);
    assert!(!has_errors(&check(&good, &world)));

    // Goods that come in through a door: the robot waits before it drives up.
    let mut brief = site.brief.clone();
    let job = brief.jobs.iter_mut().find(|j| j.id == "dispatch").unwrap();
    let robot_planner::types::JobKind::Move { from, to, .. } = &mut job.kind else {
        panic!()
    };
    std::mem::swap(from, to);
    let world = site.world_with(&brief);
    let plan = template_plan(&world, "dispatch", Prefer::Bought).unwrap();
    assert_eq!(plan.steps[1], go("dispatch_door"));
    assert!(
        !has_errors(&check(&plan, &world)),
        "{:?}",
        check(&plan, &world)
    );
}

#[test]
fn a_load_that_needs_a_stand_is_told_for_bought_and_made_robots() {
    let told = |site: &Site, plan: Plan| {
        let found = check(&plan, &site.world());
        let stand = found.iter().find(|f| f.code == "needs_stand");
        stand.map(|f| f.message.clone())
    };
    // The cart is 0.28 m high and needs 2 cm more to drive in.
    let said = told(&BOTTLING, concept(&BOTTLING, "store_pallets")).unwrap();
    assert!(
        said.contains("0.30 m") && said.contains("both ends"),
        "{said}"
    );
    assert!(said.contains("An arm stacks this pallet"), "{said}");
    // The MiR600 is 0.322 m high.
    let said = told(&WORKSHOP, bought(&WORKSHOP, "ship")).unwrap();
    assert!(said.contains("0.34 m"), "{said}");
    // A truck with forks takes pallets off the floor, and a kit is no pallet.
    assert_eq!(told(&BOTTLING, bought(&BOTTLING, "store_pallets")), None);
    assert_eq!(told(&WORKSHOP, concept(&WORKSHOP, "kits")), None);
}

#[test]
fn an_arm_that_is_too_slow_beside_people_says_so_with_both_times() {
    let site = &*BOTTLING;
    for plan in [bought(site, "stack_cases"), concept(site, "stack_cases")] {
        let found = check(&plan, &site.world());
        let slow = found.iter().find(|f| f.code == "arm_needs_guard").unwrap();
        // Five cases a minute.
        assert!(
            slow.message.contains("One comes every 12 s"),
            "{}",
            slow.message
        );
        let at = slow.message.find("takes about ").unwrap() + 12;
        let takes: f64 = slow.message[at..]
            .split(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        // It carries a case more than 1 m there and comes back, so at 0.25 m/s that
        // is more than 8 s before it has lifted anything.
        assert!((15.0..60.0).contains(&takes), "{takes}");
    }
    // Where nobody walks there is nothing to say.
    let mut brief = site.brief.clone();
    brief.people_share_aisles = false;
    let found = check(&concept(site, "stack_cases"), &site.world_with(&brief));
    assert!(!codes(&found).contains(&"arm_needs_guard"));
}

#[test]
fn a_missing_charger_is_told_with_the_real_reason() {
    // The workshop has no wall where a MiR600 could turn in front of a charger.
    let ship = bought(&WORKSHOP, "ship");
    assert_eq!(ship.robot_id, "mir600");
    let found = check(&ship, &WORKSHOP.world());
    let said = &found
        .iter()
        .find(|f| f.code == "no_charger")
        .unwrap()
        .message;
    assert!(said.contains("to turn in front of a charger"), "{said}");
    let said = breaks(&WORKSHOP, &ship, "no_charger", |p| {
        (p.charge_below, p.charge_until) = (Some(0.3), Some(0.8));
    });
    assert!(said.contains("to turn in front of a charger"), "{said}");
    assert!(said.contains("Leave out charge_below"), "{said}");
    // Nobody looked for a place for a robot that the planner did not suggest.
    let said = breaks(
        &BOTTLING,
        &bought(&BOTTLING, "preforms"),
        "no_charger",
        |p| p.robot_id = "mir600".to_string(),
    );
    assert!(said.contains("only for the robots it suggests"), "{said}");
}

#[test]
fn weight_and_gaps_are_told_with_both_figures() {
    // 60 cases of 12.3 kg on a 25 kg pallet are 763 kg. The MiR250 carries 250 kg.
    let heavy = bought(&BOTTLING, "store_pallets");
    let said = breaks(&BOTTLING, &heavy, "too_heavy", |p| {
        p.robot_id = "mir250".to_string()
    });
    assert!(
        said.contains("763.0 kg") && said.contains("250.0 kg"),
        "{said}"
    );

    // Bench 1 stands 1.5 m from the parts rack. An OTTO 100 is too wide for that.
    let kits = bought(&WORKSHOP, "kits");
    let said = breaks(&WORKSHOP, &kits, "gap_too_narrow", |p| {
        p.robot_id = "otto-100".to_string();
        (p.charge_below, p.charge_until) = (None, None);
    });
    let figures: Vec<f64> = said
        .split_whitespace()
        .filter(|w| w.contains('.'))
        .filter_map(|w| w.parse().ok())
        .collect();
    let [have, need] = figures[..] else {
        panic!("{said}")
    };
    assert!(have < need && have <= 1.5, "{said}");

    // A robot that fails a check of the planner is refused with its reason.
    let said = breaks(&BOTTLING, &heavy, "robot_does_not_fit", |p| {
        p.robot_id = "mir1200-pallet-jack".to_string();
        (p.charge_below, p.charge_until) = (None, None);
    });
    assert!(said.contains("otto-lifter"), "{said}");
}

#[test]
fn a_station_nobody_can_reach_is_told() {
    let good = bought(&BOTTLING, "store_pallets");
    let mut p = good.clone();
    // The lifter is far too big for the way between the tanks and the wall.
    p.steps.push(go("raw_tank"));
    let found = check(&p, &BOTTLING.world());
    let wrong = errors(&found);
    assert!(
        wrong
            .iter()
            .all(|f| f.code == "gap_too_narrow" || f.code == "no_way"),
        "{wrong:?}"
    );
    assert!(!wrong.is_empty());
}

#[test]
fn mistakes_of_arms_are_caught() {
    let site = &*BOTTLING;
    let good = concept(site, "stack_cases");
    let (from, pallet) = ("shrink_wrapper", "pallet_spot");
    let Step::Pick { station, height_m } = good.steps[1].clone() else {
        panic!("{good:?}")
    };
    assert_eq!(station, from);
    let put = Step::PlaceOnPallet {
        station: pallet.to_string(),
    };
    assert_eq!(good.steps[2], put);

    let said = breaks(site, &good, "out_of_reach", |p| {
        p.steps[1] = pick(from, 3.5)
    });
    assert!(
        said.contains("3.5") && said.contains(&format!("{height_m:.2}")),
        "{said}"
    );
    breaks(site, &good, "out_of_reach", |p| {
        p.steps[1] = pick(from, f64::NAN)
    });
    for (off, says) in [
        (-0.1, "press into the goods"),
        // 3 cm too low once passed.
        (-0.03, "press into the goods"),
        (-0.006, "press into the goods"),
        (0.012, "hold nothing"),
    ] {
        let said = breaks(site, &good, "wrong_height", |p| {
            p.steps[1] = pick(from, height_m + off)
        });
        assert!(
            said.contains(says) && said.contains(&format!("Use {height_m:.3}")),
            "{off}: {said}"
        );
    }
    for off in [-0.005, 0.0, 0.009] {
        let mut near = good.clone();
        near.steps[1] = pick(from, height_m + off);
        assert!(!has_errors(&check(&near, &site.world())), "{off}");
    }
    breaks(site, &good, "wait_with_load", |p| {
        p.steps.insert(2, wait_for("case_ready"))
    });
    breaks(site, &good, "wrong_station", |p| {
        p.steps[1] = pick("labeller", height_m)
    });
    breaks(site, &good, "wrong_station", |p| {
        p.steps[2] = Step::PlaceOnPallet {
            station: "pallet_store".to_string(),
        };
    });
    breaks(site, &good, "wrong_step_for_job", |p| {
        p.steps[2] = Step::PlaceAt {
            station: pallet.to_string(),
            height_m: 0.5,
        };
    });
    breaks(site, &good, "place_before_pick", |p| {
        p.steps.push(put.clone())
    });
    breaks(site, &good, "already_holding", |p| {
        p.steps.insert(1, pick(from, height_m))
    });
    breaks(site, &good, "item_left_in_gripper", |p| {
        p.steps.pop();
    });
    breaks(site, &good, "wrong_step_for_robot", |p| {
        p.steps.push(go(pallet))
    });
    breaks(site, &good, "unknown_signal", |p| {
        p.steps[0] = wait_for("pallet_full")
    });
    breaks(site, &good, "bad_units", |p| p.units = 2);
    breaks(site, &good, "job_not_done", |p| p.steps.truncate(1));

    let mut odd = good.clone();
    (odd.charge_below, odd.charge_until) = (Some(0.3), Some(0.8));
    let found = check(&odd, &site.world());
    assert_eq!(codes(&found), ["arm_has_no_battery", "arm_needs_guard"]);
    let mut hasty = good;
    hasty.steps.remove(0);
    let found = check(&hasty, &site.world());
    assert_eq!(codes(&found), ["no_wait_before_pick", "arm_needs_guard"]);

    let tend = bought(&WORKSHOP, "leak_test");
    breaks(&WORKSHOP, &tend, "no_place_for_arm", |p| {
        p.robot_id = "abb-irb-460".to_string()
    });
    // Taking the finished item off is only half of the round.
    breaks(&WORKSHOP, &tend, "job_not_done", |p| p.steps.truncate(3));
}
