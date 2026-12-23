//! Sizes from one fixed camera, checked against a scene worked out by hand.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use site_scan::camera::{Distortion, Intrinsics, Pose};
use site_scan::math::{Rng, median, quantile};
use site_scan::metrology::{CalibrationError, FloorCalibration};

type Marks = Vec<([f64; 2], [f64; 2])>;

fn camera() -> (Intrinsics, Pose) {
    // Full HD CCTV, 78 degrees wide, 3.4 m up in a corner.
    let k = Intrinsics::from_hfov(1920, 1080, 78.0_f64.to_radians());
    (k, Pose::look_at([0.0, 0.0, 3.4], [6.0, 5.0, 0.6]).unwrap())
}

fn pixel(k: &Intrinsics, pose: &Pose, p: [f64; 3]) -> [f64; 2] {
    k.project(pose.to_camera(p)).unwrap()
}

/// Eight tape marks on the floor between 3 and 11 m from the camera.
const FLOOR: [[f64; 2]; 8] = [
    [2.5, 2.0],
    [6.0, 2.0],
    [9.0, 3.0],
    [2.0, 6.0],
    [5.0, 5.0],
    [8.0, 6.5],
    [4.0, 9.0],
    [7.0, 8.0],
];

fn marks(k: &Intrinsics, pose: &Pose, noise: f64, rng: &mut Rng) -> Marks {
    FLOOR
        .iter()
        .map(|p| {
            let q = pixel(k, pose, [p[0], p[1], 0.0]);
            (
                [q[0] + noise * rng.normal(), q[1] + noise * rng.normal()],
                *p,
            )
        })
        .collect()
}

#[test]
fn clean_marks_give_back_the_camera() {
    let (k, pose) = camera();
    let cal =
        FloorCalibration::from_floor_points(&marks(&k, &pose, 0.0, &mut Rng::new(1)), &k).unwrap();
    for (got, want) in cal.pose().t.iter().zip(pose.t) {
        assert!((got - want).abs() < 1e-6);
    }
    assert!(cal.reprojection_rms_px() < 1e-6);
    let p = cal.floor_point(pixel(&k, &pose, [5.5, 4.0, 0.0])).unwrap();
    assert!((p[0] - 5.5).abs() < 1e-6 && (p[1] - 4.0).abs() < 1e-6);
    // Four marks are enough.
    let four = &marks(&k, &pose, 0.0, &mut Rng::new(1))[..4];
    let cal = FloorCalibration::from_floor_points(four, &k).unwrap();
    assert!((cal.pose().t[2] - 3.4).abs() < 1e-6);
}

#[test]
fn a_pole_and_a_distance_with_half_a_pixel_of_noise() {
    let (k, pose) = camera();
    let mut rng = Rng::new(11);
    let (mut poles, mut lengths) = (Vec::new(), Vec::new());
    for _ in 0..300 {
        let cal =
            FloorCalibration::from_floor_points(&marks(&k, &pose, 0.5, &mut rng), &k).unwrap();
        let mut click = |p: [f64; 3]| {
            let q = pixel(&k, &pose, p);
            [q[0] + 0.5 * rng.normal(), q[1] + 0.5 * rng.normal()]
        };
        // A 1.80 m pole about 7.8 m away.
        let h = cal
            .height_above(click([6.0, 5.0, 0.0]), click([6.0, 5.0, 1.8]))
            .unwrap();
        poles.push((h - 1.8).abs());
        // Two floor points 5 m apart.
        let a = cal.floor_point(click([3.0, 3.0, 0.0])).unwrap();
        let b = cal.floor_point(click([7.0, 6.0, 0.0])).unwrap();
        lengths.push(((a[0] - b[0]).hypot(a[1] - b[1]) / 5.0 - 1.0).abs());
    }
    let share = |v: &[f64], limit: f64| v.iter().filter(|e| **e < limit).count() as f64 / 300.0;
    println!(
        "pole: middle {:.4} m, 95 % {:.4} m; length: middle {:.4}, 95 % {:.4}",
        median(&mut poles.clone()).unwrap(),
        quantile(&mut poles.clone(), 0.95).unwrap(),
        median(&mut lengths.clone()).unwrap(),
        quantile(&mut lengths.clone(), 0.95).unwrap()
    );
    assert!(share(&poles, 0.02) > 0.98);
    assert!(share(&lengths, 0.01) > 0.98);
}

#[test]
fn a_wide_lens_must_be_undistorted_first() {
    let (k, pose) = camera();
    let lens = Distortion {
        k1: -0.25,
        k2: 0.05,
        ..Distortion::default()
    };
    let bent: Marks = marks(&k, &pose, 0.0, &mut Rng::new(1))
        .into_iter()
        .map(|(px, p)| (k.distort_point(px, &lens), p))
        .collect();
    let height = |cal: &FloorCalibration, fix: bool| {
        let click = |z: f64| {
            let px = k.distort_point(pixel(&k, &pose, [8.0, 2.5, z]), &lens);
            if fix {
                k.undistort_point(px, &lens)
            } else {
                px
            }
        };
        cal.height_above(click(0.0), click(1.8)).unwrap()
    };
    let straight: Marks = bent
        .iter()
        .map(|(px, p)| (k.undistort_point(*px, &lens), *p))
        .collect();
    let good = FloorCalibration::from_floor_points(&straight, &k).unwrap();
    assert!((height(&good, true) - 1.8).abs() < 1e-4);
    // Ignoring the lens costs centimetres, and the reprojection error shows it.
    match FloorCalibration::from_floor_points(&bent, &k) {
        Ok(bad) => {
            assert!(bad.reprojection_rms_px() > 2.0);
            assert!((height(&bad, false) - 1.8).abs() > 0.02);
        }
        Err(e) => assert!(matches!(e, CalibrationError::PoorFit { .. })),
    }
}

#[test]
fn bad_marks_are_refused() {
    let (k, pose) = camera();
    let good = marks(&k, &pose, 0.0, &mut Rng::new(1));
    let calibrate = |m: &Marks| FloorCalibration::from_floor_points(m, &k);
    assert_eq!(
        calibrate(&good[..3].to_vec()).unwrap_err(),
        CalibrationError::TooFewPoints { got: 3 }
    );
    let line: Marks = (0..6)
        .map(|i| {
            let p = [2.0 + f64::from(i), 3.0 + 0.5 * f64::from(i)];
            (pixel(&k, &pose, [p[0], p[1], 0.0]), p)
        })
        .collect();
    assert_eq!(calibrate(&line).unwrap_err(), CalibrationError::Degenerate);
    let same = vec![good[0]; 5];
    assert_eq!(calibrate(&same).unwrap_err(), CalibrationError::Degenerate);
    // Left and right swapped on the drawing.
    let mirrored: Marks = good.iter().map(|(px, p)| (*px, [-p[0], p[1]])).collect();
    assert_eq!(
        calibrate(&mirrored).unwrap_err(),
        CalibrationError::Mirrored
    );
    // One mark written down 2 m off.
    let mut typo = good.clone();
    typo[4].1[0] += 2.0;
    assert!(matches!(
        calibrate(&typo).unwrap_err(),
        CalibrationError::PoorFit { .. }
    ));
}

#[test]
fn sky_is_not_floor() {
    let (k, pose) = camera();
    let cal =
        FloorCalibration::from_floor_points(&marks(&k, &pose, 0.0, &mut Rng::new(1)), &k).unwrap();
    let above = pixel(&k, &pose, [60.0, 50.0, 6.0]);
    assert_eq!(cal.floor_point(above), None);
    assert_eq!(cal.height_above(above, above), None);
}
