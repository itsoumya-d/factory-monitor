//! Simulated depth images, and scale from the floor.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use site_scan::camera::Pose;
use site_scan::depth::{DepthError, anchor_to_floor};
use site_scan::math;
use site_scan::scene::{NoiseModel, SceneCamera, bottling_plant, render_depth, workshop};

/// A camera in the south-west corner of the workshop, looking at its middle.
fn corner_camera() -> SceneCamera {
    let mut cam = workshop().cameras.remove(0);
    cam.pose = Pose::look_at([0.2, 0.2, 2.9], [5.0, 4.0, 0.6]).unwrap();
    cam
}

/// World point seen at the pixel nearest to where `p` projects.
fn seen(view: &site_scan::depth::DepthView, p: [f64; 3]) -> [f64; 3] {
    let px = view.intrinsics.project(view.pose.to_camera(p)).unwrap();
    let (u, v) = (px[0].round(), px[1].round());
    let d = view.depth(u as usize, v as usize).unwrap();
    view.pose.to_world(view.intrinsics.unproject([u, v], d))
}

#[test]
fn clean_depth_lands_on_the_surfaces_that_were_drawn() {
    let scene = workshop();
    let view = render_depth(&scene, &corner_camera(), &NoiseModel::NONE);
    // Top of bench 1 (1.3 m), open floor, north wall, roof.
    assert!((seen(&view, [3.0, 1.7, 1.3])[2] - 1.3).abs() < 1e-3);
    assert!(seen(&view, [1.5, 6.5, 0.0])[2].abs() < 1e-3);
    assert!((seen(&view, [7.0, 8.0, 1.5])[1] - 8.0).abs() < 1e-3);
    assert!((seen(&view, [6.0, 5.0, 3.2])[2] - 3.2).abs() < 1e-3);
    // Through the open goods door the camera sees the ground outside.
    let out = seen(&view, [10.0, 4.9, 0.5]);
    assert!(out[0] > 10.0 && out[2].abs() < 1e-3);
    // Beside the door it sees the wall.
    assert!((seen(&view, [10.0, 6.5, 1.0])[0] - 10.0).abs() < 1e-3);
}

#[test]
fn noise_has_the_requested_size_and_is_repeatable() {
    let scene = workshop();
    let clean = render_depth(&scene, &corner_camera(), &NoiseModel::NONE);
    let noise = NoiseModel {
        rel_sigma: 0.015,
        scale_bias: 1.13,
        hole_rate: 0.03,
        seed: 5,
    };
    let noisy = render_depth(&scene, &corner_camera(), &noise);
    assert_eq!(noisy, render_depth(&scene, &corner_camera(), &noise));
    let ratios: Vec<f64> = clean
        .depth_m
        .iter()
        .zip(&noisy.depth_m)
        .filter(|(_, n)| **n > 0.0)
        .map(|(c, n)| f64::from(n / c))
        .collect();
    let mean = ratios.iter().sum::<f64>() / ratios.len() as f64;
    let var = ratios.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / ratios.len() as f64;
    assert!((mean - 1.13).abs() < 1e-3);
    assert!((var.sqrt() / 1.13 - 0.015).abs() < 5e-4);
    let holes = 1.0 - ratios.len() as f64 / clean.depth_m.len() as f64;
    assert!((holes - 0.03).abs() < 0.003, "{holes}");
    assert!((noisy.pose.t[2] - 2.9 * 1.13).abs() < 1e-9);
}

#[test]
fn the_floor_gives_a_wrongly_scaled_depth_map_its_size() {
    let scene = bottling_plant();
    for (i, cam) in scene.cameras.iter().enumerate() {
        let noise = NoiseModel {
            rel_sigma: 0.015,
            scale_bias: 1.31,
            hole_rate: 0.03,
            seed: i as u64,
        };
        let mut view = render_depth(&scene, cam, &noise);
        // A CCTV camera whose place is known, with learned depth of unknown scale.
        view.pose = cam.pose;
        let fixed = anchor_to_floor(&view, None, false).unwrap();
        assert!(
            (fixed.scale * 1.31 - 1.0).abs() < 0.003,
            "{} {}",
            cam.id,
            fixed.scale
        );
        // And an offset on top, as depth from an affine model has.
        for d in &mut view.depth_m {
            if *d > 0.0 {
                *d += 0.8;
            }
        }
        let fixed = anchor_to_floor(&view, None, true).unwrap();
        assert!(
            (fixed.scale * 1.31 - 1.0).abs() < 0.01,
            "{} {}",
            cam.id,
            fixed.scale
        );
        assert!(
            (fixed.shift_m + 0.8 / 1.31).abs() < 0.06,
            "{} {}",
            cam.id,
            fixed.shift_m
        );
    }
}

#[test]
fn a_mask_picks_the_floor_when_a_table_fills_the_view() {
    let scene = workshop();
    let mut view = render_depth(&scene, &corner_camera(), &NoiseModel::NONE);
    let k = view.intrinsics;
    let mask: Vec<bool> = (0..k.width * k.height)
        .map(|i| {
            let (u, v) = (i % k.width, i / k.width);
            view.depth(u, v).is_some_and(|d| {
                let p = view.pose.to_world(k.unproject([u as f64, v as f64], d));
                p[2].abs() < 1e-3
            })
        })
        .collect();
    for d in &mut view.depth_m {
        *d *= 0.4;
    }
    let fixed = anchor_to_floor(&view, Some(&mask), false).unwrap();
    assert!((fixed.scale - 2.5).abs() < 1e-3);
    assert!(fixed.inlier_share > 0.99);
}

#[test]
fn a_view_without_floor_is_refused() {
    let scene = workshop();
    let mut view = render_depth(&scene, &corner_camera(), &NoiseModel::NONE);
    let n = view.depth_m.len();
    // Every pixel sees something at a random distance.
    let mut rng = math::Rng::new(1);
    view.depth_m
        .iter_mut()
        .for_each(|d| *d = (1.0 + 9.0 * rng.uniform()) as f32);
    assert!(matches!(
        anchor_to_floor(&view, None, false),
        Err(DepthError::FloorNotFound { .. })
    ));
    view.depth_m.clear();
    assert_eq!(
        anchor_to_floor(&view, None, false),
        Err(DepthError::WrongSize {
            expected: n,
            got: 0
        })
    );
}
