//! The owner's answers: scale, uncertainty, typos, and what blocks a plan.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use site_scan::scene::{
    PRESETS, bottling_plant, confirm_simulated, preset, truth_layout, workshop,
};
use site_scan::session::{Answer, Blocker, ScanSession, SessionError};
use site_scan::types::{Cell, Layout, MeasureKind, MeasureStatus, Provenance};

/// Stretches a layout the way a wrongly scaled scan would, by going through a
/// session that is told every length is `s` times larger.
fn stretched(layout: Layout, s: f64) -> Layout {
    let size = layout.bounds.size();
    let mut session = ScanSession::new(layout, 1.0);
    session
        .answer("room:length", Answer::Measured(size[0] * s))
        .unwrap();
    session
        .answer("room:width", Answer::Measured(size[1] * s))
        .unwrap();
    session.layout()
}

fn value(session: &ScanSession, id: &str) -> f64 {
    session
        .measurements()
        .iter()
        .find(|m| m.id == id)
        .unwrap()
        .value_m
}

#[test]
fn the_presets_have_the_gaps_that_were_drawn() {
    let shop = truth_layout(&workshop());
    let w = |l: &Layout, a: &str, b: &str| l.gap_between(a, b).unwrap().width_m;
    assert!((w(&shop, "bench_1", "bench_2") - 0.9).abs() < 1e-9);
    assert!((w(&shop, "parts_rack", "bench_1") - 1.6).abs() < 1e-9);
    assert!((w(&shop, "test_rig", "wall:east") - 3.0).abs() < 1e-9);
    // The rack stands against the west wall.
    assert!(shop.gap_between("parts_rack", "wall:west").is_none());
    // Packing table, 1.8 x 0.9 turned 15 degrees about (6.4, 4.9): its lowest
    // corner is at y = 4.9 - 0.9 sin 15 - 0.45 cos 15 = 4.2324, the rig ends at 2.4.
    assert!((w(&shop, "test_rig", "packing_table") - 1.8324).abs() < 1e-3);

    let plant = truth_layout(&bottling_plant());
    assert!((w(&plant, "blow_moulder", "filler") - 1.6).abs() < 1e-9);
    assert!((w(&plant, "raw_tank", "treated_tank") - 0.9).abs() < 1e-9);
    assert!((w(&plant, "filler", "ro_skid") - 3.6).abs() < 1e-9);
    assert!((w(&plant, "shrink_wrapper", "pallet_spot") - 2.3).abs() < 1e-9);
    // The labeller stands between these two.
    assert!(plant.gap_between("filler", "shrink_wrapper").is_none());
    assert_eq!(plant.ceiling_m, Some(5.2));
    for name in PRESETS {
        let scene = preset(name).unwrap();
        let l = truth_layout(&scene);
        assert_eq!(l.stations.len(), scene.boxes.len() + scene.zones.len());
        assert_eq!(l.unknown_area_m2(), 0.0);
        assert!(matches!(&l.provenance, Provenance::Simulated { scene } if scene == name));
        assert!(l.gaps.iter().all(|g| g.width_m >= 0.7), "{name}");
    }
}

#[test]
fn two_tape_readings_bring_a_stretched_map_back_to_size() {
    let truth = truth_layout(&bottling_plant());
    let mut s = ScanSession::new(stretched(truth.clone(), 1.13), 0.15);
    let before = s.measurements();
    let filler = before
        .iter()
        .find(|m| m.id == "station:filler:height")
        .unwrap();
    assert!((filler.value_m - 2.6 * 1.13).abs() < 1e-3);
    assert_eq!(filler.status, MeasureStatus::Proposed);

    let asked = s.questions(&[0.9, 1.4]);
    let ids: Vec<&str> = asked.iter().map(|q| q.measurement_id.as_str()).collect();
    assert_eq!(ids, ["room:length", "room:width"]);
    s.answer("room:length", Answer::Measured(24.0)).unwrap();
    s.answer("room:width", Answer::Measured(16.0)).unwrap();

    let done = s.finalise().unwrap();
    assert!((done.scale() - 1.0 / 1.13).abs() < 1e-4);
    let l = done.layout();
    for (got, want) in l.stations.iter().zip(&truth.stations) {
        assert!((got.height_m - want.height_m).abs() < 1e-3);
        assert!((got.footprint.center[0] - want.footprint.center[0]).abs() < 5e-3);
        assert!((got.footprint.half[0] - want.footprint.half[0]).abs() < 5e-3);
    }
    for (got, want) in l.gaps.iter().zip(&truth.gaps) {
        assert_eq!(got.id, want.id);
        assert!((got.width_m - want.width_m).abs() < 5e-3);
        // Untouched sizes got surer: from 15 % of the value to about one cell.
        let id = format!("gap:{}:width", got.id);
        let sigma =
            |ms: &[site_scan::types::Measurement]| ms.iter().find(|m| m.id == id).unwrap().sigma_m;
        assert!(sigma(done.measurements()) < 0.06);
        assert!(sigma(&before) > sigma(done.measurements()));
        let lower = done.gap_width_lower(&got.id).unwrap();
        assert!(lower < want.width_m && lower > want.width_m - 0.12);
    }
    assert!((l.ceiling_m.unwrap() - 5.2).abs() < 1e-3);
    assert!(done.ceiling_lower().unwrap() < 5.2);
    assert!((l.grid.cell_m - 0.05).abs() < 1e-5);
    assert!((l.bounds.size()[0] - 24.0).abs() < 5e-3);
    assert!(done.holdout_error().unwrap() < 0.002);
    assert_eq!(done.gap_width_lower("no such gap"), None);
}

#[test]
fn a_wrong_tape_value_is_blocked_and_not_averaged_in() {
    let truth = truth_layout(&bottling_plant());
    let mut s = ScanSession::new(stretched(truth, 1.13), 0.15);
    s.answer("room:length", Answer::Measured(24.0)).unwrap();
    // 1.6 typed for 16.0.
    s.answer("room:width", Answer::Measured(1.6)).unwrap();
    let blockers = s.finalise().unwrap_err();
    assert!(blockers.contains(&Blocker::NeedMoreLengths { have: 1, need: 2 }));
    let named: Vec<_> = blockers
        .iter()
        .filter_map(|b| match b {
            Blocker::Disagreement {
                measurement_id,
                expected_m,
                ..
            } => Some((measurement_id.as_str(), *expected_m)),
            _ => None,
        })
        .collect();
    assert_eq!(named.len(), 1, "{named:?}");
    assert_eq!(named[0].0, "room:width");
    assert!((named[0].1 - 16.0).abs() < 0.05);
    assert!((value(&s, "station:filler:height") - 2.6).abs() < 0.02);
    assert_eq!(s.questions(&[])[0].measurement_id, "room:width");

    s.answer("room:width", Answer::Measured(16.0)).unwrap();
    assert!(s.finalise().is_ok());
}

#[test]
fn when_two_readings_clash_and_neither_is_likelier_both_are_named() {
    let truth = truth_layout(&bottling_plant());
    let mut s = ScanSession::new(truth, 0.15);
    // 10 % short against 10 % long: the cameras can't settle it.
    s.answer("room:length", Answer::Measured(24.0 * 0.9))
        .unwrap();
    s.answer("room:width", Answer::Measured(16.0 * 1.1))
        .unwrap();
    let disputed = s
        .finalise()
        .unwrap_err()
        .iter()
        .filter(|b| matches!(b, Blocker::Disagreement { .. }))
        .count();
    assert_eq!(disputed, 2);
    // A third reading decides.
    s.answer("station:filler:length", Answer::Measured(4.2 * 0.9))
        .unwrap();
    let b = s.finalise().unwrap_err();
    assert_eq!(b.len(), 1);
    assert!(
        matches!(&b[0], Blocker::Disagreement { measurement_id, .. } if measurement_id == "room:width")
    );
}

#[test]
fn feet_typed_for_metres_are_caught() {
    let mut s = ScanSession::new(truth_layout(&workshop()), 0.15);
    s.answer("room:length", Answer::Measured(10.0 / 0.3048))
        .unwrap();
    s.answer("room:width", Answer::Measured(8.0 / 0.3048))
        .unwrap();
    let b = s.finalise().unwrap_err();
    assert!(matches!(b[..], [Blocker::UnlikelyScale { scale }] if (scale - 3.28).abs() < 0.02));
    assert!(b[0].to_string().contains("not feet"));
}

#[test]
fn looks_right_is_never_enough() {
    let mut s = ScanSession::new(truth_layout(&workshop()), 0.15);
    assert_eq!(
        s.finalise().unwrap_err(),
        [Blocker::NeedMoreLengths { have: 0, need: 2 }]
    );
    for m in s.measurements() {
        s.answer(&m.id, Answer::LooksRight).unwrap();
    }
    assert_eq!(
        s.finalise().unwrap_err(),
        [Blocker::NeedMoreLengths { have: 0, need: 2 }]
    );
    assert!(
        s.measurements()
            .iter()
            .all(|m| m.status == MeasureStatus::Confirmed)
    );
    // One eye judged them all, so they count as one weak reading, not as dozens.
    let gap = s
        .measurements()
        .into_iter()
        .find(|m| m.kind == MeasureKind::RoomLength)
        .unwrap();
    assert!(gap.sigma_m > 0.04 * gap.value_m);
}

#[test]
fn looks_right_is_withdrawn_when_the_tape_moves_the_size() {
    let mut s = ScanSession::new(stretched(truth_layout(&workshop()), 1.13), 0.15);
    let gap = "gap:bench_1~bench_2:width";
    s.answer(gap, Answer::LooksRight).unwrap();
    s.answer("room:length", Answer::Measured(10.0)).unwrap();
    s.answer("room:width", Answer::Measured(8.0)).unwrap();
    let m = s.measurements().into_iter().find(|m| m.id == gap).unwrap();
    assert!((m.value_m - 0.9).abs() < 2e-3);
    assert!(
        matches!(m.status, MeasureStatus::Rescaled { scan_value_m } if (scan_value_m - 1.017).abs() < 2e-3)
    );
}

#[test]
fn a_measured_gap_sets_its_own_width_only() {
    let truth = truth_layout(&workshop());
    let mut s = ScanSession::new(truth.clone(), 0.15);
    s.answer("room:length", Answer::Measured(10.0)).unwrap();
    s.answer("room:width", Answer::Measured(8.0)).unwrap();
    s.answer("gap:bench_1~bench_2:width", Answer::Measured(0.86))
        .unwrap();
    let done = s.finalise().unwrap();
    let g = done.layout().gap("bench_1~bench_2").unwrap();
    assert_eq!(g.width_m, 0.86);
    assert!(((g.b[0] - g.a[0]).hypot(g.b[1] - g.a[1]) - 0.86).abs() < 1e-9);
    assert!((done.gap_width_lower("bench_1~bench_2").unwrap() - 0.84).abs() < 1e-9);
    let other = done.layout().gap("parts_rack~bench_1").unwrap().width_m;
    assert!((other - 1.6).abs() < 2e-3);
}

#[test]
fn an_owner_who_repeats_a_disputed_gap_is_believed_with_care() {
    let mut s = ScanSession::new(truth_layout(&workshop()), 0.15);
    s.answer("room:length", Answer::Measured(10.0)).unwrap();
    s.answer("room:width", Answer::Measured(8.0)).unwrap();
    let id = "gap:parts_rack~bench_1:width";
    // Something was moved: the passage is now wider than the scan saw.
    s.answer(id, Answer::Measured(2.0)).unwrap();
    assert!(matches!(
        &s.finalise().unwrap_err()[..],
        [Blocker::Disagreement { .. }]
    ));
    s.answer(id, Answer::Measured(2.0)).unwrap();
    let done = s.finalise().unwrap();
    assert_eq!(
        done.layout().gap("parts_rack~bench_1").unwrap().width_m,
        2.0
    );
    // A robot may still count only on what both saw.
    assert!((done.gap_width_lower("parts_rack~bench_1").unwrap() - 1.6).abs() < 0.01);
    // The miss shows in the honest error: 2.0 said, 1.6 seen.
    assert!(done.holdout_error().unwrap() > 0.1);
    // A hall length typed wrong twice is still a typo.
    s.answer("room:length", Answer::Measured(100.0)).unwrap();
    s.answer("room:length", Answer::Measured(100.0)).unwrap();
    assert!(s.finalise().is_err());
}

#[test]
fn only_sizes_near_a_robot_limit_are_asked_about() {
    let mut s = ScanSession::new(truth_layout(&workshop()), 0.15);
    s.answer("room:length", Answer::Measured(10.0)).unwrap();
    s.answer("room:width", Answer::Measured(8.0)).unwrap();
    assert!(s.questions(&[]).is_empty());
    // Limits far from every width and from the 3.2 m roof change nothing.
    assert!(s.questions(&[20.0]).is_empty());
    let q = s.questions(&[0.92]);
    assert_eq!(q[0].measurement_id, "gap:bench_1~bench_2:width");
    assert!(q[0].urgency > 0.6 && q.windows(2).all(|w| w[0].urgency >= w[1].urgency));
    assert!(q.iter().all(|q| !q.measurement_id.starts_with("station:")));
    assert!(
        s.questions(&[3.15])
            .iter()
            .any(|q| q.measurement_id == "room:ceiling")
    );
    s.answer("gap:bench_1~bench_2:width", Answer::Measured(0.9))
        .unwrap();
    assert!(
        !s.questions(&[0.92])
            .iter()
            .any(|q| q.measurement_id.contains("bench_1~bench_2"))
    );
}

#[test]
fn unseen_floor_blocks_and_hides_wall_sizes() {
    let mut l = truth_layout(&workshop());
    // The east 30 % of the hall was never seen.
    for iy in 0..l.grid.ny {
        for ix in 140..l.grid.nx {
            l.grid.cells[iy * l.grid.nx + ix] = Cell::Unknown;
        }
    }
    let mut s = ScanSession::new(l, 0.15);
    // No east wall, so there is no hall length to put a tape on.
    assert_eq!(
        s.answer("room:length", Answer::Measured(10.0)),
        Err(SessionError::UnknownMeasurement("room:length".into()))
    );
    s.answer("room:width", Answer::Measured(8.0)).unwrap();
    s.answer("station:parts_rack:width", Answer::Measured(4.0))
        .unwrap();
    let b = s.finalise().unwrap_err();
    assert!(
        matches!(&b[..], [Blocker::TooMuchUnknown { unknown_m2, share, .. }]
            if (unknown_m2 - 24.0).abs() < 0.1 && (share - 0.3).abs() < 1e-3),
        "{b:?}"
    );
}

#[test]
fn nonsense_answers_are_refused() {
    let mut s = ScanSession::new(truth_layout(&workshop()), 0.15);
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            s.answer("room:length", Answer::Measured(bad)),
            Err(SessionError::NotALength(_))
        ));
    }
    assert!(s.answer("gap:nope:width", Answer::LooksRight).is_err());
}

#[test]
fn simulated_owner_confirms_made_up_layouts_only() {
    for name in PRESETS {
        let scene = preset(name).unwrap();
        let done = confirm_simulated(truth_layout(&scene), &scene).unwrap();
        assert!((done.scale() - 1.0).abs() < 1e-6, "{name}");
    }
    let scene = workshop();
    let mut real = truth_layout(&scene);
    real.provenance = Provenance::RangeSensor {
        sensor: "lidar".into(),
    };
    assert!(confirm_simulated(real, &scene).is_err());
}
