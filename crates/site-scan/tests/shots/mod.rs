//! SIMULATED marked photos: what an owner would tap in a picture of a made-up hall.
#![allow(dead_code)]

use site_scan::camera::{Intrinsics, Pose};
use site_scan::marks::{DoorMark, FloorMark, HeightMark, Lens, Photo, PhotoScan, ThingMark};
use site_scan::math::Rng;
use site_scan::scene::Scene;
use site_scan::types::{Obb, Rect, StationKind};

pub type P2 = [f64; 2];
/// Three corners, the top, and the corner it is above.
type Taps = (Vec<P2>, [f64; 2], usize);

/// A picture 1920 x 1080 from a known place.
#[derive(Clone)]
pub struct Shot {
    pub id: String,
    pub k: Intrinsics,
    pub pose: Pose,
    /// Taped spots on the floor.
    pub marks: Vec<P2>,
    /// Clear floor to draw round. Without it, all floor in the picture is clear.
    pub floor: Option<Vec<P2>>,
}

/// How badly the owner taps and tapes, one standard deviation along each axis.
#[derive(Clone, Copy)]
pub struct Hands {
    pub tap_px: f64,
    pub tape_m: f64,
}

pub const STEADY: Hands = Hands {
    tap_px: 0.0,
    tape_m: 0.0,
};

pub fn shot(id: &str, eye: [f64; 3], target: [f64; 3], hfov_deg: f64, marks: &[P2]) -> Shot {
    Shot {
        id: id.into(),
        k: Intrinsics::from_hfov(1920, 1080, hfov_deg.to_radians()),
        pose: Pose::look_at(eye, target).unwrap(),
        marks: marks.to_vec(),
        floor: None,
    }
}

/// Corners of a taped rectangle, `r` is `[x0, y0, x1, y1]`.
pub fn rectangle(r: [f64; 4]) -> Vec<P2> {
    vec![[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]]
}

/// Whether a solid stands between the eye and a point. Touching its skin is fine.
fn blocks(footprint: &Obb, height: f64, eye: [f64; 3], p: [f64; 3]) -> bool {
    const SKIN: f64 = 1e-3;
    let (a, b) = (
        footprint.local([eye[0], eye[1]]),
        footprint.local([p[0], p[1]]),
    );
    let slabs = [
        (a[0], b[0], -footprint.half[0], footprint.half[0]),
        (a[1], b[1], -footprint.half[1], footprint.half[1]),
        (eye[2], p[2], -1.0, height),
    ];
    let (mut near, mut far) = (0.0_f64, 1.0_f64);
    for (from, to, lo, hi) in slabs {
        let (lo, hi) = (lo + SKIN, hi - SKIN);
        let d = to - from;
        if d.abs() < 1e-12 {
            if from < lo || from > hi {
                return false;
            }
            continue;
        }
        let (x, y) = ((lo - from) / d, (hi - from) / d);
        near = near.max(x.min(y));
        far = far.min(x.max(y));
    }
    near < far
}

impl Shot {
    pub fn eye(&self) -> [f64; 3] {
        self.pose.t
    }

    pub fn see(&self, p: [f64; 3]) -> Option<[f64; 2]> {
        let q = self.k.project(self.pose.to_camera(p))?;
        ((0.0..1919.0).contains(&q[0]) && (0.0..1079.0).contains(&q[1])).then_some(q)
    }

    /// Pixel of a point that is in the picture with nothing in front of it.
    pub fn clear(&self, scene: &Scene, p: [f64; 3]) -> Option<[f64; 2]> {
        let q = self.see(p)?;
        let hidden = scene
            .boxes
            .iter()
            .any(|b| blocks(&b.footprint, b.height_m, self.eye(), p));
        (!hidden).then_some(q)
    }

    /// Three corners in a row that can be tapped, and which of them has a visible top.
    fn tappable(&self, scene: &Scene, f: &Obb, height: f64) -> Option<(f64, Taps)> {
        let c = f.corners();
        let foot = c.map(|p| self.clear(scene, [p[0], p[1], 0.0]));
        let top = c.map(|p| self.clear(scene, [p[0], p[1], height]));
        let mut best: Option<(f64, Taps)> = None;
        for i in 0..4 {
            let at = [i, (i + 1) % 4, (i + 2) % 4];
            let Some(base) = at.map(|j| foot[j]).into_iter().collect::<Option<Vec<_>>>() else {
                continue;
            };
            // The middle corner is the nearest one, so its top is the easiest to tap.
            let Some((over, top)) = [1, 0, 2].iter().find_map(|&k| Some((k, top[at[k]]?))) else {
                continue;
            };
            let side = |a: P2, b: P2| (a[0] - b[0]).hypot(a[1] - b[1]);
            let [a, b, c] = [base[0], base[1], base[2]];
            let area = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
            let size = area / side(a, b).max(side(b, c)).max(side(a, c));
            if best.as_ref().is_none_or(|b| size > b.0) {
                best = Some((size, (base, top, over)));
            }
        }
        best
    }

    /// The part of the hall floor inside the picture.
    fn floor_in_picture(&self, hall: &Rect) -> Vec<P2> {
        let (k, z_min) = (self.k, 0.1);
        let sides: [Box<dyn Fn([f64; 3]) -> f64>; 5] = [
            Box::new(move |c| c[2] - z_min),
            Box::new(move |c| k.fx * c[0] + (k.cx - 2.0) * c[2]),
            Box::new(move |c| (1917.0 - k.cx) * c[2] - k.fx * c[0]),
            Box::new(move |c| k.fy * c[1] + (k.cy - 2.0) * c[2]),
            Box::new(move |c| (1077.0 - k.cy) * c[2] - k.fy * c[1]),
        ];
        let mut poly = Obb::from(*hall).corners().to_vec();
        for side in &sides {
            let at = |p: P2| side(self.pose.to_camera([p[0], p[1], 0.0]));
            let mut next = Vec::new();
            for i in 0..poly.len() {
                let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                let (u, v) = (at(a), at(b));
                if u >= 0.0 {
                    next.push(a);
                }
                if (u >= 0.0) != (v >= 0.0) {
                    let t = u / (u - v);
                    next.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
                }
            }
            poly = next;
        }
        poly
    }

    /// How well a thing can be marked here: depth of its corners in the picture.
    fn view_of(&self, scene: &Scene, id: &str) -> f64 {
        let solid = scene.boxes.iter().find(|b| b.id == id);
        let zone = scene.zones.iter().find(|z| z.id == id);
        let shape = solid
            .map(|b| (b.footprint, b.height_m))
            .or(zone.map(|z| (z.footprint, 0.0)));
        if let Some((f, h)) = shape {
            return self.tappable(scene, &f, h).map_or(0.0, |t| t.0);
        }
        let door = scene.doors.iter().find(|d| d.id == id).expect("a known id");
        match [door.a, door.b].map(|p| self.clear(scene, [p[0], p[1], 0.0])) {
            [Some(a), Some(b)] => (a[0] - b[0]).hypot(a[1] - b[1]),
            _ => 0.0,
        }
    }

    /// Things and doors that can be marked well: at least 25 pixels deep.
    pub fn visible(&self, scene: &Scene) -> Vec<String> {
        let things = scene.boxes.iter().map(|b| &b.id);
        let zones = scene.zones.iter().map(|z| &z.id);
        let ids = things.chain(zones).chain(scene.doors.iter().map(|d| &d.id));
        ids.filter(|id| self.view_of(scene, id) > 25.0)
            .cloned()
            .collect()
    }

    /// The photo with the things of `mine` marked, by hands that miss a bit.
    pub fn mark(
        &self,
        scene: &Scene,
        lens: Lens,
        hands: Hands,
        rng: &mut Rng,
        mine: &[String],
    ) -> Photo {
        let hall = Rect {
            min: [0.0; 2],
            max: scene.size,
        };
        let floor_marks = self
            .marks
            .iter()
            .map(|m| {
                let at = m.map(|v| v + hands.tape_m * rng.normal());
                let px = self.clear(scene, [at[0], at[1], 0.0]);
                let px = px.unwrap_or_else(|| panic!("{} can't see the mark {m:?}", self.id));
                FloorMark {
                    pixel: tap(px, hands, rng),
                    floor_m: *m,
                }
            })
            .collect();
        let mut things = Vec::new();
        for b in &scene.boxes {
            if !mine.contains(&b.id) {
                continue;
            }
            if let Some((_, (base, top, top_over))) = self.tappable(scene, &b.footprint, b.height_m)
            {
                things.push(ThingMark {
                    id: b.id.clone(),
                    label: b.label.clone(),
                    kind: b.kind,
                    stage: b.stage,
                    work_height_m: b.work_height_m,
                    base: base.into_iter().map(|p| tap(p, hands, rng)).collect(),
                    top: tap(top, hands, rng),
                    top_over,
                });
            }
        }
        for z in &scene.zones {
            if !mine.contains(&z.id) {
                continue;
            }
            if let Some((_, (base, _, _))) = self.tappable(scene, &z.footprint, 0.0) {
                things.push(ThingMark {
                    id: z.id.clone(),
                    label: z.label.clone(),
                    kind: StationKind::PalletSpot,
                    stage: z.stage,
                    work_height_m: None,
                    base: base.into_iter().map(|p| tap(p, hands, rng)).collect(),
                    top: [0.0; 2],
                    top_over: 0,
                });
            }
        }
        let mut doors = Vec::new();
        for d in &scene.doors {
            let posts = [d.a, d.b].map(|p| self.clear(scene, [p[0], p[1], 0.0]));
            if let ([Some(a), Some(b)], true) = (posts, mine.contains(&d.id)) {
                doors.push(DoorMark {
                    id: d.id.clone(),
                    a: tap(a, hands, rng),
                    b: tap(b, hands, rng),
                    is_exit: d.is_exit,
                });
            }
        }
        // The lowest thing overhead, or the roof at a wall, over a visible spot.
        let low = scene
            .overheads
            .iter()
            .map(|o| o.bottom_m)
            .fold(scene.roof_m, f64::min);
        let spots: Vec<P2> = match scene.overheads.first() {
            Some(o) => (0..=40)
                .map(|i| {
                    let t = f64::from(i) / 40.0;
                    [
                        o.footprint.min[0] + t * (o.footprint.max[0] - o.footprint.min[0]),
                        o.footprint.min[1],
                    ]
                })
                .collect(),
            None => (0..=40)
                .flat_map(|i| {
                    let t = f64::from(i) / 40.0;
                    let [l, w] = scene.size;
                    [[t * l, 0.0], [t * l, w], [0.0, t * w], [l, t * w]]
                })
                .collect(),
        };
        let ceiling = spots
            .iter()
            .filter_map(|p| {
                let base = self.clear(scene, [p[0], p[1], 0.0])?;
                let top = self.clear(scene, [p[0], p[1], low])?;
                Some((base[1], base, top))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, base, top)| HeightMark {
                base: tap(base, hands, rng),
                top: tap(top, hands, rng),
            });
        Photo {
            id: self.id.clone(),
            width: 1920,
            height: 1080,
            lens,
            floor_marks,
            free_floor: self
                .floor
                .clone()
                .unwrap_or_else(|| self.floor_in_picture(&hall))
                .into_iter()
                .filter_map(|p| self.k.project(self.pose.to_camera([p[0], p[1], 0.0])))
                .map(|p| tap(p, hands, rng))
                .collect(),
            things,
            doors,
            ceiling,
        }
    }
}

fn tap(px: [f64; 2], hands: Hands, rng: &mut Rng) -> [f64; 2] {
    [
        (px[0] + hands.tap_px * rng.normal()).clamp(0.0, 1919.0),
        (px[1] + hands.tap_px * rng.normal()).clamp(0.0, 1079.0),
    ]
}

/// Marks each thing in the photo that shows it best, as a sensible owner would.
pub fn scan(scene: &Scene, shots: &[Shot], lens: Lens, hands: Hands, rng: &mut Rng) -> PhotoScan {
    let mut lists = vec![Vec::new(); shots.len()];
    let mut ids: Vec<String> = shots.iter().flat_map(|s| s.visible(scene)).collect();
    ids.sort();
    ids.dedup();
    for id in ids {
        let best = (0..shots.len())
            .map(|i| (i, shots[i].view_of(scene, &id)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        lists[best.expect("a photo").0].push(id);
    }
    // Every photo needs something that a tape can check.
    for i in 0..shots.len() {
        let spare = |id: &String| {
            lists
                .iter()
                .any(|l: &Vec<String>| l.len() > 1 && l.contains(id))
        };
        if lists[i].is_empty()
            && let Some(id) = shots[i].visible(scene).into_iter().find(spare)
        {
            lists
                .iter_mut()
                .for_each(|l| l.retain(|other| *other != id));
            lists[i].push(id);
        }
    }
    PhotoScan {
        site: scene.name.clone(),
        photos: shots
            .iter()
            .zip(&lists)
            .map(|(s, mine)| s.mark(scene, lens, hands, rng, mine))
            .collect(),
        hall: Some(Rect {
            min: [0.0; 2],
            max: scene.size,
        }),
    }
}
