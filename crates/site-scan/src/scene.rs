//! SIMULATED test factories.
//!
//! Every scene here is made up. The scenes exist so the scan can be scored against
//! sizes that are known exactly, and so the demo can run without a camera.
//! Everything made from them carries [`Provenance::Simulated`].
//!
//! The preset tables are kept one thing per line so they can be checked like a drawing.

use crate::camera::{Intrinsics, Pose};
use crate::depth::DepthView;
use crate::layout::find_gaps;
use crate::math::{self, Rng, V3};
use crate::session::{Answer, Blocker, ConfirmedLayout, ScanSession};
use crate::types::{Cell, Door, FloorGrid, Layout, Obb, Provenance, Rect, Station, StationKind};

/// Cell size of grids made here and by the scan.
pub const CELL_M: f64 = 0.05;

/// Something solid standing on the floor.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SceneBox {
    pub id: String,
    pub label: String,
    pub kind: StationKind,
    pub footprint: Obb,
    pub height_m: f64,
    pub work_height_m: Option<f64>,
    pub stage: Option<u32>,
}

/// Floor kept clear for a pallet. It is only paint, so no camera can measure it:
/// the owner marks it on the map.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Zone {
    pub id: String,
    pub label: String,
    pub footprint: Obb,
    pub stage: Option<u32>,
}

/// A beam or duct under the roof.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Overhead {
    pub footprint: Rect,
    pub bottom_m: f64,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SceneCamera {
    pub id: String,
    pub pose: Pose,
    pub intrinsics: Intrinsics,
}

/// A made-up factory: a rectangular hall with its low corner at the origin.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Scene {
    pub name: String,
    /// Inside length along `x` and width along `y`.
    pub size: [f64; 2],
    /// Height of the roof. Overheads may hang lower.
    pub roof_m: f64,
    pub boxes: Vec<SceneBox>,
    pub zones: Vec<Zone>,
    pub doors: Vec<Door>,
    pub overheads: Vec<Overhead>,
    pub cameras: Vec<SceneCamera>,
}

/// Names accepted by [`preset`].
pub const PRESETS: [&str; 3] = ["workshop", "bottling_plant", "large_plant"];

pub fn preset(name: &str) -> Option<Scene> {
    match name {
        "workshop" => Some(workshop()),
        "bottling_plant" => Some(bottling_plant()),
        "large_plant" => Some(large_plant()),
        _ => None,
    }
}

struct Builder(Scene);

impl Builder {
    fn new(name: &str, size: [f64; 2], roof_m: f64) -> Self {
        Self(Scene {
            name: name.to_owned(),
            size,
            roof_m,
            boxes: Vec::new(),
            zones: Vec::new(),
            doors: Vec::new(),
            overheads: Vec::new(),
            cameras: Vec::new(),
        })
    }

    /// `r` is `[x0, y0, x1, y1]`.
    fn solid(
        mut self,
        id: &str,
        label: &str,
        kind: StationKind,
        r: [f64; 4],
        height_m: f64,
        (work_height_m, stage): (Option<f64>, Option<u32>),
    ) -> Self {
        self.0.boxes.push(SceneBox {
            id: id.to_owned(),
            label: label.to_owned(),
            kind,
            footprint: rect(r).into(),
            height_m,
            work_height_m,
            stage,
        });
        self
    }

    /// Turns the last solid about its centre.
    fn turned(mut self, degrees: f64) -> Self {
        if let Some(b) = self.0.boxes.last_mut() {
            b.footprint.yaw = degrees.to_radians();
        }
        self
    }

    fn pallet_spot(mut self, id: &str, label: &str, center: [f64; 2], stage: u32) -> Self {
        self.0.zones.push(Zone {
            id: id.to_owned(),
            label: label.to_owned(),
            footprint: Obb {
                center,
                half: [0.6, 0.5],
                yaw: 0.0,
            },
            stage: Some(stage),
        });
        self
    }

    fn door(mut self, id: &str, a: [f64; 2], b: [f64; 2], height_m: f64, is_exit: bool) -> Self {
        self.0.doors.push(Door {
            id: id.to_owned(),
            a,
            b,
            height_m: Some(height_m),
            is_exit,
        });
        self
    }

    fn overhead(mut self, r: [f64; 4], bottom_m: f64) -> Self {
        self.0.overheads.push(Overhead {
            footprint: rect(r),
            bottom_m,
        });
        self
    }

    /// Wide cameras (90 degrees across, 640x360), all at one height. Each is
    /// `[x, y, heading, degrees down]`, heading 0 along `x` and 90 along `y`.
    fn cameras(mut self, height_m: f64, spots: &[[f64; 4]]) -> Self {
        for (i, &[x, y, heading, down]) in spots.iter().enumerate() {
            let (sin, cos) = heading.to_radians().sin_cos();
            let target = [x + cos, y + sin, height_m - down.to_radians().tan()];
            if let Some(pose) = Pose::look_at([x, y, height_m], target) {
                self.0.cameras.push(SceneCamera {
                    id: format!("cam{}", i + 1),
                    pose,
                    intrinsics: Intrinsics::from_hfov(640, 360, std::f64::consts::FRAC_PI_2),
                });
            }
        }
        self
    }
}

fn rect(r: [f64; 4]) -> Rect {
    Rect {
        min: [r[0], r[1]],
        max: [r[2], r[3]],
    }
}

/// Small shop that assembles and tests water purifiers, 10 x 8 x 3.2 m.
#[rustfmt::skip]
pub fn workshop() -> Scene {
    use StationKind::{Machine, Storage, WetMachine};
    Builder::new("workshop", [10.0, 8.0], 3.2)
        .solid("parts_rack", "Parts rack", Storage, [0.0, 1.6, 0.6, 5.6], 2.0, (Some(1.0), Some(1)))
        .solid("bench_1", "Assembly bench 1", Machine, [2.2, 1.3, 4.4, 2.1], 1.3, (Some(0.9), Some(2)))
        .solid("bench_2", "Assembly bench 2", Machine, [2.2, 3.0, 4.4, 3.8], 1.3, (Some(0.9), Some(2)))
        .solid("test_rig", "Leak test rig", WetMachine, [5.7, 1.2, 7.0, 2.4], 1.7, (Some(0.9), Some(3)))
        .solid("packing_table", "Packing table", Machine, [5.5, 4.45, 7.3, 5.35], 1.0, (Some(0.9), Some(4)))
        .turned(15.0)
        .solid("ready_rack", "Ready goods rack", Storage, [2.4, 7.4, 5.4, 8.0], 1.8, (Some(1.0), Some(6)))
        .pallet_spot("pallet_spot", "Pallet spot", [8.7, 6.5], 5)
        .door("goods_door", [10.0, 2.8], [10.0, 5.2], 2.4, false)
        .door("exit_south", [4.5, 0.0], [5.5, 0.0], 2.1, true)
        .cameras(2.9, &[
            [4.3, 7.8, -50.0, 15.0],
            [6.3, 0.2, 30.0, 15.0],
            [1.3, 0.2, 50.0, 40.0],
            [2.3, 7.8, -130.0, 40.0],
            [9.8, 3.3, 160.0, 15.0],
            [6.3, 0.2, 150.0, 15.0],
            [9.8, 5.3, 220.0, 40.0],
            [0.2, 4.3, 40.0, 15.0],
        ])
        .0
}

/// Bottled-water line with its own water treatment, 24 x 16 x 6 m.
#[rustfmt::skip]
pub fn bottling_plant() -> Scene {
    use StationKind::{Machine, Office, Storage, Tank, WetMachine};
    Builder::new("bottling_plant", [24.0, 16.0], 6.0)
        .solid("preform_store", "Preform store", Storage, [1.0, 11.6, 3.4, 14.4], 2.2, (Some(1.0), Some(1)))
        .solid("blow_moulder", "Blow moulder", Machine, [5.4, 11.8, 8.6, 14.0], 2.4, (Some(1.1), Some(2)))
        .solid("filler", "Rinser, filler and capper", WetMachine, [10.2, 11.6, 14.4, 14.2], 2.6, (Some(1.1), Some(3)))
        .solid("labeller", "Labeller", Machine, [15.6, 12.2, 17.6, 13.6], 1.9, (Some(1.0), Some(4)))
        .solid("shrink_wrapper", "Shrink wrapper", Machine, [18.8, 12.0, 22.0, 13.8], 2.1, (Some(0.9), Some(5)))
        .solid("pallet_store", "Pallet store", Storage, [17.0, 3.0, 20.6, 5.6], 1.6, (Some(0.15), Some(7)))
        .solid("ro_skid", "Water treatment skid", WetMachine, [9.4, 6.6, 13.0, 8.0], 2.0, (None, None))
        .solid("raw_tank", "Raw water tank", Tank, [5.6, 6.3, 7.6, 8.3], 3.2, (None, None))
        .solid("treated_tank", "Treated water tank", Tank, [5.6, 3.4, 7.6, 5.4], 3.0, (None, None))
        .solid("office", "Office", Office, [0.0, 0.0, 4.0, 4.0], 2.7, (None, None))
        .pallet_spot("pallet_spot", "Pallet spot", [20.4, 9.2], 6)
        .door("dispatch_door", [24.0, 2.6], [24.0, 6.0], 3.5, false)
        .door("exit_south", [10.4, 0.0], [11.6, 0.0], 2.1, true)
        .overhead([2.0, 9.7, 22.0, 10.2], 5.2)
        .cameras(4.8, &[
            [18.3, 0.2, 150.0, 20.0],
            [18.3, 15.8, -150.0, 20.0],
            [6.3, 15.8, -150.0, 20.0],
            [0.2, 6.3, 40.0, 40.0],
            [20.3, 0.2, 110.0, 40.0],
            [14.3, 15.8, -50.0, 40.0],
            [10.3, 0.2, 130.0, 40.0],
            [10.3, 15.8, -150.0, 40.0],
            [23.8, 6.3, 220.0, 40.0],
            [8.3, 15.8, -50.0, 40.0],
            [23.8, 8.3, 140.0, 40.0],
            [0.2, 10.3, -40.0, 40.0],
        ])
        .0
}

/// Two bottling lines with racking and two docks, 60 x 40 x 9 m.
#[rustfmt::skip]
pub fn large_plant() -> Scene {
    use StationKind::{Conveyor, Machine, Office, Storage, Tank, WetMachine};
    let mut b = Builder::new("large_plant", [60.0, 40.0], 9.0);
    for (id, line, y) in [("a", "Line A", 33.0), ("b", "Line B", 23.0)] {
        for (stage, part, label, kind, [x0, x1, half, height], work) in [
            (1, "preform", "preform store", Storage, [3.0, 7.0, 1.5, 2.5], 1.0),
            (2, "blower", "blow moulder", Machine, [10.0, 15.0, 1.8, 3.0], 1.1),
            (3, "filler", "filler", WetMachine, [17.5, 24.0, 2.0, 3.0], 1.1),
            (4, "labeller", "labeller", Machine, [26.5, 30.0, 1.0, 2.2], 1.0),
            (5, "shrink", "shrink wrapper", Machine, [32.5, 37.0, 1.2, 2.4], 0.9),
            (6, "conveyor", "case conveyor", Conveyor, [39.0, 44.0, 0.4, 0.9], 0.9),
        ] {
            let r = [x0, y - half, x1, y + half];
            b = b.solid(&format!("{id}_{part}"), &format!("{line} {label}"), kind, r, height, (Some(work), Some(stage)));
        }
    }
    b.pallet_spot("a_pallet", "Line A pallet spot", [46.6, 33.0], 7)
        .pallet_spot("b_pallet", "Line B pallet spot", [46.6, 23.0], 7)
        .solid("wrapper", "Pallet wrapper", Machine, [50.0, 26.8, 52.6, 29.4], 2.6, (Some(0.15), Some(8)))
        .solid("rack_1", "Rack 1", Storage, [20.0, 3.0, 38.0, 4.4], 4.5, (Some(0.15), Some(9)))
        .solid("rack_2", "Rack 2", Storage, [20.0, 7.9, 38.0, 9.3], 4.5, (Some(0.15), Some(9)))
        .solid("rack_3", "Rack 3", Storage, [20.0, 12.8, 38.0, 14.2], 4.5, (Some(0.15), Some(9)))
        .solid("staging", "Dispatch staging", Storage, [48.0, 9.0, 52.0, 12.0], 1.5, (Some(0.15), Some(10)))
        .solid("ro_skid", "Water treatment skid", WetMachine, [7.5, 14.2, 12.5, 16.2], 2.2, (None, None))
        .solid("tank_1", "Raw water tank", Tank, [2.5, 12.0, 5.0, 14.5], 3.6, (None, None))
        .solid("tank_2", "Treated water tank", Tank, [2.5, 16.0, 5.0, 18.5], 3.6, (None, None))
        .solid("compressor", "Air compressor", Machine, [2.5, 7.6, 5.0, 9.2], 1.8, (None, None))
        .solid("office", "Office", Office, [0.0, 0.0, 8.0, 5.0], 3.0, (None, None))
        .door("dock_1", [60.0, 5.0], [60.0, 8.6], 4.0, false)
        .door("dock_2", [60.0, 13.0], [60.0, 16.6], 4.0, false)
        .door("exit_north", [29.0, 40.0], [30.2, 40.0], 2.1, true)
        .door("exit_west", [0.0, 27.4], [0.0, 28.6], 2.1, true)
        .overhead([2.0, 27.7, 58.0, 28.3], 7.8)
        .cameras(7.2, &[
            [0.3, 28.0, 0.0, 8.0],
            [59.7, 28.0, 180.0, 8.0],
            [52.3, 17.5, 180.0, 20.0],
            [8.3, 17.5, 0.0, 20.0],
            [40.3, 17.5, 30.0, 20.0],
            [0.3, 39.8, -50.0, 20.0],
            [31.3, 27.9, -90.0, 40.0],
            [38.0, 27.9, 90.0, 40.0],
            [56.3, 17.5, 240.0, 40.0],
            [8.3, 0.2, 50.0, 30.0],
            [16.3, 17.5, 150.0, 40.0],
            [59.8, 28.3, 140.0, 40.0],
            [24.3, 39.8, -50.0, 40.0],
            [52.3, 0.2, 130.0, 40.0],
            [16.3, 39.8, -130.0, 40.0],
            [0.2, 28.3, -40.0, 40.0],
            [40.3, 17.5, 150.0, 40.0],
            [12.3, 17.5, 240.0, 40.0],
            [40.3, 0.2, 130.0, 40.0],
            [40.3, 11.1, 210.0, 40.0],
            [16.3, 6.2, 0.0, 40.0],
            [12.3, 6.2, 150.0, 40.0],
            [44.3, 39.8, -70.0, 40.0],
            [0.2, 15.2, 0.0, 40.0],
        ])
        .0
}

fn empty_grid(bounds: &Rect, cell_m: f64) -> FloorGrid {
    let size = bounds.size();
    let nx = (size[0] / cell_m).round().max(1.0) as usize;
    let ny = (size[1] / cell_m).round().max(1.0) as usize;
    FloorGrid {
        cell_m,
        origin: bounds.min,
        nx,
        ny,
        cells: vec![Cell::Free; nx * ny],
        top_m: vec![0.0; nx * ny],
    }
}

fn zone_station(zone: &Zone) -> Station {
    Station {
        id: zone.id.clone(),
        label: zone.label.clone(),
        kind: StationKind::PalletSpot,
        footprint: zone.footprint,
        height_m: 0.0,
        work_height_m: Some(0.0),
        stage: zone.stage,
    }
}

/// The layout a perfect scan would produce, taken straight from the scene.
pub fn truth_layout(scene: &Scene) -> Layout {
    let bounds = Rect {
        min: [0.0; 2],
        max: scene.size,
    };
    let mut grid = empty_grid(&bounds, CELL_M);
    let mut stations: Vec<Station> = scene
        .boxes
        .iter()
        .map(|b| Station {
            id: b.id.clone(),
            label: b.label.clone(),
            kind: b.kind,
            footprint: b.footprint,
            height_m: b.height_m,
            work_height_m: b.work_height_m,
            stage: b.stage,
        })
        .collect();
    stations.extend(scene.zones.iter().map(zone_station));
    for s in &stations {
        grid.fill(&s.footprint, s.height_m);
    }
    let gaps = find_gaps(&stations, &bounds, &grid);
    let ceiling = scene
        .overheads
        .iter()
        .map(|o| o.bottom_m)
        .fold(scene.roof_m, f64::min);
    Layout {
        site: scene.name.clone(),
        provenance: Provenance::Simulated {
            scene: scene.name.clone(),
        },
        bounds,
        ceiling_m: Some(ceiling),
        stations,
        doors: scene.doors.clone(),
        gaps,
        grid,
    }
}

/// Share of the joint area that two outlines have in common, by sampling.
fn overlap(a: &Obb, b: &Obb) -> f64 {
    const N: i32 = 24;
    let inside = (0..N * N)
        .filter(|i| {
            let along = |k: i32| (f64::from(k) + 0.5) / f64::from(N) * 2.0 - 1.0;
            b.contains(a.at(a.half[0] * along(i % N), a.half[1] * along(i / N)))
        })
        .count();
    let area = |o: &Obb| 4.0 * o.half[0] * o.half[1];
    let shared = area(a) * inside as f64 / f64::from(N * N);
    shared / (area(a) + area(b) - shared)
}

/// Stands in for the owner naming things on the map of a simulated scene: gives
/// each found station the name, kind, stage and work height of the scene box it
/// overlaps, names the doors, and marks the pallet spots, which are only paint.
/// Sizes stay as scanned. Returns the ids of scene boxes and doors the scan missed.
pub fn apply_labels(layout: &mut Layout, scene: &Scene) -> Vec<String> {
    // The scan may be too large or too small, so compare in its own scale.
    let size = layout.bounds.size();
    let ratios: Vec<f64> = [("wall:west", "wall:east"), ("wall:south", "wall:north")]
        .iter()
        .enumerate()
        .filter(|(_, (a, b))| layout.wall_seen(a) && layout.wall_seen(b))
        .map(|(axis, _)| size[axis] / scene.size[axis])
        .collect();
    let s = if ratios.is_empty() {
        1.0
    } else {
        ratios.iter().sum::<f64>() / ratios.len() as f64
    };
    let grown = |o: &Obb| Obb {
        center: o.center.map(|x| x * s),
        half: o.half.map(|x| x * s),
        yaw: o.yaw,
    };
    let mut missed = Vec::new();
    let mut found = Vec::new();
    for b in &scene.boxes {
        let want = grown(&b.footprint);
        let best = (0..layout.stations.len())
            .map(|i| (i, overlap(&layout.stations[i].footprint, &want)))
            .max_by(|x, y| x.1.total_cmp(&y.1));
        match best {
            Some((i, share)) if share > 0.4 => {
                let mut st = layout.stations.remove(i);
                st.id.clone_from(&b.id);
                st.label.clone_from(&b.label);
                st.kind = b.kind;
                st.work_height_m = b.work_height_m.map(|h| h * s);
                st.stage = b.stage;
                found.push(st);
            }
            _ => missed.push(b.id.clone()),
        }
    }
    for z in &scene.zones {
        let mut st = zone_station(z);
        st.footprint = grown(&z.footprint);
        layout.grid.fill(&st.footprint, 0.0);
        found.push(st);
    }
    // Whatever matched nothing keeps its place at the end, still unnamed.
    found.append(&mut layout.stations);
    layout.stations = found;
    for d in &scene.doors {
        let mid = [0, 1].map(|x| (d.a[x] + d.b[x]) / 2.0 * s);
        let near = layout.doors.iter_mut().find(|f| {
            let at = [0, 1].map(|x| (f.a[x] + f.b[x]) / 2.0);
            (at[0] - mid[0]).hypot(at[1] - mid[1]) < 0.5 * d.width_m() * s
        });
        match near {
            Some(f) => {
                f.id.clone_from(&d.id);
                f.is_exit = d.is_exit;
            }
            None => missed.push(d.id.clone()),
        }
    }
    layout.gaps = find_gaps(&layout.stations, &layout.bounds, &layout.grid);
    missed
}

/// Stands in for the owner with a tape: gives the hall's true length and width
/// and finalises. For simulated scenes only; a real layout needs real answers.
pub fn confirm_simulated(layout: Layout, scene: &Scene) -> Result<ConfirmedLayout, Vec<Blocker>> {
    let made_up = matches!(layout.provenance, Provenance::Simulated { .. });
    let mut session = ScanSession::new(layout, 0.15);
    if !made_up {
        return session.finalise();
    }
    let (long, short) = if scene.size[0] >= scene.size[1] {
        (scene.size[0], scene.size[1])
    } else {
        (scene.size[1], scene.size[0])
    };
    for (id, value) in [("room:length", long), ("room:width", short)] {
        // A wall the scan never saw has no size to answer; finalise reports that.
        let _ = session.answer(id, Answer::Measured(value));
    }
    session.finalise()
}

/// How the simulated depth differs from the truth.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NoiseModel {
    /// Standard deviation of each pixel's depth, relative, independent per pixel.
    /// Real learned depth also bends over whole surfaces; this model does not.
    pub rel_sigma: f64,
    /// One factor on every distance, camera positions included, as when a
    /// multi-view reconstruction comes out at the wrong scale.
    pub scale_bias: f64,
    /// Share of pixels with no data.
    pub hole_rate: f64,
    pub seed: u64,
}

impl NoiseModel {
    pub const NONE: Self = Self {
        rel_sigma: 0.0,
        scale_bias: 1.0,
        hole_rate: 0.0,
        seed: 0,
    };
}

/// Ground outside an open door is visible this far from the hall.
const OUTSIDE_M: f64 = 30.0;

/// Where a ray enters a solid standing between two heights, as a multiple of `dir`.
fn enter(footprint: &Obb, z: [f64; 2], eye: V3, dir: V3) -> Option<f64> {
    let [u, v] = footprint.axes();
    let o = footprint.local([eye[0], eye[1]]);
    let slabs = [
        (
            o[0],
            dir[0] * u[0] + dir[1] * u[1],
            -footprint.half[0],
            footprint.half[0],
        ),
        (
            o[1],
            dir[0] * v[0] + dir[1] * v[1],
            -footprint.half[1],
            footprint.half[1],
        ),
        (eye[2], dir[2], z[0], z[1]),
    ];
    let (mut near, mut far) = (0.0_f64, f64::INFINITY);
    for (o, d, lo, hi) in slabs {
        if d == 0.0 {
            if o < lo || o > hi {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo - o) / d, (hi - o) / d);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near < far && near > 0.0).then_some(near)
}

impl Scene {
    /// Distance to the first surface along `dir`, as a multiple of it. `None` when
    /// the ray leaves through a door into the open.
    fn cast(&self, eye: V3, dir: V3) -> Option<f64> {
        let solids = self.boxes.iter().map(|b| (b.footprint, [0.0, b.height_m]));
        let beams = self
            .overheads
            .iter()
            .map(|o| (o.footprint.into(), [o.bottom_m, self.roof_m]));
        let solid = solids
            .chain(beams)
            .filter_map(|(f, z)| enter(&f, z, eye, dir))
            .fold(f64::INFINITY, f64::min);
        let plane = |axis: usize, at: f64| match (at - eye[axis]) / dir[axis] {
            t if t > 0.0 => t,
            _ => f64::INFINITY,
        };
        let wall = plane(0, 0.0)
            .min(plane(0, self.size[0]))
            .min(plane(1, 0.0))
            .min(plane(1, self.size[1]));
        let floor = plane(2, 0.0);
        let shell = wall.min(floor).min(plane(2, self.roof_m));
        if solid < shell {
            return Some(solid);
        }
        if shell == wall && self.through_door(math::add(eye, math::scale(dir, wall))) {
            let p = math::add(eye, math::scale(dir, floor));
            let near = |axis: usize| p[axis] > -OUTSIDE_M && p[axis] < self.size[axis] + OUTSIDE_M;
            return (floor.is_finite() && near(0) && near(1)).then_some(floor);
        }
        shell.is_finite().then_some(shell)
    }

    fn through_door(&self, p: V3) -> bool {
        self.doors.iter().any(|d| {
            let (dx, dy) = (d.b[0] - d.a[0], d.b[1] - d.a[1]);
            let len = dx.hypot(dy);
            let along = ((p[0] - d.a[0]) * dx + (p[1] - d.a[1]) * dy) / len;
            let off = ((p[0] - d.a[0]) * dy - (p[1] - d.a[1]) * dx) / len;
            off.abs() < 1e-6
                && along > 0.0
                && along < len
                && p[2] < d.height_m.unwrap_or(f64::INFINITY)
        })
    }
}

/// SIMULATED depth image: exact ray casting against the scene, then noise.
pub fn render_depth(scene: &Scene, cam: &SceneCamera, noise: &NoiseModel) -> DepthView {
    let k = cam.intrinsics;
    // Every camera gets its own noise from one seed.
    let salt = cam.id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    let mut rng = Rng::new(noise.seed ^ salt);
    let mut depth_m = Vec::with_capacity(k.width * k.height);
    for v in 0..k.height {
        for u in 0..k.width {
            let ray = math::mat_vec(&cam.pose.r, k.unproject([u as f64, v as f64], 1.0));
            let hole = rng.uniform() < noise.hole_rate;
            let error = 1.0 + noise.rel_sigma * rng.normal();
            depth_m.push(match scene.cast(cam.pose.t, ray) {
                Some(d) if !hole => (d * noise.scale_bias * error) as f32,
                _ => 0.0,
            });
        }
    }
    DepthView {
        camera_id: cam.id.clone(),
        intrinsics: k,
        pose: Pose {
            r: cam.pose.r,
            t: math::scale(cam.pose.t, noise.scale_bias),
        },
        depth_m,
        provenance: Provenance::Simulated {
            scene: scene.name.clone(),
        },
    }
}

/// Bends a depth image the way learned depth goes wrong: whole regions too near or
/// too far by a smoothly changing share, `rel` root mean square. Averaging pixels
/// does not remove this, so it is the harder and more honest test.
pub fn bend_depth(view: &mut DepthView, rel: f64, seed: u64) {
    let k = view.intrinsics;
    let mut rng = Rng::new(seed);
    // Six slow waves, about half to two across the picture.
    let waves: [[f64; 3]; 6] = std::array::from_fn(|_| {
        let heading = std::f64::consts::TAU * rng.uniform();
        let turns = std::f64::consts::TAU * (0.5 + 1.5 * rng.uniform()) / k.width as f64;
        [
            turns * heading.cos(),
            turns * heading.sin(),
            std::f64::consts::TAU * rng.uniform(),
        ]
    });
    let size = rel * (2.0 / waves.len() as f64).sqrt();
    for (i, d) in view.depth_m.iter_mut().enumerate() {
        let (u, v) = ((i % k.width) as f64, (i / k.width) as f64);
        let bend: f64 = waves
            .iter()
            .map(|w| (w[0] * u + w[1] * v + w[2]).sin())
            .sum();
        *d *= (1.0 + size * bend) as f32;
    }
}
