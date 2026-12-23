//! From noisy simulated depth images to a confirmed map, scored against the scenes
//! the images were made from.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use site_scan::camera::Pose;
use site_scan::depth::DepthView;
use site_scan::extract::{ScanError, ScanOptions, reconstruct};
use site_scan::scene::{
    NoiseModel, Scene, SceneBox, apply_labels, bend_depth, bottling_plant, large_plant,
    render_depth, truth_layout, workshop,
};
use site_scan::session::{Answer, Blocker, ConfirmedLayout, ScanSession};
use site_scan::types::{Cell, Layout, Obb, Provenance, Rect, StationKind};

/// 1.5 % noise per pixel, 3 % holes, everything 13 % too large.
fn noise(seed: u64) -> NoiseModel {
    NoiseModel {
        rel_sigma: 0.015,
        scale_bias: 1.13,
        hole_rate: 0.03,
        seed,
    }
}

fn views(scene: &Scene, noise: &NoiseModel) -> Vec<DepthView> {
    scene
        .cameras
        .iter()
        .map(|c| render_depth(scene, c, noise))
        .collect()
}

fn scan(scene: &Scene, noise: &NoiseModel) -> Layout {
    let options = ScanOptions {
        site: scene.name.clone(),
        ..ScanOptions::default()
    };
    reconstruct(&views(scene, noise), &options).unwrap()
}

/// Labels the scan and answers the two scale questions with the true hall size.
fn confirm(mut layout: Layout, scene: &Scene) -> ConfirmedLayout {
    assert_eq!(apply_labels(&mut layout, scene), Vec::<String>::new());
    let mut session = ScanSession::new(layout, 0.15);
    let asked = session.questions(&[]);
    assert_eq!(asked[0].measurement_id, "room:length");
    assert_eq!(asked[1].measurement_id, "room:width");
    session
        .answer("room:length", Answer::Measured(scene.size[0]))
        .unwrap();
    session
        .answer("room:width", Answer::Measured(scene.size[1]))
        .unwrap();
    session.finalise().unwrap()
}

/// The accuracy we promise: 8 cm or 4 %, whichever is larger.
fn close(got: f64, want: f64) -> bool {
    (got - want).abs() <= f64::max(0.08, 0.04 * want)
}

/// Checks every size that matters against the scene and prints the worst misses.
fn score(done: &ConfirmedLayout, scene: &Scene) {
    let (got, truth) = (done.layout(), truth_layout(scene));
    let mut worst = [0.0_f64; 3];
    assert_eq!(got.stations.len(), truth.stations.len(), "nothing extra");
    for want in &truth.stations {
        let s = got.station(&want.id).unwrap();
        assert!(close(s.height_m, want.height_m), "{} {}", s.id, s.height_m);
        for axis in 0..2 {
            let side = 2.0 * s.footprint.half[axis];
            let true_side = 2.0 * want.footprint.half[axis];
            assert!(close(side, true_side), "{} side {side}", s.id);
            worst[0] = worst[0].max((side - true_side).abs());
        }
        worst[1] = worst[1].max((s.height_m - want.height_m).abs());
    }
    for want in &truth.gaps {
        // The scan is 13 % too large and stops naming passages at 6 m.
        let Some(g) = got.gap(&want.id) else {
            assert!(want.width_m > 5.0, "{} is missing", want.id);
            continue;
        };
        assert!(
            close(g.width_m, want.width_m),
            "{} {} {}",
            g.id,
            g.width_m,
            want.width_m
        );
        worst[2] = worst[2].max((g.width_m - want.width_m).abs());
        let lower = done.gap_width_lower(&g.id).unwrap();
        assert!(lower <= want.width_m + 0.02, "{} {lower}", g.id);
    }
    let ceiling = got.ceiling_m.unwrap();
    let want = truth.ceiling_m.unwrap();
    assert!((ceiling / want - 1.0).abs() < 0.03, "ceiling {ceiling}");
    assert!(done.ceiling_lower().unwrap() <= want + 0.02);
    for want in &truth.doors {
        let d = got.door(&want.id).unwrap();
        assert!(
            close(d.width_m(), want.width_m()),
            "{} {}",
            d.id,
            d.width_m()
        );
        if let Some(h) = d.height_m {
            assert!(close(h, want.height_m.unwrap()), "{} {h}", d.id);
        }
    }
    println!(
        "{}: worst side {:.3} m, height {:.3} m, gap {:.3} m, ceiling {:+.3} m, unseen {:.1} %",
        scene.name,
        worst[0],
        worst[1],
        worst[2],
        ceiling - want,
        100.0 * got.unknown_share()
    );
}

/// No gap line may cross a real machine.
fn no_gap_through_a_machine(layout: &Layout, scene: &Scene) {
    for g in &layout.gaps {
        for i in 2..=18 {
            let t = f64::from(i) / 20.0;
            let p = [0, 1].map(|x| g.a[x] + (g.b[x] - g.a[x]) * t);
            let hit = scene.boxes.iter().find(|b| b.footprint.contains(p));
            assert!(
                hit.is_none(),
                "{} runs through {:?}",
                g.id,
                hit.map(|b| &b.id)
            );
        }
    }
}

/// Floor called free must really be free, up to two cells of blur at the edges.
fn free_means_free(layout: &Layout, scene: &Scene) {
    let grid = &layout.grid;
    for (i, _) in grid
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| **c == Cell::Free)
    {
        let p = grid.center(i % grid.nx, i / grid.nx);
        let inside = scene.boxes.iter().find(|b| {
            let q = b.footprint.local(p);
            q[0].abs() < b.footprint.half[0] - 0.1 && q[1].abs() < b.footprint.half[1] - 0.1
        });
        assert!(
            inside.is_none(),
            "free floor inside {:?}",
            inside.map(|b| &b.id)
        );
    }
}

#[test]
fn bottling_plant_is_13_percent_off_until_two_lengths_are_taped() {
    let scene = bottling_plant();
    let mut layout = scan(&scene, &noise(1));
    assert_eq!(
        layout.provenance,
        Provenance::Simulated {
            scene: scene.name.clone()
        }
    );
    assert!(
        layout
            .stations
            .iter()
            .all(|s| s.kind == StationKind::Unlabelled)
    );
    let raw = layout.clone();
    assert!(apply_labels(&mut layout, &scene).is_empty());
    for b in &scene.boxes {
        let h = layout.station(&b.id).unwrap().height_m;
        assert!((h / b.height_m - 1.13).abs() < 0.015, "{} {h}", b.id);
    }
    assert!((layout.bounds.size()[0] / 24.0 - 1.13).abs() < 0.005);

    let done = confirm(raw, &scene);
    assert!((done.scale() * 1.13 - 1.0).abs() < 0.005);
    score(&done, &scene);
    no_gap_through_a_machine(done.layout(), &scene);
    free_means_free(done.layout(), &scene);
    assert!(done.holdout_error().unwrap() < 0.01);
}

#[test]
fn the_other_scenes_and_other_noise_hold_up_too() {
    for (scene, seed) in [
        (workshop(), 2),
        (workshop(), 3),
        (bottling_plant(), 4),
        (large_plant(), 5),
    ] {
        let done = confirm(scan(&scene, &noise(seed)), &scene);
        score(&done, &scene);
        no_gap_through_a_machine(done.layout(), &scene);
        free_means_free(done.layout(), &scene);
    }
}

#[test]
fn a_typo_on_the_tape_is_blocked() {
    let scene = bottling_plant();
    let mut layout = scan(&scene, &noise(1));
    apply_labels(&mut layout, &scene);
    let mut s = ScanSession::new(layout, 0.15);
    // 42 typed for 24.
    s.answer("room:length", Answer::Measured(42.0)).unwrap();
    s.answer("room:width", Answer::Measured(16.0)).unwrap();
    let blockers = s.finalise().unwrap_err();
    assert!(blockers.iter().any(|b| matches!(b,
        Blocker::Disagreement { measurement_id, expected_m, .. }
            if measurement_id == "room:length" && (expected_m - 24.0).abs() < 0.5)));
}

/// Whether any camera of the scene sees this spot of floor, by clean ray casting.
fn seen_by_someone(scene: &Scene, clean: &[DepthView], p: [f64; 2]) -> bool {
    clean.iter().zip(&scene.cameras).any(|(v, c)| {
        let cam = c.pose.to_camera([p[0], p[1], 0.0]);
        c.intrinsics.project(cam).is_some_and(|px| {
            let (u, w) = (px[0].round(), px[1].round());
            u >= 0.0
                && w >= 0.0
                && u < c.intrinsics.width as f64
                && w < c.intrinsics.height as f64
                && v.depth(u as usize, w as usize)
                    .is_some_and(|d| d > 0.97 * cam[2])
        })
    })
}

#[test]
fn one_camera_leaves_shadows_unknown_and_nothing_can_be_planned() {
    let mut scene = bottling_plant();
    scene.cameras.drain(1..);
    let layout = scan(
        &scene,
        &NoiseModel {
            scale_bias: 1.0,
            ..noise(1)
        },
    );
    println!(
        "one camera: {:.0} % unknown",
        100.0 * layout.unknown_share()
    );
    assert!(layout.unknown_share() > 0.25);

    // Every cell called free must be floor that this camera can see. The map may
    // start at a wall the camera missed, so compare only where the walls are known.
    let clean = views(&scene, &NoiseModel::NONE);
    let size = layout.bounds.size();
    let shift = [
        if layout.wall_seen("wall:west") {
            0.0
        } else {
            scene.size[0] - size[0]
        },
        if layout.wall_seen("wall:south") {
            0.0
        } else {
            scene.size[1] - size[1]
        },
    ];
    let g = &layout.grid;
    let (mut free, mut wrong) = (0, 0);
    for (i, _) in g
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| **c == Cell::Free)
    {
        let p = g.center(i % g.nx, i / g.nx);
        let p = [p[0] + shift[0], p[1] + shift[1]];
        free += 1;
        let near = |dx: f64, dy: f64| seen_by_someone(&scene, &clean, [p[0] + dx, p[1] + dy]);
        if ![-0.15, 0.0, 0.15]
            .iter()
            .any(|dx| [-0.15, 0.0, 0.15].iter().any(|dy| near(*dx, *dy)))
        {
            wrong += 1;
        }
    }
    println!("free cells {free}, of which out of sight {wrong}");
    assert!(free > 10_000);
    assert!(f64::from(wrong) < 0.002 * f64::from(free));

    let mut s = ScanSession::new(layout, 0.15);
    for q in s.questions(&[]) {
        let id = q.measurement_id;
        let now = s
            .measurements()
            .iter()
            .find(|m| m.id == id)
            .unwrap()
            .value_m;
        s.answer(&id, Answer::Measured(now)).unwrap();
    }
    let blockers = s.finalise().unwrap_err();
    assert!(
        blockers
            .iter()
            .any(|b| matches!(b, Blocker::TooMuchUnknown { .. }))
    );
}

#[test]
fn nothing_is_measured_to_a_wall_behind_the_camera() {
    let mut scene = workshop();
    let mut cam = scene.cameras.remove(0);
    cam.pose = Pose::look_at([0.2, 4.0, 2.9], [4.0, 4.0, 1.0]).unwrap();
    scene.cameras = vec![cam];
    let l = scan(&scene, &noise(9));
    assert!(l.wall_seen("wall:east") && !l.wall_seen("wall:west"));
    assert!(l.gaps.iter().all(|g| g.between[1] != "wall:west"));
    // Of the hall only the 8 m between the south and north walls can be taped.
    let sizes = ScanSession::new(l, 0.15).measurements();
    let hall: Vec<f64> = sizes
        .iter()
        .filter(|m| m.id == "room:length" || m.id == "room:width")
        .map(|m| m.value_m)
        .collect();
    assert!(
        hall.len() == 1 && (hall[0] / 1.13 - 8.0).abs() < 0.08,
        "{hall:?}"
    );
}

#[test]
fn a_row_of_racks_is_not_taken_for_a_wall() {
    // Tall racks cover 60 % of a line across the hall, and the wall 80 m behind them
    // is too far away to be measured.
    let mut scene = workshop();
    scene.boxes.clear();
    scene.zones.clear();
    scene.doors.clear();
    scene.size = [90.0, 8.0];
    for (i, y) in [0.8, 3.4, 6.0].into_iter().enumerate() {
        scene
            .boxes
            .push(extra(&format!("rack{i}"), [7.0, y, 7.8, y + 1.6], 2.2));
    }
    scene.cameras.truncate(2);
    for (cam, y) in scene.cameras.iter_mut().zip([0.6, 7.4]) {
        cam.pose = Pose::look_at([0.2, y, 2.9], [5.0, 4.0, 1.2]).unwrap();
    }
    let l = scan(
        &scene,
        &NoiseModel {
            scale_bias: 1.0,
            ..noise(3)
        },
    );
    assert!(!l.wall_seen("wall:east"));
    assert!(l.bounds.size()[0] > 20.0, "{:?}", l.bounds);
}

#[test]
fn a_rig_that_is_turned_and_tilted_gives_the_same_map() {
    let scene = workshop();
    let straight = scan(&scene, &noise(6));
    let mut turned = views(&scene, &noise(6));
    // 23 degrees about the vertical, then 4 degrees of tilt, then moved away.
    let (s, c) = 23.0_f64.to_radians().sin_cos();
    let (st, ct) = 4.0_f64.to_radians().sin_cos();
    let yaw = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
    let tilt = [[1.0, 0.0, 0.0], [0.0, ct, -st], [0.0, st, ct]];
    for v in &mut turned {
        let pose: Pose = v.pose.moved(&yaw, [0.0; 3]);
        v.pose = pose.moved(&tilt, [40.0, -7.0, 3.0]);
    }
    let options = ScanOptions {
        site: scene.name.clone(),
        ..ScanOptions::default()
    };
    let l = reconstruct(&turned, &options).unwrap();
    for axis in 0..2 {
        assert!((l.bounds.size()[axis] - straight.bounds.size()[axis]).abs() < 0.02);
    }
    assert_eq!(l.stations.len(), straight.stations.len());
    for (a, b) in l.stations.iter().zip(&straight.stations) {
        assert!((a.footprint.center[0] - b.footprint.center[0]).abs() < 0.03);
        assert!((a.footprint.center[1] - b.footprint.center[1]).abs() < 0.03);
        assert!((a.height_m - b.height_m).abs() < 0.02);
    }
}

#[test]
fn the_same_views_give_the_same_map() {
    let scene = workshop();
    assert_eq!(scan(&scene, &noise(7)), scan(&scene, &noise(7)));
}

fn extra(id: &str, r: [f64; 4], height_m: f64) -> SceneBox {
    SceneBox {
        id: id.into(),
        label: id.into(),
        kind: StationKind::Machine,
        footprint: Obb::from(Rect {
            min: [r[0], r[1]],
            max: [r[2], r[3]],
        }),
        height_m,
        work_height_m: None,
        stage: None,
    }
}

#[test]
fn thin_posts_and_low_platforms_are_not_called_floor() {
    let mut scene = workshop();
    // A 10 cm post in the open, and a 30 cm high platform that correcting the floor
    // must not flatten.
    scene.boxes.push(extra("post", [8.0, 4.0, 8.1, 4.1], 2.4));
    scene
        .boxes
        .push(extra("platform", [7.6, 0.4, 9.4, 2.2], 0.3));
    for seed in 0..3 {
        let mut layout = scan(&scene, &noise(seed));
        let post = [8.05 * 1.13, 4.05 * 1.13];
        assert_eq!(layout.grid.at(post), Cell::Occupied, "seed {seed}");
        let missed = apply_labels(&mut layout, &scene);
        assert!(!missed.contains(&"platform".to_owned()), "seed {seed}");
        let p = layout.station("platform").unwrap();
        assert!((p.height_m / 1.13 - 0.3).abs() < 0.03, "{}", p.height_m);
    }
}

#[test]
fn a_closed_door_is_wall_and_an_open_one_is_found() {
    let mut scene = workshop();
    let open = scan(&scene, &noise(8));
    assert_eq!(open.doors.len(), 2);
    // Nobody has said yet which door is a way out, so both are kept clear.
    assert!(open.doors.iter().all(|d| d.is_exit));
    scene.doors.remove(0);
    assert_eq!(scan(&scene, &noise(8)).doors.len(), 1);
}

#[test]
fn depth_that_bends_slowly_is_straightened_by_the_floor() {
    // One percent of slow bending in every view, on top of the noise. This is closer
    // to how learned depth fails, and the sizes get about ten times worse.
    for (scene, seed) in [
        (workshop(), 1),
        (workshop(), 4),
        (bottling_plant(), 1),
        (bottling_plant(), 6),
    ] {
        let mut views = views(&scene, &noise(seed));
        for (i, v) in views.iter_mut().enumerate() {
            bend_depth(v, 0.01, seed * 100 + i as u64);
        }
        let options = ScanOptions::default();
        let done = confirm(reconstruct(&views, &options).unwrap(), &scene);
        free_means_free(done.layout(), &scene);
        let truth = truth_layout(&scene);
        let named: Vec<_> = truth.gaps.iter().filter(|g| g.width_m < 5.0).collect();
        let (mut found, mut worst) = (0, 0.0_f64);
        for want in &named {
            if let Some(g) = done.layout().gap(&want.id) {
                found += 1;
                worst = worst.max((g.width_m - want.width_m).abs());
                // What a robot may count on stays on the safe side.
                let lower = done.gap_width_lower(&g.id).unwrap();
                assert!(lower <= want.width_m + 0.02, "{} {lower}", g.id);
            }
        }
        println!(
            "{} bent 1 %: all machines, {found} of {} gaps, worst {worst:.3} m, hold-out {:.3}",
            scene.name,
            named.len(),
            done.holdout_error().unwrap()
        );
        assert!(found * 10 >= named.len() * 8 && worst < 0.2);
    }
}

#[test]
fn bad_input_is_refused_with_a_reason() {
    let options = ScanOptions::default();
    assert_eq!(reconstruct(&[], &options), Err(ScanError::NoViews));
    let scene = workshop();
    let good = views(&scene, &NoiseModel::NONE);

    let mut short = good.clone();
    short[1].depth_m.pop();
    assert_eq!(
        reconstruct(&short, &options),
        Err(ScanError::WrongSize {
            camera_id: "cam2".into()
        })
    );
    // Real and made-up views must never end up in one map.
    let mut mixed = good.clone();
    mixed[2].provenance = Provenance::RangeSensor {
        sensor: "lidar".into(),
    };
    assert_eq!(reconstruct(&mixed, &options), Err(ScanError::MixedSources));

    let mut blind = good;
    for v in &mut blind {
        v.depth_m.fill(f32::NAN);
    }
    assert_eq!(reconstruct(&blind, &options), Err(ScanError::NoFloor));
}
