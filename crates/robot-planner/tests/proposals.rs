//! Proposals on the simulated scenes and on small floors built for one question.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::OnceLock;

use robot_planner::cell::{arm_cell, foot, items_per_pallet, layer_pattern};
use robot_planner::chargers::{clear_area, gate, parking_area, way_in};
use robot_planner::demo::{CASE_12_X_1_L, PALLET_M, brief_for};
use robot_planner::fit::{Site, candidates, lane_need, loaded_length_m};
use robot_planner::kinematics::{arm_cycle, fk, ik, link_poses, to_world};
use robot_planner::lift_cart::{cart_length_m, concept_lane_need};
use robot_planner::propose;
use robot_planner::route::{Passage, RouteError, RouteMap, WET_ZONE_M};
use robot_planner::testdata::robots;
use robot_planner::types::{
    Assignment, Candidate, Check, Job, JobKind, Load, Proposal, Route, SiteBrief, Verdict,
};
use site_scan::extract::{ScanOptions, reconstruct};
use site_scan::scene::{
    NoiseModel, PRESETS, Scene, SceneBox, apply_labels, confirm_simulated, preset, render_depth,
    truth_layout,
};
use site_scan::session::{Answer, ConfirmedLayout, ScanSession};
use site_scan::types::{Cell, Obb, Rect, StationKind};

fn confirmed(name: &str) -> ConfirmedLayout {
    let scene = preset(name).unwrap();
    confirm_simulated(truth_layout(&scene), &scene).unwrap()
}

type Planned = (ConfirmedLayout, SiteBrief, Proposal);

/// The three scenes, planned once for all tests.
fn plan(name: &str) -> &'static Planned {
    static PLANS: [OnceLock<Planned>; 3] = [const { OnceLock::new() }; 3];
    let i = PRESETS.iter().position(|p| *p == name).unwrap();
    PLANS[i].get_or_init(|| {
        let layout = confirmed(name);
        let brief = brief_for(name).unwrap();
        let proposal = propose(&layout, &brief, &robots());
        (layout, brief, proposal)
    })
}

/// A scene as noisy cameras see it, with two lengths of the hall taped.
fn scanned(name: &str, seed: u64) -> ConfirmedLayout {
    let scene = preset(name).unwrap();
    let noise = NoiseModel {
        rel_sigma: 0.015,
        scale_bias: 1.13,
        hole_rate: 0.03,
        seed,
    };
    let views: Vec<_> = scene
        .cameras
        .iter()
        .map(|c| render_depth(&scene, c, &noise))
        .collect();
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

fn scanned_plan(name: &str, seed: u64) -> Planned {
    let (layout, brief) = (scanned(name, seed), brief_for(name).unwrap());
    let p = propose(&layout, &brief, &robots());
    (layout, brief, p)
}

/// Plan of the workshop as one set of noisy pictures shows it.
fn scanned_workshop() -> &'static Planned {
    static PLAN: OnceLock<Planned> = OnceLock::new();
    PLAN.get_or_init(|| scanned_plan("workshop", 3))
}

/// Way of the robot a job got, or of the made-to-measure cart instead of it, and
/// its length and width with its load on.
fn driven<'a>(a: &'a Assignment, brief: &SiteBrief, cart: bool) -> Option<(&'a Route, [f64; 2])> {
    let job = brief.jobs.iter().find(|j| j.id == a.job_id)?;
    let JobKind::Move { load, .. } = &job.kind else {
        return None;
    };
    let (route, [long, wide]) = match a.chosen.as_ref().filter(|_| !cart) {
        Some(id) => {
            let all = robots();
            let r = all.iter().find(|r| r.id == *id)?;
            (&a.route, [r.footprint_l_mm? / 1e3, r.footprint_w_mm? / 1e3])
        }
        None => {
            let e = a.concept.as_ref()?.envelope_m;
            (&a.concept_route, [e[0], e[1]])
        }
    };
    let (a, b) = (load.size_m[0], load.size_m[1]);
    let size = [long.max(a.max(b)), wide.max(a.min(b))];
    Some((route.as_ref()?, size))
}

/// Floor a robot takes up when it stands at the first or the last point of a route.
fn docked(points: &[[f64; 2]], [long, wide]: [f64; 2]) -> [Obb; 2] {
    let n = points.len();
    [(points[0], points[1]), (points[n - 1], points[n - 2])].map(|(stop, lane)| Obb {
        center: stop,
        half: [long / 2.0, wide / 2.0],
        yaw: (stop[1] - lane[1]).atan2(stop[0] - lane[0]),
    })
}

fn candidate<'a>(p: &'a Proposal, job: &str, robot: &str) -> &'a Candidate {
    let a = p.assignments.iter().find(|a| a.job_id == job).unwrap();
    a.candidates.iter().find(|c| c.robot_id == robot).unwrap()
}

fn check<'a>(c: &'a Candidate, name: &str) -> &'a Check {
    c.checks.iter().find(|k| k.name == name).unwrap()
}

/// Points all over a rectangle, corners included.
fn points_in(o: &Obb) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    for i in 0..=40 {
        for j in 0..=40 {
            out.push(o.at(
                o.half[0] * (f64::from(i) / 20.0 - 1.0),
                o.half[1] * (f64::from(j) / 20.0 - 1.0),
            ));
        }
    }
    out
}

fn gap_between(a: &Obb, b: &Obb) -> f64 {
    points_in(a)
        .iter()
        .flat_map(|p| {
            b.corners()
                .into_iter()
                .zip(b.corners().into_iter().cycle().skip(1))
                .map(|(c, d)| {
                    let (vx, vy) = (d[0] - c[0], d[1] - c[1]);
                    let t = ((p[0] - c[0]) * vx + (p[1] - c[1]) * vy) / (vx * vx + vy * vy);
                    let t = t.clamp(0.0, 1.0);
                    (p[0] - c[0] - t * vx).hypot(p[1] - c[1] - t * vy)
                })
                .collect::<Vec<_>>()
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn every_scene_gets_a_full_proposal_that_never_claims_everything() {
    let mut shares = Vec::new();
    for name in PRESETS {
        let (layout, brief, p) = plan(name);
        assert_eq!(p.assignments.len(), brief.jobs.len());
        assert_eq!(p.provenance, layout.layout().provenance);
        assert!(
            p.automated_share > 0.0 && p.automated_share < 0.78,
            "{name}"
        );
        // What machines take over and what people keep adds up to all the work.
        let all: f64 = brief.jobs.iter().map(|j| j.labour_min_per_shift).sum();
        let kept: f64 = p.stays_human.iter().map(|h| h.labour_min_per_shift).sum();
        assert!(
            (kept + p.automated_share * all - all).abs() < 1e-6,
            "{name}"
        );
        for (job, a) in brief.jobs.iter().zip(&p.assignments) {
            assert!(!a.note.is_empty());
            if matches!(job.kind, JobKind::HumanOnly { .. }) {
                assert_eq!((a.units, a.automatable), (0, 0.0));
                assert!(p.stays_human.iter().any(|h| h.label == job.label));
            }
        }
        for a in &p.assumptions {
            let known = a.source.starts_with("https://")
                || a.source == "assumption"
                || a.source == "the brief for this site";
            assert!(known && !a.name.is_empty() && !a.value.is_empty(), "{a:?}");
        }
        shares.push(p.automated_share);
        if name == "bottling_plant" {
            assert_eq!(*p, propose(layout, brief, &robots()), "not repeatable");
        }
    }
    // Hand assembly keeps the workshop mostly manual; stacking drives the plants.
    assert!(
        shares[0] < 0.25 && shares[1] > 0.4 && shares[2] > 0.4,
        "{shares:?}"
    );
}

#[test]
fn a_robot_is_only_chosen_when_every_check_passes() {
    for name in PRESETS {
        let (_, _, p) = plan(name);
        for a in &p.assignments {
            if let Some(id) = &a.chosen {
                let c = a.candidates.iter().find(|c| c.robot_id == *id).unwrap();
                assert!(c.checks.iter().all(|k| k.verdict == Verdict::Pass));
            }
            for c in &a.candidates {
                for k in &c.checks {
                    // A missing figure is never a pass, and a pass is a real one.
                    if k.have.is_none() {
                        assert_ne!(k.verdict, Verdict::Pass, "{} {}", c.name, k.name);
                    }
                    if let (Verdict::Pass, Some(have)) = (k.verdict, k.have) {
                        assert!(have >= k.need - 1e-9, "{} {k:?}", c.name);
                    }
                    if k.verdict == Verdict::Unknown {
                        let why = k.why.to_lowercase();
                        assert!(why.contains("ask") || why.contains("measure"), "{k:?}");
                    }
                }
                if c.robot_id.contains("digit") {
                    assert_eq!(c.verdict, Verdict::Fail);
                }
            }
        }
    }
}

#[test]
fn the_gripper_rules_out_a_twelve_kilo_arm_for_full_cases() {
    let (_, _, p) = plan("bottling_plant");
    let c = candidate(p, "stack_cases", "ur12e");
    let k = check(c, "Payload with gripper");
    assert_eq!(k.verdict, Verdict::Fail);
    // The case alone would pass: 12.3 against 12.5 kg.
    assert!((k.need - 16.26).abs() < 0.01 && k.have == Some(12.5));
    let a = p
        .assignments
        .iter()
        .find(|a| a.job_id == "stack_cases")
        .unwrap();
    assert_eq!(a.chosen.as_deref(), Some("ur20"));
}

#[test]
fn a_one_percent_slope_rules_out_the_pallet_jack() {
    let (_, _, p) = plan("bottling_plant");
    let k = check(
        candidate(p, "store_pallets", "mir1200-pallet-jack"),
        "Slope",
    );
    assert_eq!((k.verdict, k.need, k.have), (Verdict::Fail, 1.0, Some(0.0)));
    // On a level floor the same robot has no slope check to fail.
    let layout = confirmed("bottling_plant");
    let mut brief = brief_for("bottling_plant").unwrap();
    brief.floor_slope_pct = 0.0;
    let p = propose(&layout, &brief, &robots());
    let c = candidate(&p, "store_pallets", "mir1200-pallet-jack");
    assert_eq!(c.verdict, Verdict::Pass, "{c:?}");
}

#[test]
fn the_big_lift_truck_does_not_fit_the_workshop() {
    let (_, brief, p) = plan("workshop");
    for job in &brief.jobs {
        if matches!(job.kind, JobKind::Move { .. }) {
            let c = candidate(p, &job.id, "otto-lifter");
            assert_eq!(c.verdict, Verdict::Fail, "{} {c:?}", job.id);
            assert_eq!(c.units, None);
        }
    }
}

/// Two rooms with a machine in each, joined by one opening of `gap_m`.
fn two_rooms(gap_m: f64) -> Scene {
    let solid = |id: &str, kind, r: [f64; 4], height_m| SceneBox {
        id: id.to_string(),
        label: id.replace('_', " "),
        kind,
        footprint: Rect {
            min: [r[0], r[1]],
            max: [r[2], r[3]],
        }
        .into(),
        height_m,
        work_height_m: Some(0.9),
        stage: None,
    };
    let half = gap_m / 2.0;
    Scene {
        name: "two_rooms".to_string(),
        size: [16.0, 10.0],
        roof_m: 5.0,
        boxes: vec![
            solid("left", StationKind::Machine, [1.0, 4.0, 3.0, 6.0], 2.0),
            solid("right", StationKind::Machine, [13.0, 4.0, 15.0, 6.0], 2.0),
            solid(
                "north_block",
                StationKind::Machine,
                [7.5, 5.0 + half, 8.5, 10.0],
                3.0,
            ),
            solid(
                "south_block",
                StationKind::Machine,
                [7.5, 0.0, 8.5, 5.0 - half],
                3.0,
            ),
        ],
        zones: Vec::new(),
        doors: Vec::new(),
        overheads: Vec::new(),
        cameras: Vec::new(),
    }
}

fn carry_job() -> Job {
    Job {
        id: "carry".to_string(),
        label: "Carry totes".to_string(),
        kind: JobKind::Move {
            from: "left".to_string(),
            to: "right".to_string(),
            load: Load {
                mass_kg: 15.0,
                size_m: [0.6, 0.4, 0.3],
            },
            trips_per_h: 6.0,
        },
        labour_min_per_shift: 60.0,
    }
}

fn small_brief(people: bool) -> SiteBrief {
    SiteBrief {
        site: "two_rooms".to_string(),
        shift_h: 8.0,
        shifts_per_day: 1.0,
        people_share_aisles: people,
        floor_slope_pct: 0.0,
        access_points: Vec::new(),
        jobs: vec![carry_job()],
    }
}

fn two_rooms_with(gap_m: f64) -> ConfirmedLayout {
    let scene = two_rooms(gap_m);
    confirm_simulated(truth_layout(&scene), &scene).unwrap()
}

#[test]
fn a_ninety_centimetre_gap_stops_a_mir250_among_people() {
    let verdict = |gap_m: f64| {
        let layout = two_rooms_with(gap_m);
        let p = propose(&layout, &small_brief(true), &robots());
        let c = candidate(&p, "carry", "mir250");
        let lower = layout.gap_width_lower("north_block~south_block").unwrap();
        (check(c, "Aisle width").clone(), c.verdict, lower, p)
    };
    let (k, all, lower, p) = verdict(0.9);
    assert_eq!((k.verdict, all), (Verdict::Fail, Verdict::Fail));
    // The maker's own least width is 0.90 m, and the gap is only sure to be 0.8 m.
    assert_eq!(k.need, 0.9);
    assert!(
        k.have.unwrap() <= lower + 1e-6 && lower < 0.9,
        "{k:?} {lower}"
    );
    assert!(k.why.contains("north block"), "names the place: {}", k.why);
    // Even a made-to-measure cart needs 0.82 m, so the scan alone is not enough.
    assert_eq!(p.assignments[0].units, 0);
    assert!(
        p.assignments[0].note.contains("0.82 m"),
        "{}",
        p.assignments[0].note
    );

    // Once the owner puts a tape across the gap, a narrow cart is possible.
    let scene = two_rooms(0.9);
    let mut session = ScanSession::new(truth_layout(&scene), 0.15);
    for (id, metres) in [
        ("room:length", 16.0),
        ("room:width", 10.0),
        ("gap:north_block~south_block:width", 0.9),
    ] {
        session.answer(id, Answer::Measured(metres)).unwrap();
    }
    let taped = session.finalise().unwrap();
    let lower = taped.gap_width_lower("north_block~south_block").unwrap();
    let p = propose(&taped, &small_brief(true), &robots());
    let a = &p.assignments[0];
    let cart = a.concept.as_ref().unwrap();
    assert!(cart.envelope_m[1] + 0.32 <= lower + 1e-6);
    let route = a.route.as_ref().unwrap();
    assert_eq!(
        route.narrowest_gap.as_deref(),
        Some("north_block~south_block")
    );
    assert!(route.min_width_m <= lower + 1e-6, "{route:?} {lower}");

    let (k, _, lower, p) = verdict(1.3);
    assert_eq!(p.assignments[0].chosen.as_deref(), Some("mir250"));
    assert!(p.assignments[0].note.contains("slow zone"));
    assert_eq!(k.verdict, Verdict::Pass);
    assert!(k.why.contains("slow zone") && k.have.unwrap() <= lower + 1e-6);

    // 0.58 m of robot and 0.5 m on each side make 1.58 m.
    let (k, _, lower, p) = verdict(1.8);
    assert!(!p.assignments[0].note.contains("slow zone"));
    assert_eq!(k.verdict, Verdict::Pass);
    assert!(
        !k.why.contains("slow zone") && (k.need - 1.58).abs() < 1e-9,
        "{k:?}"
    );
    assert!(k.have.unwrap() <= lower + 1e-6);
}

#[test]
fn a_slow_zone_costs_time() {
    let trips = |gap_m: f64| {
        let p = propose(&two_rooms_with(gap_m), &small_brief(true), &robots());
        check(candidate(&p, "carry", "mir250"), "Keeps up")
            .have
            .unwrap()
    };
    assert!(trips(1.3) < trips(3.0));
}

#[test]
fn routes_go_round_floor_that_nobody_saw() {
    let scene = two_rooms(4.0);
    let mut layout = truth_layout(&scene);
    // The camera missed a strip across the opening, with 1.2 m left at the top.
    let grid = layout.grid.clone();
    for iy in 0..grid.ny {
        for ix in 0..grid.nx {
            let [x, y] = grid.center(ix, iy);
            if (7.8..8.2).contains(&x) && (3.0..5.8).contains(&y) {
                layout.grid.cells[iy * grid.nx + ix] = Cell::Unknown;
            }
        }
    }
    let partly = confirm_simulated(layout.clone(), &scene).unwrap();
    let map = RouteMap::new(&partly);
    let route = map.route("left", "right", &Passage::new(0.8, 0.6)).unwrap();
    let grid = &partly.layout().grid;
    for w in route.points.windows(2) {
        for i in 0..=200 {
            let t = f64::from(i) / 200.0;
            let p = [
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ];
            assert_eq!(grid.at(p), Cell::Free, "{p:?}");
        }
    }
    assert!(
        route.points.iter().any(|p| p[1] > 5.8),
        "{:?}",
        route.points
    );
    assert!(route.min_width_m <= 1.2);
    match map.route("left", "right", &Passage::new(1.5, 0.6)) {
        Err(RouteError::TooNarrow { need_m, have_m, .. }) => {
            assert!(need_m == 1.5 && have_m > 0.9 && have_m <= 1.2, "{have_m}");
        }
        other => panic!("{other:?}"),
    }

    // With the whole opening unseen there is no way at all.
    for iy in 0..grid.ny {
        for ix in 0..grid.nx {
            let [x, y] = grid.center(ix, iy);
            if (7.8..8.2).contains(&x) && (2.9..7.1).contains(&y) {
                layout.grid.cells[iy * grid.nx + ix] = Cell::Unknown;
            }
        }
    }
    let blind = confirm_simulated(layout, &scene).unwrap();
    assert!(matches!(
        RouteMap::new(&blind).route("left", "right", &Passage::new(0.8, 0.6)),
        Err(RouteError::NoWay { .. })
    ));
    let p = propose(&blind, &small_brief(true), &robots());
    let a = &p.assignments[0];
    assert!(a.chosen.is_none() && a.concept.is_none() && a.units == 0);
    assert_eq!(p.automated_share, 0.0);
    assert!(p.warnings.iter().any(|w| w.contains("no robot fits")));
}

#[test]
fn a_wide_way_wins_over_a_slightly_shorter_squeeze() {
    // A 1 m opening straight ahead and a 3 m one a little to the side.
    let mut scene = two_rooms(1.0);
    scene.boxes[2].footprint = Rect {
        min: [7.5, 5.5],
        max: [8.5, 6.0],
    }
    .into();
    scene.boxes[0].footprint.center[1] = 6.0;
    scene.boxes[1].footprint.center[1] = 6.0;
    let layout = confirm_simulated(truth_layout(&scene), &scene).unwrap();
    let route = RouteMap::new(&layout)
        .route("left", "right", &Passage::new(0.7, 0.6))
        .unwrap();
    assert!(route.min_width_m > 1.5, "{route:?}");
    assert!(route.points.iter().all(|p| p[1] > 5.0));
}

#[test]
fn a_station_that_nobody_confirmed_is_named_and_not_planned() {
    let layout = confirmed("bottling_plant");
    let mut brief = brief_for("bottling_plant").unwrap();
    brief.jobs.truncate(3);
    if let JobKind::Palletise { pick_station, .. } = &mut brief.jobs[1].kind {
        *pick_station = "second_wrapper".to_string();
    }
    let p = propose(&layout, &brief, &robots());
    let a = &p.assignments[1];
    assert_eq!((a.units, a.automatable), (0, 0.0));
    assert!(a.note.contains("second_wrapper"), "{}", a.note);
    assert!(p.assignments[0].units > 0 && p.assignments[2].units > 0);
}

#[test]
fn unknown_places_are_named() {
    let map = RouteMap::new(&two_rooms_with(3.0));
    let e = map
        .route("left", "moon", &Passage::new(0.8, 0.6))
        .unwrap_err();
    assert_eq!(e, RouteError::UnknownPlace("moon".to_string()));
}

#[test]
fn robots_that_cannot_stand_water_keep_away_from_wet_machines() {
    let mut scene = two_rooms(1.8);
    let layout = |scene: &Scene| confirm_simulated(truth_layout(scene), scene).unwrap();
    let splash = |layout: &ConfirmedLayout, robot: &str| {
        let brief = small_brief(false);
        let map = RouteMap::new(layout);
        let site = Site {
            layout,
            brief: &brief,
            map: &map,
        };
        let all = candidates(&brief.jobs[0], &robots(), &site);
        let c = all.into_iter().find(|c| c.robot_id == robot).unwrap();
        c.checks.into_iter().find(|k| k.name == "Splash protection")
    };
    assert_eq!(splash(&layout(&scene), "mir250"), None);
    scene.boxes[2].kind = StationKind::WetMachine;
    let wet = layout(&scene);
    let k = splash(&wet, "mir250").unwrap();
    assert_eq!(
        (k.verdict, k.need, k.have),
        (Verdict::Fail, 54.0, Some(21.0))
    );
    // The maker of this one gives no rating at all.
    assert_eq!(splash(&wet, "pudu-t300").unwrap().verdict, Verdict::Unknown);
    // In the bottling plant the same robot finds a dry way.
    let (plant, _, p) = plan("bottling_plant");
    let a = &p.assignments[0];
    assert_eq!(a.chosen.as_deref(), Some("mir250"));
    let wet: Vec<_> = plant
        .layout()
        .stations
        .iter()
        .filter(|s| s.kind == StationKind::WetMachine)
        .collect();
    for point in &a.route.as_ref().unwrap().points {
        for s in &wet {
            let spot = Obb {
                center: *point,
                half: [0.001; 2],
                yaw: 0.0,
            };
            assert!(gap_between(&spot, &s.footprint) > WET_ZONE_M - 0.1);
        }
    }
}

/// On the true map and on a scanned one, where edges stick out by a few centimetres.
#[test]
fn robots_pull_in_and_turn_without_touching_anything() {
    let halls: Vec<&Planned> = PRESETS.iter().map(|n| plan(n)).collect();
    let seen = halls.into_iter().chain([scanned_workshop()]).map(pulls_in);
    assert!(seen.sum::<u32>() >= 25);
}

/// The same on many scans of every hall. The program tests drive in one scan of the
/// large plant each time.
#[test]
#[ignore = "takes a few minutes"]
fn robots_pull_in_and_turn_on_many_scans() {
    for name in PRESETS {
        for seed in 1..=7 {
            assert!(pulls_in(&scanned_plan(name, seed)) >= 4, "{name} {seed}");
        }
    }
}

/// Checks both ends of every way, and says how many there were.
fn pulls_in((layout, brief, p): &Planned) -> u32 {
    let mut seen = 0;
    let l = layout.layout();
    let all = p.assignments.iter().flat_map(|a| {
        let both = [false, true].into_iter();
        both.filter_map(move |cart| Some((a, driven(a, brief, cart)?)))
    });
    for (a, (route, size)) in all {
        seen += 1;
        for body in docked(&route.points, size) {
            for q in points_in(&body) {
                assert_ne!(l.grid.at(q), Cell::Occupied, "{} stands in {q:?}", a.job_id);
            }
            for s in &l.stations {
                let inside = points_in(&body).iter().any(|q| s.footprint.contains(*q));
                assert!(!inside, "{} stands inside {}", a.job_id, s.id);
            }
        }
        let turns = size[0].hypot(size[1]) / 2.0;
        for end in [route.points[1], route.points[route.points.len() - 2]] {
            for i in 0..360 {
                let (s, c) = f64::from(i).to_radians().sin_cos();
                let q = [end[0] + turns * c, end[1] + turns * s];
                assert_ne!(
                    l.grid.at(q),
                    Cell::Occupied,
                    "{} turns into {q:?}",
                    a.job_id
                );
            }
        }
    }
    seen
}

#[test]
fn robots_on_different_jobs_load_side_by_side() {
    for (name, cart) in [
        ("bottling_plant", false),
        ("large_plant", false),
        ("bottling_plant", true),
        ("large_plant", true),
    ] {
        let (_, brief, p) = plan(name);
        let stands: Vec<(&str, Obb)> = p
            .assignments
            .iter()
            .filter_map(|a| Some((a.job_id.as_str(), driven(a, brief, cart)?)))
            .flat_map(|(job, (route, size))| docked(&route.points, size).map(|e| (job, e)))
            .collect();
        for (i, (job, a)) in stands.iter().enumerate() {
            for (other, b) in &stands[..i] {
                let gap = gap_between(a, b);
                assert!(job == other || gap >= 0.29, "{job} and {other}: {gap:.2} m");
            }
        }
    }
}

#[test]
fn the_length_of_a_robot_counts_where_it_stops_and_where_it_turns() {
    let map = RouteMap::new(&two_rooms_with(3.0));
    let lane = Passage::new(0.8, 0.6);
    // The machine on the left ends at x 3.0. The nose stops 5 cm in front of it,
    // give or take one square of the map.
    for long in [1.0, 2.0] {
        let route = map.route("left", "right", &lane.with_length(long)).unwrap();
        let nose = route.points[0][0] - long / 2.0;
        assert!((3.0..=3.15).contains(&nose), "{long}: {nose}");
    }
    // Between machine and wall there are 4.5 m. A robot of 5 m drives through every
    // gap here and cannot turn round.
    match map.route("left", "right", &lane.with_length(5.0)) {
        Err(RouteError::TooNarrow {
            need_m,
            have_m,
            place,
        }) => {
            assert!((need_m - 5.0_f64.hypot(0.6)).abs() < 1e-9);
            // 4.5 m between the machine and the block, a little more beside them.
            assert!((4.3..need_m).contains(&have_m), "{have_m}");
            assert!(place.unwrap().contains("turn in front of left"));
        }
        other => panic!("{other:?}"),
    }
}

/// Bought robots and the made-to-measure ones offered beside them.
#[test]
fn every_mobile_robot_has_a_charger_it_can_reach_or_a_reason() {
    let (mut with, mut without) = (0, 0);
    let halls = PRESETS.iter().map(|name| (*name, plan(name)));
    for (name, (layout, brief, p)) in halls.chain([("scan", scanned_workshop())]) {
        let map = RouteMap::for_proposal(layout, p);
        for (job, a) in brief.jobs.iter().zip(&p.assignments) {
            let JobKind::Move { load, .. } = &job.kind else {
                continue;
            };
            let people = brief.people_share_aisles;
            let all = robots();
            let bought = a.chosen.as_ref().map(|id| {
                let r = all.iter().find(|r| r.id == *id).unwrap();
                let size = [
                    r.footprint_l_mm.unwrap() / 1e3,
                    r.footprint_w_mm.unwrap() / 1e3,
                ];
                let need = lane_need(r, load, people).unwrap();
                (id, size, need.passages(loaded_length_m(r, load), false))
            });
            let cart = a.concept.as_ref().map(|c| {
                let need = concept_lane_need(c, load, people);
                let size = [c.envelope_m[0], c.envelope_m[1]];
                (&c.id, size, need.passages(cart_length_m(load), false))
            });
            for (id, size, lanes) in bought.into_iter().chain(cart) {
                let mut mine = p
                    .chargers
                    .iter()
                    .filter(|c| c.serves.contains(id))
                    .peekable();
                if mine.peek().is_none() {
                    let n = p.no_charger.iter().find(|n| n.robot_id == *id);
                    assert!(
                        n.is_some_and(|n| n.why.len() > 30),
                        "{name} {id} has no reason"
                    );
                    without += 1;
                    continue;
                }
                for c in mine {
                    with += 1;
                    let way = way_in(&map, c, size).expect("room to turn");
                    let turns = size[0].hypot(size[1]) / 2.0;
                    for i in 0..360 {
                        let (s, co) = f64::from(i).to_radians().sin_cos();
                        let q = [way[0][0] + turns * co, way[0][1] + turns * s];
                        assert_eq!(layout.layout().grid.at(q), Cell::Free, "{name} {id}");
                    }
                    let is_cart = a.concept.as_ref().is_some_and(|cart| cart.id == *id);
                    let route = if is_cart { &a.concept_route } else { &a.route };
                    let points = &route.as_ref().unwrap().points;
                    for end in [points[1], points[points.len() - 2]] {
                        for [from, to] in [[end, way[0]], [way[0], end]] {
                            let mut lanes = lanes.iter();
                            assert!(
                                lanes.any(|lane| map.way(from, to, lane).is_some()),
                                "{name} {id} does not get from {from:?} to {to:?}, {}",
                                c.id
                            );
                        }
                    }
                }
            }
        }
    }
    assert!(
        with >= 15 && without >= 2,
        "{with} with and {without} without"
    );
}

/// A robot that got somewhere has to get back.
#[test]
fn every_way_there_is_a_way_back() {
    let (layout, _, p) = scanned_workshop();
    let map = RouteMap::for_proposal(layout, p);
    let cart = Passage::new(0.75, 0.55).with_length(0.8);
    let min = layout.layout().bounds.min;
    let half_metres = |n: u32| (1..n).map(|i| 0.5 * f64::from(i));
    let spots: Vec<[f64; 2]> = half_metres(20)
        .flat_map(|x| half_metres(16).map(move |y| [min[0] + x, min[1] + y]))
        .filter(|q| map.clearance_at(*q) > 0.6)
        .collect();
    let mut found = 0;
    for (i, a) in spots.iter().enumerate() {
        for b in &spots[..i] {
            let [there, back] = [[a, b], [b, a]].map(|[a, b]| map.way(*a, *b, &cart).is_some());
            assert_eq!(there, back, "{a:?} and {b:?}");
            found += u32::from(there);
        }
    }
    assert!(found > 1000, "{found}");
}

#[test]
fn chargers_keep_every_siting_rule() {
    let size = |p: &Proposal, id: &str| {
        robots().iter().find(|r| r.id == id).map_or_else(
            || {
                let c = p.assignments.iter().filter_map(|a| a.concept.as_ref());
                let e = c.into_iter().find(|c| c.id == id).unwrap().envelope_m;
                [e[0], e[1]]
            },
            |r| {
                [
                    r.footprint_l_mm.unwrap() / 1e3,
                    r.footprint_w_mm.unwrap() / 1e3,
                ]
            },
        )
    };
    let mut seen = 0;
    for name in PRESETS {
        let (layout, _, p) = plan(name);
        let l = layout.layout();
        let map = RouteMap::for_proposal(layout, p);
        for (i, c) in p.chargers.iter().enumerate() {
            seen += 1;
            let robot = size(p, &c.serves[0]);
            let clear = clear_area(c, robot);
            let parked = parking_area(c, robot);
            assert!(clear.half[0] * 2.0 >= 2.7 - 1e-9 && clear.half[1] * 2.0 >= 1.05 - 1e-9);
            // On a wall, facing it.
            let [x, y] = c.position;
            let ahead = [x + 0.3 * c.yaw.cos(), y + 0.3 * c.yaw.sin()];
            assert_eq!(l.grid.at(ahead), Cell::Unknown, "faces the wall {c:?}");
            for q in points_in(&clear) {
                assert_eq!(l.grid.at(q), Cell::Free, "{name} {} at {q:?}", c.id);
            }
            for s in &l.stations {
                let least = match s.kind {
                    StationKind::Storage => 2.5,
                    StationKind::WetMachine => 2.0,
                    _ => 0.0,
                };
                let d = gap_between(&parked, &s.footprint);
                assert!(d >= least - 1e-6, "{name} {} is {d} from {}", c.id, s.id);
            }
            for d in &l.doors {
                let door = Obb {
                    center: [(d.a[0] + d.b[0]) / 2.0, (d.a[1] + d.b[1]) / 2.0],
                    half: [d.width_m() / 2.0, 1e-6],
                    yaw: (d.b[1] - d.a[1]).atan2(d.b[0] - d.a[0]),
                };
                assert!(gap_between(&parked, &door) >= 1.0 - 1e-6);
            }
            for a in &p.assignments {
                // The robot it serves drives past without touching a docked one.
                let ours = a.chosen.iter().chain(a.concept.as_ref().map(|c| &c.id));
                if !ours.into_iter().any(|id| c.serves.contains(id)) {
                    continue;
                }
                let Some(route) = &a.route else { continue };
                assert!(route.points.iter().all(|q| !parked.contains(*q)));
                let end = *route.points.last().unwrap();
                let way = Passage::new(robot[1] + 0.1, robot[1]);
                assert!(map.path(end, gate(c, robot), &way).is_some());
            }
            for other in &p.chargers[..i] {
                let d = (other.position[0] - x).hypot(other.position[1] - y);
                assert!(d >= 1.05 + 0.8 - 1e-6);
            }
            assert!(c.detour_m > 0.0 && c.why.len() >= 3);
        }
    }
    assert!(seen >= 5, "{seen}");
}

#[test]
fn a_charger_that_fits_nowhere_is_reported_not_squeezed_in() {
    // Racks along every wall leave no legal spot.
    let mut scene = two_rooms(3.0);
    for (id, r) in [
        ("rack_w", [0.0, 0.0, 0.4, 10.0]),
        ("rack_e", [15.6, 0.0, 16.0, 10.0]),
        ("rack_n1", [0.5, 9.6, 7.4, 10.0]),
        ("rack_n2", [8.6, 9.6, 15.5, 10.0]),
        ("rack_s1", [0.5, 0.0, 7.4, 0.4]),
        ("rack_s2", [8.6, 0.0, 15.5, 0.4]),
    ] {
        let mut rack = scene.boxes[0].clone();
        rack.id = id.to_string();
        rack.kind = StationKind::Storage;
        rack.footprint = Rect {
            min: [r[0], r[1]],
            max: [r[2], r[3]],
        }
        .into();
        scene.boxes.push(rack);
    }
    let layout = confirm_simulated(truth_layout(&scene), &scene).unwrap();
    let mut brief = small_brief(true);
    let p = propose(&layout, &brief, &robots());
    assert!(p.assignments[0].units > 0);
    assert!(p.chargers.is_empty());
    assert!(p.warnings.iter().any(|w| w.contains("charging station")));
    // Both the bought robot and the cart are told why.
    assert_eq!(p.no_charger.len(), 2);
    assert!(
        p.no_charger.iter().all(|n| n.why.contains("No wall has")),
        "{:?}",
        p.no_charger
    );

    // Without a charger the battery of a cart has to last for all shifts, not one.
    let cart = |p: &Proposal| p.assignments[0].concept.clone().unwrap();
    let lasts_h = |p: &Proposal| {
        let c = cart(p);
        0.8 * 0.8 * c.battery_wh.unwrap() / c.effort.average_power_w
    };
    assert!((8.0..9.0).contains(&lasts_h(&p)), "{}", lasts_h(&p));
    brief.shifts_per_day = 2.0;
    let two = propose(&layout, &brief, &robots());
    assert!((16.0..17.0).contains(&lasts_h(&two)), "{}", lasts_h(&two));
    assert!(cart(&two).total_mass_kg > cart(&p).total_mass_kg);
    let why = cart(&two).reasons.join(" ");
    assert!(
        why.contains("for 16 h") && why.contains("the whole day"),
        "{why}"
    );
}

#[test]
fn cases_fill_a_pallet_without_overlap_or_overhang() {
    let [l, w, _] = CASE_12_X_1_L.size_m;
    let layer = layer_pattern(PALLET_M, [l, w]);
    // Research puts 12 to 13 of these cases in a layer.
    assert_eq!(layer.len(), 12);
    assert_eq!(items_per_pallet(PALLET_M, &CASE_12_X_1_L, 1.66), 60);
    for (item, want) in [
        ([0.6, 0.4], 5),
        ([0.4, 0.3], 10),
        ([1.2, 1.0], 1),
        ([1.3, 1.1], 0),
    ] {
        assert_eq!(layer_pattern(PALLET_M, item).len(), want, "{item:?}");
    }
    let extent = |s: &[f64; 3]| {
        let turned = s[2] > 0.1;
        if turned {
            [w / 2.0, l / 2.0]
        } else {
            [l / 2.0, w / 2.0]
        }
    };
    for (i, a) in layer.iter().enumerate() {
        let e = extent(a);
        assert!(a[0].abs() + e[0] <= 0.6 + 1e-9 && a[1].abs() + e[1] <= 0.5 + 1e-9);
        for b in &layer[..i] {
            let f = extent(b);
            let apart = (a[0] - b[0]).abs() >= e[0] + f[0] - 1e-9
                || (a[1] - b[1]).abs() >= e[1] + f[1] - 1e-9;
            assert!(apart, "{a:?} {b:?}");
        }
    }
}

#[test]
fn the_bottling_arm_serves_every_slot_from_a_free_spot() {
    let (layout, brief, p) = plan("bottling_plant");
    let job = &brief.jobs[1];
    let arm = p.assignments[1].concept.as_ref().unwrap();
    let cell = arm_cell(arm, job, layout).unwrap();
    let l = layout.layout();
    assert_eq!(cell.places.len(), 60);
    for q in points_in(&foot(cell.base)) {
        assert_eq!(l.grid.at(q), Cell::Free, "foot at {q:?}");
    }
    let pallet = l.station("pallet_spot").unwrap().footprint;
    let wrapper = l.station("shrink_wrapper").unwrap().footprint;
    let mut top = 0.0_f64;
    for place in &cell.places {
        let q = ik(arm, place.xyz, place.yaw).unwrap();
        let back = fk(arm, &q).unwrap();
        assert!((back.xyz[0] - place.xyz[0]).abs() < 1e-9);
        assert!((back.xyz[2] - place.xyz[2]).abs() < 1e-9);
        let world = to_world(cell.base, *place).xyz;
        assert!(pallet.contains([world[0], world[1]]));
        top = top.max(world[2]);
        // Neither link passes over the wrapper, which is taller than the arm.
        for step in arm_cycle(arm, cell.pick, *place, 0.30).unwrap() {
            for i in 0..=20 {
                let q = step.joints.at(step.joints.seconds * f64::from(i) / 20.0);
                let poses = link_poses(arm, &q).unwrap();
                for w in poses[2..5].windows(2) {
                    for k in 0..=10 {
                        let t = f64::from(k) / 10.0;
                        let mut p = w[0];
                        for axis in 0..3 {
                            p.xyz[axis] += (w[1].xyz[axis] - w[0].xyz[axis]) * t;
                        }
                        let at = to_world(cell.base, p).xyz;
                        assert!(!wrapper.contains([at[0], at[1]]), "{at:?}");
                    }
                }
            }
        }
    }
    assert!((top - 1.66).abs() < 1e-9, "stack height {top}");
    assert!(arm.envelope_m[2] < layout.ceiling_lower().unwrap());
    // Bought or made to measure, the arm must not close the way to its pallet.
    let map = RouteMap::for_proposal(layout, p);
    let [x, y, _] = cell.base;
    assert_eq!(map.clearance_at([x, y]), 0.0);
    assert!(
        map.route("pallet_spot", "pallet_store", &Passage::new(2.0, 1.0))
            .is_ok()
    );
}

#[test]
fn a_faster_line_needs_more_and_then_too_much() {
    let layout = confirmed("bottling_plant");
    let run = |cases_per_min: f64| {
        let mut brief = brief_for("bottling_plant").unwrap();
        if let JobKind::Palletise { items_per_min, .. } = &mut brief.jobs[1].kind {
            *items_per_min = cases_per_min;
        }
        propose(&layout, &brief, &robots()).assignments[1].clone()
    };
    let slow = run(2.0);
    let usual = run(5.0);
    let effort =
        |a: &robot_planner::types::Assignment| a.concept.as_ref().unwrap().effort.average_power_w;
    assert!(effort(&usual) > effort(&slow));
    // A cobot does at most 8 a minute after stops.
    let rushed = run(9.0);
    assert!(rushed.concept.is_none() && rushed.note.contains("too slow"));
    assert!(rushed.chosen.is_none(), "{:?}", rushed.chosen);
    let k = rushed
        .candidates
        .iter()
        .find(|c| c.robot_id == "ur20")
        .unwrap();
    assert_eq!(check(k, "Keeps up").verdict, Verdict::Fail);
}

#[test]
fn a_brief_with_an_impossible_figure_is_not_planned() {
    let layout = two_rooms_with(3.0);
    for bad in [f64::NAN, 0.0, -4.0, f64::INFINITY] {
        let mut brief = small_brief(true);
        if let JobKind::Move { load, .. } = &mut brief.jobs[0].kind {
            load.mass_kg = bad;
        }
        let p = propose(&layout, &brief, &robots());
        assert_eq!((p.assignments[0].units, p.automated_share), (0, 0.0));
        assert!(p.warnings.iter().any(|w| w.contains("weight or size")));
    }
}

#[test]
fn missing_wifi_is_said_out_loud() {
    let p = propose(&two_rooms_with(3.0), &small_brief(true), &robots());
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("No Wi-Fi access points"))
    );
    let mut far = small_brief(true);
    far.access_points = vec![[300.0, 5.0, 4.0]];
    let p = propose(&two_rooms_with(3.0), &far, &robots());
    let [dbm, sigma] = p.assignments[0]
        .route
        .as_ref()
        .unwrap()
        .min_rssi_dbm
        .unwrap();
    assert!(dbm < -80.0 && sigma > 0.0, "{dbm}");
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("Predicted Wi-Fi is weak"))
    );
}
