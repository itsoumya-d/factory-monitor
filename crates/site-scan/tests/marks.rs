//! Photos marked by hand, scored against SIMULATED halls whose sizes are known.
//!
//! "Error" below is the distance from the truth, "95 %" the size that 95 of 100
//! tries stay under. Run with `--nocapture` to see the tables.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod shots;

use std::collections::BTreeMap;

use shots::{Hands, STEADY, Shot, rectangle, scan, shot};
use site_scan::camera::Distortion;
use site_scan::marks::{
    DoorMark, HeightMark, Lens, MarkError, MarkedScan, Photo, PhotoScan, ThingMark,
};
use site_scan::math::{Rng, median, quantile, sub};
use site_scan::measure::measure;
use site_scan::scene::{Scene, SceneBox, bottling_plant, truth_layout, workshop};
use site_scan::session::{Answer, Blocker, ConfirmedLayout, ScanSession, SessionError};
use site_scan::types::{
    Cell, MeasureKind, MeasureStatus, Measurement, Obb, Provenance, Rect, StationKind,
};

/// Taps 2 px off in a picture 1920 wide, tape marks 1 cm off. The module allows for
/// taps 3 px off at this size, so its margins should be a little too wide.
const REAL: Hands = Hands {
    tap_px: 2.0,
    tape_m: 0.01,
};
/// Exactly as bad as the module assumes.
const AS_ASSUMED: Hands = Hands {
    tap_px: 3.0,
    tape_m: 0.01,
};

/// Camera at `[x, y, height]`, looking along `heading` and `down`, in degrees.
fn aim(id: &str, eye: [f64; 3], heading: f64, down: f64, hfov: f64, marks: &[[f64; 2]]) -> Shot {
    let (sin, cos) = heading.to_radians().sin_cos();
    let target = [eye[0] + cos, eye[1] + sin, eye[2] - down.to_radians().tan()];
    shot(id, eye, target, hfov, marks)
}

/// Three cameras just under the 3.2 m roof. The third sees no piece of open floor
/// big enough for a rectangle, so spots along the aisles were taped instead.
fn workshop_cameras() -> Vec<Shot> {
    let aisles = [
        [1.6, 2.0],
        [1.5, 3.2],
        [1.6, 4.4],
        [1.6, 6.5],
        [3.0, 5.5],
        [5.0, 6.7],
    ];
    vec![
        aim(
            "gate",
            [9.8, 0.3, 2.9],
            135.0,
            36.0,
            85.0,
            &rectangle([7.3, 2.1, 9.3, 4.6]),
        ),
        aim(
            "racks",
            [0.8, 7.8, 2.9],
            300.0,
            36.0,
            85.0,
            &rectangle([1.7, 4.5, 4.2, 6.5]),
        ),
        aim("benches", [0.3, 0.8, 2.9], 45.0, 36.0, 85.0, &aisles),
    ]
}

/// A phone held at 1.6 m in two places of the workshop.
fn workshop_phone() -> Vec<Shot> {
    vec![
        aim(
            "one",
            [9.8, 0.8, 1.6],
            120.0,
            28.0,
            69.0,
            &rectangle([7.4, 2.6, 9.9, 4.6]),
        ),
        aim(
            "two",
            [0.3, 7.8, 1.6],
            315.0,
            20.0,
            69.0,
            &rectangle([1.6, 3.9, 3.6, 6.3]),
        ),
    ]
}

/// CCTV at 3.5 m along the walls, each with a 4 x 3 m rectangle on the floor.
fn plant_cameras() -> Vec<Shot> {
    let cam = |id, x, y, heading, down, r| aim(id, [x, y, 3.5], heading, down, 85.0, &rectangle(r));
    vec![
        cam("a", 23.3, 12.3, 225.0, 28.0, [19.3, 5.7, 22.3, 9.7]),
        cam("b", 23.3, 1.3, 135.0, 28.0, [20.4, 6.2, 23.4, 10.2]),
        cam("c", 0.3, 4.3, 45.0, 28.0, [0.2, 8.0, 4.2, 11.0]),
        cam("d", 19.3, 0.3, 135.0, 28.0, [11.6, 0.2, 15.6, 3.2]),
        cam("e", 5.3, 15.3, 285.0, 28.0, [2.3, 5.2, 5.3, 9.2]),
        cam("f", 20.3, 0.3, 45.0, 36.0, [21.0, 2.6, 23.0, 5.6]),
    ]
}

fn plant_phone() -> Vec<Shot> {
    let cam = |id, x, y, heading, r| aim(id, [x, y, 1.6], heading, 12.0, 69.0, &rectangle(r));
    vec![
        cam("a", 23.3, 12.3, 225.0, [19.0, 5.9, 22.0, 9.9]),
        cam("b", 12.3, 0.3, 45.0, [13.7, 2.6, 16.7, 6.6]),
        cam("c", 0.3, 4.3, 60.0, [0.3, 7.3, 4.3, 10.3]),
    ]
}

fn degrees_across(s: &Shot) -> f64 {
    2.0 * (s.k.width as f64 / 2.0 / s.k.fx).atan().to_degrees()
}

fn size<'a>(sizes: &'a [Measurement], id: &str) -> &'a Measurement {
    sizes
        .iter()
        .find(|m| m.id == id)
        .unwrap_or_else(|| panic!("no size {id}"))
}

/// The same gap with its two things named the other way round.
fn turned_round(id: &str) -> Option<String> {
    let (a, b) = id
        .strip_prefix("gap:")?
        .strip_suffix(":width")?
        .split_once('~')?;
    Some(format!("gap:{b}~{a}:width"))
}

/// Difference from the truth and claimed error of one size in one try.
struct Try {
    off: f64,
    sigma: f64,
}

#[derive(Default)]
struct Score {
    /// By size: its kind, its distance from the camera, and the tries.
    sizes: BTreeMap<String, (&'static str, f64, Vec<Try>)>,
    lens_off_deg: Vec<f64>,
    lens_covered: usize,
    /// Floor called free where a marked machine really stands, share of all floor.
    wrong_free: Vec<f64>,
    unknown: Vec<f64>,
    /// Tries in which the owner would have been asked to mark something again.
    refused: Vec<MarkError>,
}

fn true_sizes(scene: &Scene) -> BTreeMap<String, Measurement> {
    let truth = truth_layout(scene);
    let all = measure(&truth, 0.0).into_iter();
    all.map(|m| (m.id.clone(), m)).collect()
}

fn marked(r: &MarkedScan, id: &str) -> bool {
    r.things.iter().any(|t| t.id == id)
}

fn kind_of(m: &Measurement) -> &'static str {
    match m.kind {
        MeasureKind::GapWidth => "gap",
        MeasureKind::StationHeight => "height",
        MeasureKind::StationLength | MeasureKind::StationWidth => "side",
        MeasureKind::DoorWidth => "door",
        _ => "ceiling",
    }
}

/// The true value of a size, also when a gap is named the other way round.
fn truth_of(truth: &BTreeMap<String, Measurement>, id: &str) -> Option<f64> {
    let m = truth.get(id).or_else(|| truth.get(&turned_round(id)?))?;
    Some(m.value_m)
}

/// An owner who tapes whatever is asked, always right, until the map is accepted or
/// something other than a missing length is in the way. Returns how often they taped.
fn answer_all(
    session: &mut ScanSession,
    truth: &BTreeMap<String, Measurement>,
) -> (usize, Result<ConfirmedLayout, Vec<Blocker>>) {
    let mut taped = 0;
    loop {
        let done = session.finalise();
        let short = |b: &Blocker| matches!(b, Blocker::NeedMoreLengths { .. });
        if !matches!(&done, Err(b) if b.iter().any(short)) {
            return (taped, done);
        }
        let asked = session.questions(&[]);
        let before = taped;
        for q in asked {
            if let Some(v) = truth_of(truth, &q.measurement_id) {
                session
                    .answer(&q.measurement_id, Answer::Measured(v))
                    .unwrap();
                taped += 1;
            }
        }
        if taped == before || taped > 20 {
            return (taped, done);
        }
    }
}

/// Marks the photos 200 times, each time with other small slips.
fn score(scene: &Scene, shots: &[Shot], hands: Hands) -> Score {
    let truth = true_sizes(scene);
    let mut rng = Rng::new(2024);
    let mut out = Score::default();
    for round in 0..200 {
        let r = match scan(scene, shots, Lens::Unknown, hands, &mut rng).read() {
            Ok(r) => r,
            Err(e) => {
                out.refused.push(e);
                continue;
            }
        };
        for (p, s) in r.photos.iter().zip(shots) {
            let off = (p.hfov_deg - degrees_across(s)).abs();
            out.lens_covered += usize::from(off <= 2.0 * p.hfov_sigma_deg);
            out.lens_off_deg.push(off);
        }
        // The owner here draws round all floor in the picture, also where a machine
        // stands that no photo shows well enough to mark. Then this would flatter.
        if r.things.len() == scene.boxes.len() + scene.zones.len() {
            out.unknown.push(r.layout.unknown_share());
        }
        // Looking at every cell takes longer than the rest together.
        if round % 5 == 0 {
            let g = &r.layout.grid;
            let on_machine = (0..g.cells.len()).filter(|&i| {
                let c = g.center(i % g.nx, i / g.nx);
                let on = |b: &&SceneBox| b.footprint.contains(c);
                // What nobody marked is the owner's to draw round, not ours to find.
                g.cells[i] == Cell::Free
                    && scene
                        .boxes
                        .iter()
                        .find(on)
                        .is_some_and(|b| marked(&r, &b.id))
            });
            out.wrong_free
                .push(on_machine.count() as f64 / g.cells.len() as f64);
        }
        for m in r.session().measurements() {
            let given = [
                MeasureKind::RoomLength,
                MeasureKind::RoomWidth,
                MeasureKind::Reference,
            ];
            let turned = turned_round(&m.id).filter(|id| truth.contains_key(id));
            let id = turned.unwrap_or_else(|| m.id.clone());
            let Some(want) = truth.get(&id).filter(|_| !given.contains(&m.kind)) else {
                continue;
            };
            // How far off the camera was that saw it. Ceilings and doors: the nearest.
            let photo = r
                .things
                .iter()
                .find(|t| m.subject.split('~').next() == Some(&t.id));
            let middle = [0, 1].map(|i| (want.line[0][i] + want.line[1][i]) / 2.0);
            let far = shots
                .iter()
                .filter(|s| photo.is_none_or(|t| t.photo == s.id))
                .map(|s| (s.eye()[0] - middle[0]).hypot(s.eye()[1] - middle[1]))
                .fold(f64::INFINITY, f64::min);
            let entry = (kind_of(want), far, Vec::new());
            out.sizes.entry(id).or_insert(entry).2.push(Try {
                off: m.value_m - want.value_m,
                sigma: m.sigma_m,
            });
        }
    }
    out
}

impl Score {
    /// Middle and 95 % error in metres of the sizes of one kind between two distances.
    fn error(&self, kind: &str, from: f64, to: f64) -> Option<(usize, f64, f64)> {
        let picked = self.sizes.values();
        let mut off: Vec<f64> = picked
            .filter(|s| s.0 == kind && s.1 >= from && s.1 < to)
            .flat_map(|s| s.2.iter().map(|t| t.off.abs()))
            .collect();
        let n = off.len();
        Some((n, median(&mut off)?, quantile(&mut off, 0.95)?))
    }

    fn lens_error(&self) -> (f64, f64) {
        let mut off = self.lens_off_deg.clone();
        (median(&mut off).unwrap(), quantile(&mut off, 0.95).unwrap())
    }

    fn table(&self, title: &str) {
        println!("{title}");
        let (middle, most) = self.lens_error();
        println!("  lens angle: middle {middle:.2}, 95 % {most:.2} degrees");
        for kind in ["side", "height", "gap", "door", "ceiling"] {
            for (from, to) in [(0.0, 5.0), (5.0, 10.0), (10.0, 99.0)] {
                if let Some((n, middle, most)) = self.error(kind, from, to) {
                    println!(
                        "  {kind:8} {from:>2} to {to:>2} m: n {n:5}, middle {:5.1} cm, 95 % {:5.1} cm",
                        100.0 * middle,
                        100.0 * most
                    );
                }
            }
        }
        let tries: Vec<&Try> = self.sizes.values().flat_map(|s| &s.2).collect();
        let share = |f: &dyn Fn(&Try) -> bool| {
            tries.iter().filter(|t| f(t)).count() as f64 / tries.len() as f64
        };
        println!(
            "  within 2 sigma {:.3}, lower bound above the truth {:.4}, refused {}, unknown floor {:.2?}",
            share(&|t| t.off.abs() <= 2.0 * t.sigma),
            share(&|t| t.off > 2.0 * t.sigma),
            self.refused.len(),
            median(&mut self.unknown.clone())
        );
    }

    /// The promises that hold for every hall and camera height, size by size.
    fn keeps_its_word(&self) {
        assert!(self.refused.len() <= 4, "{:?}", self.refused);
        for (id, (_, _, tries)) in &self.sizes {
            // A gap that is found only now and then says little.
            if tries.len() < 100 {
                continue;
            }
            let share = |f: &dyn Fn(&Try) -> bool| {
                tries.iter().filter(|t| f(t)).count() as f64 / tries.len() as f64
            };
            let inside = share(&|t| t.off.abs() <= 2.0 * t.sigma);
            let above = share(&|t| t.off > 2.0 * t.sigma);
            assert!(inside >= 0.9, "{id}: only {inside:.3} within 2 sigma");
            assert!(
                above < 0.05,
                "{id}: {above:.3} of the lower bounds too high"
            );
        }
        let covered = self.lens_covered as f64 / self.lens_off_deg.len() as f64;
        assert!(covered >= 0.9, "lens angle: {covered:.3}");
        let wrong = quantile(&mut self.wrong_free.clone(), 0.95).unwrap();
        assert!(wrong < 0.002, "{wrong} of the hall wrongly called free");
    }

    /// 95 % error stays under a limit, in metres.
    fn stays_under(&self, kind: &str, from: f64, to: f64, limit: f64) {
        let (_, _, most) = self.error(kind, from, to).unwrap();
        assert!(most < limit, "{kind} at {from} to {to} m: {most:.3}");
    }
}

// The limits below are what came out, rounded up a little. They are here to notice
// when something gets worse, not as a goal that was set beforehand.

#[test]
fn a_phone_at_eye_height_in_a_workshop() {
    let s = score(&workshop(), &workshop_phone(), REAL);
    s.table("workshop, 2 phone photos from 1.6 m, 2.5 x 2 m rectangle");
    s.keeps_its_word();
    s.stays_under("side", 0.0, 10.0, 0.08);
    s.stays_under("height", 0.0, 10.0, 0.02);
    s.stays_under("gap", 0.0, 10.0, 0.10);
}

#[test]
fn cameras_under_the_roof_of_a_workshop() {
    let s = score(&workshop(), &workshop_cameras(), REAL);
    s.table("workshop, 3 cameras at 2.9 m, 2.5 x 2 m rectangle");
    s.keeps_its_word();
    s.stays_under("side", 0.0, 10.0, 0.12);
    s.stays_under("height", 0.0, 10.0, 0.06);
    s.stays_under("gap", 0.0, 10.0, 0.13);
}

#[test]
fn a_phone_at_eye_height_in_a_plant() {
    let s = score(&bottling_plant(), &plant_phone(), REAL);
    s.table("plant, 3 phone photos from 1.6 m, 4 x 3 m rectangle");
    s.keeps_its_word();
    s.stays_under("side", 0.0, 10.0, 0.20);
    s.stays_under("height", 0.0, 10.0, 0.04);
    s.stays_under("gap", 0.0, 10.0, 0.13);
}

#[test]
fn cctv_in_the_corners_of_a_plant() {
    let s = score(&bottling_plant(), &plant_cameras(), REAL);
    s.table("plant, 6 cameras at 3.5 m, 4 x 3 m rectangle");
    s.keeps_its_word();
    s.stays_under("side", 0.0, 10.0, 0.18);
    s.stays_under("height", 0.0, 10.0, 0.08);
    s.stays_under("gap", 0.0, 10.0, 0.20);
}

#[test]
fn hands_exactly_as_shaky_as_assumed_still_fall_within_the_margins() {
    let s = score(&workshop(), &workshop_cameras(), AS_ASSUMED);
    s.table("workshop, 3 cameras at 2.9 m, taps 3 px off");
    s.keeps_its_word();
}

/// One photo from a step ladder: a bench, a rack and the aisle between them.
fn one_photo() -> Shot {
    let mut s = aim(
        "aisle",
        [8.3, 4.3, 2.2],
        165.0,
        20.0,
        69.0,
        &rectangle([2.4, 4.1, 3.9, 6.1]),
    );
    s.floor = Some(rectangle([2.2, 3.8, 5.4, 7.4]));
    s
}

/// The simplest use: one photo, one taped rectangle, nothing said about the hall.
fn one_photo_marked(hands: Hands, seed: u64) -> PhotoScan {
    let mut scan = scan(
        &workshop(),
        &[one_photo()],
        Lens::Unknown,
        hands,
        &mut Rng::new(seed),
    );
    scan.hall = None;
    let p = &mut scan.photos[0];
    p.things
        .retain(|t| ["bench_2", "ready_rack"].contains(&t.id.as_str()));
    p.doors.clear();
    p.ceiling = None;
    scan
}

fn sigma_share(m: &Measurement) -> f64 {
    m.sigma_m / m.value_m
}

#[test]
fn clean_taps_give_back_the_scene() {
    let scene = workshop();
    let truth = true_sizes(&scene);
    let shots = workshop_cameras();
    let r = scan(&scene, &shots, Lens::Unknown, STEADY, &mut Rng::new(1))
        .read()
        .unwrap();
    assert_eq!(
        r.layout.provenance,
        Provenance::CameraModel {
            model: "sizes marked by hand on a photo".into()
        }
    );
    for (p, s) in r.photos.iter().zip(&shots) {
        assert!((p.hfov_deg - 85.0).abs() < 0.01, "{p:?}");
        assert!((p.camera_height_m - s.eye()[2]).abs() < 1e-3);
        assert!(p.marks_rms_px < 0.01);
    }
    assert_eq!(
        r.layout.stations.len(),
        scene.boxes.len() + scene.zones.len()
    );
    for st in &r.layout.stations {
        // Length and width may change places, but not the outline.
        let (want, height) = scene
            .boxes
            .iter()
            .map(|b| (&b.id, b.footprint, b.height_m))
            .chain(scene.zones.iter().map(|z| (&z.id, z.footprint, 0.0)))
            .find(|b| *b.0 == st.id)
            .map(|b| (b.1, b.2))
            .unwrap();
        for c in st.footprint.corners() {
            let near = want.corners().map(|w| (w[0] - c[0]).hypot(w[1] - c[1]));
            assert!(
                near.into_iter().fold(f64::INFINITY, f64::min) < 2e-3,
                "{}",
                st.id
            );
        }
        assert!((st.height_m - height).abs() < 2e-3, "{}", st.id);
        assert!(st.footprint.yaw.abs() <= std::f64::consts::FRAC_PI_4 + 1e-6);
    }
    for m in r.session().measurements() {
        if let Some(want) = truth_of(&truth, &m.id) {
            assert!((m.value_m - want).abs() < 5e-3, "{}: {}", m.id, m.value_m);
        }
    }
}

#[test]
fn one_photo_and_a_taped_length_each_way_are_enough_for_a_small_area() {
    let truth = true_sizes(&workshop());
    let gap = "bench_2~ready_rack";
    let (mut accepted, mut too_high) = (0, 0);
    let mut holdout = Vec::new();
    for seed in 0..40 {
        let r = one_photo_marked(REAL, seed).read().unwrap();
        // Nobody said where the walls are, so nothing is measured up to one.
        assert_eq!(r.layout.gaps.len(), 1);
        assert_eq!(r.layout.gaps[0].id, gap);
        let mut session = r.session();
        // The taped rectangle is on the list, as a reading that is in already.
        let sizes = session.measurements();
        let sides = ["length", "width"].map(|p| size(&sizes, &format!("reference:aisle:{p}")));
        assert_eq!(sides.map(|m| m.value_m), [2.0, 1.5]);
        assert!(
            sides
                .iter()
                .all(|m| matches!(m.status, MeasureStatus::Corrected { .. }))
        );
        assert_eq!(session.holdout_error(), None);
        assert_eq!(
            session.finalise().unwrap_err()[0],
            Blocker::NeedMoreLengths { have: 1, need: 3 }
        );
        let asked = session.questions(&[0.9, 1.4]);
        assert_eq!(asked.len(), 2, "{asked:?}");
        let along = [0, 1].map(|i| {
            assert!(!asked[i].measurement_id.starts_with("reference"));
            let picked = size(&sizes, &asked[i].measurement_id);
            assert!(sigma_share(picked) < 0.05);
            let d = sub(picked.line[1], picked.line[0]);
            d[0].abs() > d[1].abs()
        });
        assert_ne!(along[0], along[1], "{asked:?}");

        let (taped, done) = answer_all(&mut session, &truth);
        assert_eq!(taped, 2);
        // The one independent check: what the photo made of a length it wasn't told.
        holdout.push(session.holdout_error().unwrap());
        match done {
            Ok(c) => {
                accepted += 1;
                let low = c.gap_width_lower(gap).unwrap();
                too_high += usize::from(low > 3.6);
                assert!((3.0..3.7).contains(&low), "{low}");
                assert!((c.scale() - 1.0).abs() < 0.03, "{}", c.scale());
                assert_eq!(c.layout().stations.len(), 2);
            }
            // Now and then the vague edges eat up too much floor.
            Err(b) => assert!(matches!(b[..], [Blocker::TooMuchUnknown { .. }]), "{b:?}"),
        }
    }
    let most = quantile(&mut holdout.clone(), 0.95).unwrap();
    println!(
        "one photo from 2.2 m: {accepted} of 40 accepted, check length off by {:.3} (middle), {most:.3} (95 %)",
        median(&mut holdout).unwrap()
    );
    assert!(accepted >= 36, "{accepted}");
    assert!(too_high <= 1, "{too_high}");
    assert!(most < 0.05);
}

#[test]
fn three_cameras_make_a_whole_workshop_that_robots_may_be_planned_on() {
    let scene = workshop();
    let truth = true_sizes(&scene);
    let mut rng = Rng::new(5);
    let (mut lows, mut high) = (0, 0);
    for _ in 0..10 {
        let read = scan(&scene, &workshop_cameras(), Lens::Unknown, REAL, &mut rng)
            .read()
            .unwrap();
        let mut session = read.session();
        let (taped, done) = answer_all(&mut session, &truth);
        // A check each way for each photo, fewer where a size was seen from two.
        assert!((4..=6).contains(&taped), "{taped}");
        let done = done.unwrap();
        let sizes = done.measurements();
        assert_eq!(size(sizes, "room:length").value_m, 10.0);
        assert_eq!(size(sizes, "room:width").value_m, 8.0);
        for g in &done.layout().gaps {
            let Some(want) = truth_of(&truth, &format!("gap:{}:width", g.id)) else {
                continue;
            };
            lows += 1;
            high += usize::from(done.gap_width_lower(&g.id).unwrap() > want);
        }
        for d in &scene.doors {
            let low = done.door_width_lower(&d.id).unwrap();
            assert!(low < d.width_m() + 0.02 && low > 0.6 * d.width_m(), "{low}");
            assert_eq!(done.layout().door(&d.id).unwrap().is_exit, d.is_exit);
        }
        assert!(done.layout().unknown_share() < 0.25);
    }
    println!("whole workshop: {high} of {lows} lower bounds of gaps above the truth");
    assert!(lows > 100 && 20 * high < lows);
}

#[test]
fn two_photos_from_eye_height_leave_too_much_unseen() {
    let scene = workshop();
    let read = scan(
        &scene,
        &workshop_phone(),
        Lens::Unknown,
        REAL,
        &mut Rng::new(1),
    )
    .read();
    let (_, done) = answer_all(&mut read.unwrap().session(), &true_sizes(&scene));
    assert!(matches!(
        done.unwrap_err()[..],
        [Blocker::TooMuchUnknown { .. }]
    ));
}

fn disputed(blockers: &[Blocker]) -> Vec<&str> {
    let names = blockers.iter().filter_map(|b| match b {
        Blocker::Disagreement { measurement_id, .. } => Some(measurement_id.as_str()),
        _ => None,
    });
    names.collect()
}

#[test]
fn a_wrong_check_length_is_blocked() {
    let mut session = one_photo_marked(REAL, 3).read().unwrap().session();
    let id = session.questions(&[])[0].measurement_id.clone();
    let right = truth_of(&true_sizes(&workshop()), &id).unwrap();
    for wrong in [0.75 * right, 1.3 * right, right / 0.3048] {
        session.answer(&id, Answer::Measured(wrong)).unwrap();
        let b = session.finalise().unwrap_err();
        // With two readings nobody can tell which one is wrong, so both are named.
        assert_eq!(
            disputed(&b),
            ["reference:aisle:length", id.as_str()],
            "{b:?}"
        );
        let asked = session.questions(&[]);
        assert!(asked.iter().any(|q| q.measurement_id == id));
        assert!(asked[0].prompt.contains("marks on the floor"));
    }
    session.answer(&id, Answer::Measured(right)).unwrap();
    let (_, done) = answer_all(&mut session, &true_sizes(&workshop()));
    assert!(done.is_ok());
}

#[test]
fn a_side_typed_three_times_too_long_is_never_planned_on() {
    // The photo can hide it: a lens of 25 degrees makes a floor three times as deep
    // look the same. A height, or a length the other way, then still fits.
    let scene = hall_with_a_crate(5.0);
    let truth = true_sizes(&scene);
    // Straight along the rectangle, which tells least about the lens.
    let floor = rectangle([3.2, 2.8, 5.2, 4.4]);
    let shot = aim("aisle", [0.3, 3.6, 2.3], 0.0, 22.0, 70.0, &floor);
    let mut got_past_the_photo = 0;
    for (axis, factor) in [(0, 3.0), (0, 1.0 / 3.0), (1, 3.0), (1, 1.0 / 3.0)] {
        for seed in 0..10 {
            let shots = std::slice::from_ref(&shot);
            let mut p = scan(&scene, shots, Lens::Unknown, REAL, &mut Rng::new(seed));
            p.hall = None;
            let from = p.photos[0].floor_marks[0].floor_m[axis];
            for m in &mut p.photos[0].floor_marks {
                m.floor_m[axis] = from + factor * (m.floor_m[axis] - from);
            }
            let Ok(read) = p.read() else { continue };
            got_past_the_photo += 1;
            let (_, done) = answer_all(&mut read.session(), &truth);
            let Err(blockers) = done else {
                panic!("planned on a stretched map");
            };
            assert!(!disputed(&blockers).is_empty(), "{blockers:?}");
        }
    }
    println!("{got_past_the_photo} of 40 got past the photo");
    assert!(got_past_the_photo > 0, "nothing was tried");
}

#[test]
fn a_rectangle_taped_wrong_shows_up_at_the_check() {
    let truth = true_sizes(&workshop());
    let mut p = one_photo_marked(REAL, 4);
    // Both sides a fifth too long, as with a folding rule that slipped: the picture
    // itself can't show it.
    for m in &mut p.photos[0].floor_marks {
        m.floor_m = m.floor_m.map(|v| 1.2 * v);
    }
    let mut session = p.read().unwrap().session();
    let first = session.questions(&[])[0].measurement_id.clone();
    let right = truth_of(&truth, &first).unwrap();
    session.answer(&first, Answer::Measured(right)).unwrap();
    let b = session.finalise().unwrap_err();
    assert_eq!(disputed(&b), ["reference:aisle:length", first.as_str()]);
    // Another right length settles which of the two was wrong. It stays blocked.
    let (_, done) = answer_all(&mut session, &truth);
    assert_eq!(disputed(&done.unwrap_err()), ["reference:aisle:length"]);
    // The map was built on that length, so it can't be changed afterwards.
    let e = session
        .answer("reference:aisle:length", Answer::Measured(1.66))
        .unwrap_err();
    assert_eq!(
        e,
        SessionError::AlreadyTaped("reference:aisle:length".into())
    );
    assert!(
        session
            .answer("reference:aisle:length", Answer::LooksRight)
            .is_err()
    );
}

#[test]
fn one_side_of_the_rectangle_written_down_wrong_does_little_harm() {
    // This is the hardest slip to notice: the lens angle and the slant can hide a part
    // of it, and one check length may lie across the wrong direction.
    let scene = workshop();
    let truth = true_sizes(&scene);
    for (factor, limit) in [(0.8, 0), (0.9, 5), (0.95, 5), (1.05, 5), (1.1, 5), (1.2, 0)] {
        let mut rng = Rng::new(9);
        let (mut refused, mut high, mut worst) = (0, 0, 0.0_f64);
        let mut lows = 0;
        for (round, shots) in [&workshop_phone()[..1], &workshop_phone()[1..]]
            .into_iter()
            .cycle()
            .take(24)
            .enumerate()
        {
            let axis = round / 2 % 2;
            let mut p = scan(&scene, shots, Lens::Unknown, REAL, &mut rng);
            let from = p.photos[0].floor_marks[0].floor_m[axis];
            for m in &mut p.photos[0].floor_marks {
                m.floor_m[axis] = from + factor * (m.floor_m[axis] - from);
            }
            let Ok(r) = p.read() else {
                refused += 1;
                continue;
            };
            let mut session = r.session();
            let _ = answer_all(&mut session, &truth);
            // One photo leaves much floor unseen. Look at the sizes all the same.
            for m in session.measurements() {
                if m.kind != MeasureKind::GapWidth {
                    continue;
                }
                let Some(want) = truth_of(&truth, &m.id) else {
                    continue;
                };
                let over = (m.value_m - 2.0 * m.sigma_m) / want - 1.0;
                lows += 1;
                high += usize::from(over > 0.0);
                worst = worst.max(over);
            }
        }
        println!(
            "one side x {factor}: refused {refused} of 24, lower bounds too high {high} of {lows}, by up to {worst:.3}"
        );
        assert!(100 * high <= limit * lows, "{high} of {lows}");
        if limit == 0 {
            assert_eq!(refused, 24);
        }
    }
}

/// An empty 16 x 8 m hall with one crate, 2 x 1 x 0.8 m, whose near end is `far`
/// metres from a camera at the west wall.
fn hall_with_a_crate(far: f64) -> Scene {
    let mut scene = workshop();
    scene.size = [16.0, 8.0];
    scene.zones.clear();
    scene.doors.clear();
    scene.boxes.truncate(1);
    let b = &mut scene.boxes[0];
    b.id = "crate".into();
    b.footprint = Obb {
        center: [0.3 + far + 1.0, 3.0],
        half: [1.0, 0.5],
        yaw: 0.0,
    };
    b.height_m = 0.8;
    scene
}

/// What 200 tries make of the crate from one place.
struct CrateScore {
    refused: usize,
    /// 95 % errors: lens angle in degrees, length of the crate in metres.
    lens_deg: f64,
    length_m: f64,
    /// What the module itself says about that length, one standard deviation.
    claimed_m: f64,
}

fn score_crate(shot: &Shot, far: f64, lens: Lens) -> CrateScore {
    let scene = hall_with_a_crate(far);
    let mut rng = Rng::new(77);
    let (mut angle, mut length, mut claimed) = (Vec::new(), Vec::new(), Vec::new());
    let mut refused = 0;
    for _ in 0..200 {
        let Ok(r) = scan(&scene, std::slice::from_ref(shot), lens, REAL, &mut rng).read() else {
            refused += 1;
            continue;
        };
        angle.push((r.photos[0].hfov_deg - degrees_across(shot)).abs());
        let sizes = r.session().measurements();
        let m = size(&sizes, "station:crate:length");
        length.push((m.value_m - 2.0).abs());
        claimed.push(m.sigma_m);
    }
    CrateScore {
        refused,
        lens_deg: quantile(&mut angle, 0.95).unwrap(),
        length_m: quantile(&mut length, 0.95).unwrap(),
        claimed_m: median(&mut claimed).unwrap(),
    }
}

#[test]
fn a_bigger_rectangle_shows_the_lens_better() {
    let mut last = f64::INFINITY;
    for (a, b) in [(1.5, 1.0), (2.0, 1.5), (3.0, 2.5)] {
        let marks = rectangle([6.2 - a, 4.0 - b / 2.0, 6.2, 4.0 + b / 2.0]);
        let s = aim("p", [0.3, 4.0, 2.2], 0.0, 24.0, 69.0, &marks);
        let worked_out = score_crate(&s, 6.0, Lens::Unknown);
        let typed = score_crate(&s, 6.0, Lens::HorizontalFovDeg(69.0));
        println!(
            "rectangle {a} x {b} m: refused {} of 200, lens angle off by {:.1} degrees, a 2 m side 6 m away by {:.1} cm, with the lens angle typed in {:.1} cm (95 %)",
            worked_out.refused,
            worked_out.lens_deg,
            100.0 * worked_out.length_m,
            100.0 * typed.length_m
        );
        assert_eq!(typed.refused, 0);
        assert!(worked_out.lens_deg < 0.7 * last, "after {last}");
        last = worked_out.lens_deg;
    }
    assert!(last < 3.0, "{last}");
}

#[test]
fn a_low_camera_measures_far_things_worse() {
    let mut claimed = BTreeMap::new();
    for (height, down) in [(1.6, 14.0), (3.5, 24.0)] {
        for far in [4.0, 7.0, 10.0] {
            let marks = rectangle([4.0, 3.9, 7.0, 5.9]);
            let s = aim("p", [0.3, 4.6, height], 0.0, down, 69.0, &marks);
            let c = score_crate(&s, far, Lens::Unknown);
            println!(
                "camera at {height} m, thing {far} m away: a 2 m side in depth off by {:.1} cm (95 %)",
                100.0 * c.length_m
            );
            assert_eq!(c.refused, 0);
            assert!(c.length_m < 2.0 * c.claimed_m);
            claimed.insert((height as i32, far as i32), c.claimed_m);
        }
    }
    assert!(claimed[&(1, 10)] > 2.0 * claimed[&(1, 4)]);
    assert!(claimed[&(1, 10)] > 1.5 * claimed[&(3, 10)]);
}

#[test]
fn the_roof_is_measured_from_the_floor_straight_below() {
    // A camera that looks almost level sees the foot and the top of the far wall.
    let mut scene = hall_with_a_crate(4.0);
    scene.size = [9.0, 8.0];
    let truth = truth_layout(&scene).ceiling_m.unwrap();
    assert_eq!(truth, 3.2);
    let marks = rectangle([5.0, 3.9, 8.0, 5.9]);
    let s = aim("p", [0.3, 4.6, 2.0], 0.0, 6.0, 69.0, &marks);
    let mut rng = Rng::new(6);
    let (mut off, mut inside, mut too_high) = (Vec::new(), 0, 0);
    for _ in 0..200 {
        let r = scan(
            &scene,
            std::slice::from_ref(&s),
            Lens::Unknown,
            REAL,
            &mut rng,
        );
        let sizes = r.read().unwrap().session().measurements();
        let m = size(&sizes, "room:ceiling");
        off.push((m.value_m - truth).abs());
        inside += usize::from((m.value_m - truth).abs() <= 2.0 * m.sigma_m);
        too_high += usize::from(m.value_m - 2.0 * m.sigma_m > truth);
    }
    println!(
        "roof 3.2 m high, 8.7 m away: middle {:.1} cm, 95 % {:.1} cm",
        100.0 * median(&mut off).unwrap(),
        100.0 * quantile(&mut off, 0.95).unwrap()
    );
    assert!(inside >= 180 && too_high < 10, "{inside} {too_high}");
    assert!(quantile(&mut off, 0.95).unwrap() < 0.12);
}

fn crate_by_hand(base: [[f64; 2]; 3], top: [f64; 2]) -> ThingMark {
    ThingMark {
        id: "crate".into(),
        label: "Crate".into(),
        kind: StationKind::Storage,
        stage: None,
        work_height_m: None,
        base: base.to_vec(),
        top,
        top_over: 1,
    }
}

#[test]
fn a_photo_from_straight_above_needs_the_lens_angle() {
    let scene = hall_with_a_crate(6.0);
    // As good as straight down: the rectangle has no far and near side.
    let marks = rectangle([4.0, 3.0, 5.0, 4.0]);
    let s = shot("p", [4.5, 3.5, 2.8], [4.5001, 3.5, 0.0], 85.0, &marks);
    let read = |lens| {
        let mut p = scan(
            &scene,
            std::slice::from_ref(&s),
            lens,
            REAL,
            &mut Rng::new(1),
        );
        let see = |x: f64, y: f64, z: f64| s.see([x, y, z]).unwrap();
        p.photos[0].things = vec![crate_by_hand(
            [see(3.2, 2.7, 0.0), see(4.2, 2.7, 0.0), see(4.2, 3.3, 0.0)],
            see(4.2, 2.7, 0.4),
        )];
        p.photos[0].ceiling = None;
        p.read()
    };
    let e = read(Lens::Unknown).unwrap_err();
    assert_eq!(e, MarkError::LensUnclear { photo: "p".into() });
    assert!(e.to_string().contains("type in the lens angle"));
    let r = read(Lens::HorizontalFovDeg(85.0)).unwrap();
    assert!(
        (r.photos[0].camera_height_m - 2.8).abs() < 0.15,
        "{:?}",
        r.photos
    );
}

#[test]
fn only_floor_that_was_drawn_and_seen_is_free() {
    let r = one_photo_marked(STEADY, 1).read().unwrap();
    let g = &r.layout.grid;
    assert_eq!(g.at([4.0, 5.6]), Cell::Free);
    assert_eq!(g.at([3.3, 3.4]), Cell::Occupied);
    // On the map and clear in truth, but outside the outline.
    assert_eq!(g.at([4.9, 3.4]), Cell::Unknown);
    // Right beside the bench: its edge may be there.
    assert_eq!(g.at([3.3, 3.83]), Cell::Unknown);
    let around: Vec<Cell> = (0..g.nx).map(|ix| g.cells[ix]).collect();
    assert!(around.iter().all(|c| *c != Cell::Free));
    assert!(!r.layout.wall_seen("wall:south") && !r.layout.wall_seen("wall:east"));

    // A crate hides the floor behind it, drawn round or not. At half the height of
    // the camera it throws a shadow as long again as the distance: its far corner at
    // (6.3, 3.5) from (0.3, 4.5) reaches (12.3, 2.5).
    let scene = hall_with_a_crate(4.0);
    let marks = rectangle([3.0, 4.2, 5.5, 6.0]);
    let s = aim("p", [0.3, 4.5, 1.6], 0.0, 14.0, 85.0, &marks);
    let r = scan(&scene, &[s], Lens::Unknown, STEADY, &mut Rng::new(1))
        .read()
        .unwrap();
    assert_eq!(r.layout.stations.len(), 1);
    for (at, want) in [
        ([3.5, 3.0], Cell::Free),
        ([5.3, 3.0], Cell::Occupied),
        ([7.5, 2.6], Cell::Unknown),
        ([11.5, 1.8], Cell::Unknown),
        ([13.5, 1.8], Cell::Free),
        ([7.5, 5.0], Cell::Free),
    ] {
        assert_eq!(r.layout.grid.at(at), want, "{at:?}");
    }
}

#[test]
fn every_mistake_is_named_in_plain_words() {
    let good = one_photo_marked(STEADY, 1);
    assert!(good.read().is_ok());
    let fails = |what: &str, change: &dyn Fn(&mut PhotoScan)| {
        let mut p = good.clone();
        change(&mut p);
        let e = p.read().map(|r| r.photos).expect_err(what);
        println!("{what}: {e}");
        let text = e.to_string();
        assert!(text.ends_with('.') && text.len() < 330, "{text}");
        for word in [
            "homography",
            "sigma",
            "calibrat",
            "projection",
            "NaN",
            "inf ",
        ] {
            assert!(!text.contains(word), "{text}");
        }
        e
    };
    let photo = || "aisle".to_string();
    let bench = || "Assembly bench 2".to_string();

    assert_eq!(
        fails("no photo", &|p| p.photos.clear()),
        MarkError::NoPhotos
    );
    let e = fails("same photo twice", &|p| p.photos.push(p.photos[0].clone()));
    assert_eq!(e, MarkError::SameName { id: photo() });
    let e = fails("no name", &|p| p.photos[0].things[0].id = " ".into());
    assert_eq!(e, MarkError::SameName { id: String::new() });
    for lens in [
        Lens::HorizontalFovDeg(0.9),
        Lens::HorizontalFovDeg(f64::NAN),
        // Calibrated on a smaller picture.
        Lens::Known(site_scan::camera::Intrinsics::from_hfov(1280, 720, 1.2)),
    ] {
        let e = fails("bad lens", &|p| p.photos[0].lens = lens);
        assert_eq!(e, MarkError::BadPhoto { photo: photo() });
    }
    let e = fails("bad hall", &|p| {
        p.hall = Some(Rect {
            min: [10.0, 0.0],
            max: [0.0, 8.0],
        });
    });
    assert_eq!(e, MarkError::BadHall);
    let e = fails("mark off the picture", &|p| {
        p.photos[0].floor_marks[2].pixel[0] = 2500.0
    });
    assert!(matches!(e, MarkError::OutsidePicture { what, .. } if what == "floor mark 3"));
    let e = fails("NaN", &|p| p.photos[0].things[0].base[0][0] = f64::NAN);
    assert!(matches!(e, MarkError::OutsidePicture { .. }));

    let e = fails("three marks", &|p| p.photos[0].floor_marks.truncate(3));
    assert_eq!(
        e,
        MarkError::TooFewFloorMarks {
            photo: photo(),
            got: 3
        }
    );
    let e = fails("marks in line", &|p| {
        for (i, m) in p.photos[0].floor_marks.iter_mut().enumerate() {
            m.floor_m = [i as f64, 2.0 * i as f64];
        }
    });
    assert_eq!(e, MarkError::MarksOnOneLine { photo: photo() });
    let e = fails("mirrored order", &|p| {
        let marks = &mut p.photos[0].floor_marks;
        let floor: Vec<_> = marks.iter().map(|m| m.floor_m).collect();
        for (m, i) in marks.iter_mut().zip([1, 0, 3, 2]) {
            m.floor_m = floor[i];
        }
    });
    assert_eq!(e, MarkError::MirroredMarks { photo: photo() });
    let e = fails("two marks swapped", &|p| {
        let marks = &mut p.photos[0].floor_marks;
        let first = marks[0].floor_m;
        marks[0].floor_m = marks[1].floor_m;
        marks[1].floor_m = first;
    });
    assert!(
        matches!(
            e,
            MarkError::MirroredMarks { .. } | MarkError::MarksDontFit { .. }
        ),
        "{e:?}"
    );
    let e = fails("one mark 60 cm off", &|p| {
        p.photos[0].floor_marks[0].floor_m[0] += 0.6
    });
    // Such a slip can look just like another lens, so the words name both.
    assert!(
        matches!(
            e,
            MarkError::MarksDontFit { .. } | MarkError::LensUnclear { .. }
        ),
        "{e:?}"
    );
    assert!(e.to_string().contains("corner"));

    // The camera looks 20 degrees down, so the top of the picture is sky.
    let e = fails("corner in the sky", &|p| {
        p.photos[0].things[0].base[1] = [900.0, 5.0]
    });
    assert!(matches!(e, MarkError::AboveHorizon { what, .. } if what.contains("bench 2")));
    let e = fails("floor in the sky", &|p| {
        p.photos[0].free_floor[0] = [900.0, 5.0]
    });
    assert!(matches!(e, MarkError::AboveHorizon { .. }));

    let e = fails("two corners", &|p| p.photos[0].things[0].base.truncate(2));
    assert_eq!(
        e,
        MarkError::CornerCount {
            thing: bench(),
            got: 2
        }
    );
    let e = fails("no such corner", &|p| p.photos[0].things[0].top_over = 3);
    assert_eq!(
        e,
        MarkError::NoSuchCorner {
            thing: bench(),
            top_over: 3
        }
    );
    let e = fails("top below its foot", &|p| {
        let t = &mut p.photos[0].things[0];
        t.top = [t.base[t.top_over][0], t.base[t.top_over][1] + 80.0];
    });
    assert_eq!(e, MarkError::TopBelowBase { what: bench() });
    let e = fails("top over another corner", &|p| {
        p.photos[0].things[0].top[0] += 150.0
    });
    assert_eq!(e, MarkError::TopNotAbove { what: bench() });
    let e = fails("corners not square", &|p| {
        p.photos[0].things[0].base[0][0] += 170.0
    });
    assert!(
        matches!(e, MarkError::NotSquare { off_deg, .. } if off_deg > 12.0),
        "{e:?}"
    );
    let e = fails("corners in a cross", &|p| {
        let base = &mut p.photos[0].things[1].base;
        base.push([base[0][0], base[2][1]]);
        base.swap(1, 2);
    });
    assert!(matches!(e, MarkError::NotSquare { .. }), "{e:?}");
    let e = fails("corners on one spot", &|p| {
        let base = &mut p.photos[0].things[0].base;
        *base = vec![base[0], [base[0][0] + 3.0, base[0][1]], base[0]];
    });
    assert!(matches!(e, MarkError::TooSmall { .. }), "{e:?}");
    let e = fails("negative work height", &|p| {
        p.photos[0].things[0].work_height_m = Some(-0.9)
    });
    assert_eq!(e, MarkError::BadWorkHeight { thing: bench() });

    let hall = |x: f64| {
        Some(Rect {
            min: [0.0, 0.0],
            max: [x, 8.0],
        })
    };
    let e = fails("hall too short", &|p| p.hall = hall(3.0));
    assert!(matches!(e, MarkError::OutsideHall { .. }), "{e:?}");
    let e = fails("door in the middle of the hall", &|p| {
        p.hall = hall(10.0);
        let base = p.photos[0].things[0].base.clone();
        p.photos[0].doors.push(DoorMark {
            id: "gate".into(),
            a: base[0],
            b: base[1],
            is_exit: false,
        });
    });
    assert!(
        matches!(e, MarkError::DoorOffWall { off_m, .. } if off_m > 1.0),
        "{e:?}"
    );

    // A second photo that only adds floor: no size in it could ever be checked.
    let e = fails("floor that nothing can check", &|p| {
        let mut more = p.photos[0].clone();
        more.id = "more".into();
        more.things.clear();
        p.photos.push(more);
    });
    assert_eq!(
        e,
        MarkError::NothingToCheck {
            photo: "more".into()
        }
    );
    let e = fails("no clear floor", &|p| p.photos[0].free_floor.clear());
    assert_eq!(e, MarkError::NoFreeFloor);
    let e = fails("clear floor only on a machine", &|p| {
        p.photos[0].free_floor = p.photos[0].things[0].base.clone();
    });
    assert_eq!(e, MarkError::NoFreeFloor);
    let e = fails("ceiling mark upside down", &|p| {
        let foot = p.photos[0].floor_marks[0].pixel;
        p.photos[0].ceiling = Some(HeightMark {
            base: foot,
            top: [foot[0], foot[1] + 50.0],
        });
    });
    assert!(matches!(e, MarkError::TopBelowBase { .. }));
}

#[test]
fn a_far_thing_seen_from_a_low_camera_is_refused_as_too_vague() {
    let scene = hall_with_a_crate(13.0);
    let marks = rectangle([3.0, 3.5, 3.8, 4.1]);
    let s = aim("p", [0.3, 4.0, 1.6], 0.0, 14.0, 69.0, &marks);
    let mut p = scan(
        &scene,
        std::slice::from_ref(&s),
        Lens::Unknown,
        STEADY,
        &mut Rng::new(1),
    );
    // The helper only marks what it sees well, so the corners are put in here.
    let see = |x: f64, y: f64, z: f64| s.see([x, y, z]).unwrap();
    p.photos[0].ceiling = None;
    p.photos[0].things = vec![crate_by_hand(
        [
            see(14.3, 2.5, 0.0),
            see(13.3, 2.5, 0.0),
            see(13.3, 3.5, 0.0),
        ],
        see(13.3, 2.5, 0.8),
    )];
    let e = p.read().unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MarkError::TooVague { .. } | MarkError::TooSmall { .. }),
        "{e:?}"
    );
}

#[cfg(feature = "serde")]
#[test]
fn marks_and_sessions_survive_being_stored() {
    let scan = one_photo_marked(REAL, 2);
    let text = serde_json::to_string(&scan).unwrap();
    let stored: PhotoScan = serde_json::from_str(&text).unwrap();
    // The JSON reader may change the last digit of a number.
    let same = |a: &[Measurement], b: &[Measurement]| {
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(b) {
            assert_eq!((&a.id, a.kind), (&b.id, b.kind));
            assert!((a.value_m - b.value_m).abs() < 1e-6, "{}", a.id);
            assert!((a.sigma_m - b.sigma_m).abs() < 1e-6, "{}", a.id);
        }
    };
    let mut session = scan.read().unwrap().session();
    same(
        &session.measurements(),
        &stored.read().unwrap().session().measurements(),
    );

    // The least an owner has to give.
    let small = r#"{"site":"s","photos":[{"id":"p","width":1920,"height":1080,
        "floor_marks":[{"pixel":[600,900],"floor_m":[0,0]}],
        "things":[{"id":"t","label":"T","kind":"machine","base":[[1,2]],"top":[1,1]}]}]}"#;
    let p: PhotoScan = serde_json::from_str(small).unwrap();
    assert_eq!(p.photos[0].lens, Lens::Unknown);
    assert!(p.hall.is_none() && p.photos[0].things[0].top_over == 0);
    // A misspelt key must not be dropped silently.
    let misspelt = small.replace("\"things\"", "\"thing\"");
    assert!(serde_json::from_str::<PhotoScan>(&misspelt).is_err());
    let misspelt = small.replace("\"pixel\"", "\"pixels\"");
    assert!(serde_json::from_str::<PhotoScan>(&misspelt).is_err());

    // A stored session keeps the error of every size and the taped rectangle.
    let text = serde_json::to_string(&session).unwrap();
    let mut back: ScanSession = serde_json::from_str(&text).unwrap();
    let truth = true_sizes(&workshop());
    let (_, done) = answer_all(&mut session, &truth);
    let (taped, again) = answer_all(&mut back, &truth);
    assert_eq!(taped, 2);
    same(done.unwrap().measurements(), again.unwrap().measurements());

    // A session from before photos could be marked still opens.
    let old = ScanSession::new(truth_layout(&workshop()), 0.15);
    let text = serde_json::to_string(&old).unwrap();
    assert!(!text.contains("marked"));
    let back: ScanSession = serde_json::from_str(&text).unwrap();
    same(&back.measurements(), &old.measurements());
}

/// Moves every mark of a photo.
fn move_marks(p: &mut Photo, to: impl Fn([f64; 2]) -> [f64; 2]) {
    let doors = p.doors.iter_mut().flat_map(|d| [&mut d.a, &mut d.b]);
    let ceiling = p.ceiling.iter_mut().flat_map(|c| [&mut c.base, &mut c.top]);
    let things = p.things.iter_mut();
    let things = things.flat_map(|t| t.base.iter_mut().chain([&mut t.top]));
    let floor = p.floor_marks.iter_mut().map(|m| &mut m.pixel);
    let all = floor
        .chain(&mut p.free_floor)
        .chain(things)
        .chain(doors)
        .chain(ceiling);
    for px in all {
        *px = to(*px);
    }
}

#[test]
fn a_lens_that_bends_lines_must_be_straightened_first() {
    let scene = workshop();
    let truth = true_sizes(&scene);
    let shots = workshop_cameras();
    // An ordinary wide CCTV lens: the corners are pulled in by 365 pixels.
    let lens = Distortion {
        k1: -0.3,
        ..Distortion::default()
    };
    let mut rng = Rng::new(4);
    let (mut sizes, mut inside) = (0, 0);
    for _ in 0..10 {
        let mut p = scan(&scene, &shots, Lens::Unknown, REAL, &mut rng);
        for (photo, s) in p.photos.iter_mut().zip(&shots) {
            move_marks(photo, |px| s.k.distort_point(px, &lens));
        }
        let e = p.read().unwrap_err();
        assert!(matches!(e, MarkError::MarksDontFit { .. }), "{e:?}");
        for (photo, s) in p.photos.iter_mut().zip(&shots) {
            move_marks(photo, |px| s.k.undistort_point(px, &lens));
            photo.lens = Lens::Known(s.k);
        }
        for m in p.read().unwrap().session().measurements() {
            let Some(want) = truth_of(&truth, &m.id) else {
                continue;
            };
            sizes += 1;
            inside += usize::from((m.value_m - want).abs() <= 2.0 * m.sigma_m);
        }
    }
    assert!(100 * inside >= 95 * sizes, "{inside} of {sizes}");
}
