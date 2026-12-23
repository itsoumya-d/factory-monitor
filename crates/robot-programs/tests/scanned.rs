//! The same shifts on halls as the cameras see them, planned with the whole
//! catalogue. A scan shows edges a few centimetres off, and robots have to live
//! with that.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::*;
use robot_planner::catalogue::catalogue;
use robot_planner::demo::brief_for;
use robot_planner::propose;
use robot_programs::author::{Prefer, template_plans};
use robot_programs::sim::SimOptions;
use robot_programs::types::SimReport;
use site_scan::extract::{ScanOptions, reconstruct};
use site_scan::scene::{NoiseModel, apply_labels, preset, render_depth};
use site_scan::session::{Answer, ConfirmedLayout, ScanSession};

/// What the owner gets: noisy cameras that read 13 % too large, and two lengths of
/// the hall measured with a tape.
fn scan(name: &str, seed: u64) -> ConfirmedLayout {
    let scene = preset(name).unwrap();
    let noise = NoiseModel {
        rel_sigma: 0.015,
        scale_bias: 1.13,
        hole_rate: 0.03,
        seed,
    };
    let cameras = scene.cameras.iter();
    let views: Vec<_> = cameras.map(|c| render_depth(&scene, c, &noise)).collect();
    let options = ScanOptions {
        site: scene.name.clone(),
        ..ScanOptions::default()
    };
    let mut layout = reconstruct(&views, &options).unwrap();
    apply_labels(&mut layout, &scene);
    let mut session = ScanSession::new(layout, 0.15);
    for (id, metres) in [
        ("room:length", scene.size[0]),
        ("room:width", scene.size[1]),
    ] {
        session.answer(id, Answer::Measured(metres)).unwrap();
    }
    session.finalise().unwrap()
}

fn site(name: &str, seed: u64) -> Site {
    let (layout, brief) = (scan(name, seed), brief_for(name).unwrap());
    let robots = catalogue().unwrap();
    Site {
        proposal: propose(&layout, &brief, &robots),
        layout,
        brief,
        robots,
    }
}

/// Runs the standard programs and says what must never happen.
fn shift(site: &Site, prefer: Prefer, hours: f64, seed: u64) -> SimReport {
    let world = site.world();
    let options = SimOptions {
        hours,
        seed,
        track_s: [0.0, 0.0],
        ..SimOptions::for_world(&world)
    };
    let r = run(&template_plans(&world, prefer), &world, &options).report;
    println!(
        "{} {prefer:?} {hours} h, people {seed}: collisions {}, closest {:.3} m, stops {}, trips {}, kept up {}, lowest battery {:.2}",
        site.brief.site,
        r.collisions,
        r.closest_person_m.unwrap_or(f64::NAN),
        r.protective_stops,
        r.trips_done,
        r.kept_up,
        r.lowest_battery.unwrap_or(f64::NAN)
    );
    assert_eq!(r.collisions, 0, "{:?}", errors(&r.findings));
    assert!(r.closest_person_m.is_none_or(|m| m >= 0.25));
    assert!(r.kept_up, "{:?}", errors(&r.findings));
    assert!(errors(&r.findings).is_empty(), "{:?}", r.findings);
    r
}

#[test]
fn scanned_halls_are_as_safe_as_true_ones() {
    for name in ["workshop", "bottling_plant"] {
        let site = site(name, 7);
        for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
            for seed in 1..=2 {
                shift(&site, prefer, 1.0, seed);
            }
        }
    }
}

/// The run that once hit a pallet wrapper: 15 minutes with three trucks of 2.84 m in
/// the scanned plant. The plan stopped them as if they were as long as they are wide.
#[test]
fn long_trucks_touch_nothing_in_the_scanned_plant() {
    let site = site("large_plant", 7);
    for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
        shift(&site, prefer, 0.25, 1);
    }
}

/// The shipping cart waits for its pallet on the way to the only charger. Two other
/// carts once waited behind it for hours, and nobody thought of going round it.
#[test]
fn a_cart_goes_round_another_one_to_its_charger() {
    let r = shift(&site("workshop", 7), Prefer::MadeToMeasure, 8.0, 1);
    assert!(r.charge_visits > 2, "{}", r.charge_visits);
}

/// Every hall, many scans and crowds. Run it after a change to the planner or the
/// simulator with `cargo test -p robot-programs --test scanned -- --ignored`.
#[test]
#[ignore = "takes about ten minutes"]
fn many_scans_and_crowds_pass() {
    for name in ["workshop", "bottling_plant", "large_plant"] {
        for scan in 1..=7 {
            let site = site(name, scan);
            for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
                for seed in 1..=3 {
                    shift(&site, prefer, 2.0, seed);
                }
            }
        }
    }
}

/// All the hours a site runs in a day, so every robot has to charge.
#[test]
#[ignore = "takes about ten minutes"]
fn whole_days_pass_on_scanned_halls() {
    for (name, hours, scans) in [
        ("workshop", 8.0, 1..=14),
        ("bottling_plant", 16.0, 1..=7),
        ("large_plant", 24.0, 1..=2),
    ] {
        for scan in scans {
            let site = site(name, scan);
            for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
                shift(&site, prefer, hours, 1);
            }
        }
    }
}
