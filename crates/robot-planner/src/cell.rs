//! Where a fixed arm stands, and every point it has to serve.

use std::f64::consts::{FRAC_PI_2, PI};

use site_scan::session::ConfirmedLayout;
use site_scan::types::{Cell, Obb, Station};

use crate::column_arm::{ArmTask, BASE_HALF_M, LONGEST_REACH_M, SHOULDER_OFFSET_M, column_arm};
use crate::concept::ConceptError;
use crate::kinematics::{
    CARRY_CLEARANCE_M, JointMove, ToolPose, arm_cycle, ik, link_poses, to_base, to_world, wrap,
};
use crate::lift_cart::{cart_length_m, cart_width_needs_m};
use crate::physics::{ASSUMED, Constant};
use crate::route::{Passage, RouteMap, dist, distance_to, lerp};
use crate::types::{Job, JobKind, Load, RobotConcept, Route, Shape, SiteBrief};

type P2 = [f64; 2];

/// Height of an empty pallet.
pub const PALLET_HEIGHT_M: Constant = Constant {
    name: "Height of an empty pallet",
    value: 0.16,
    unit: "m",
    source: "https://bidplus.gem.gov.in/bidding/bid/showCatalogue/ihtIhgQNDZ8ifvnatU6dYQqwfYkLW6Q6nf8_OXpiYeo",
};
/// Work height used when nobody gave one.
pub const USUAL_WORK_HEIGHT_M: Constant = Constant {
    name: "Work height of a station when nobody gave one",
    value: 0.9,
    unit: "m",
    source: ASSUMED,
};
/// Spacing of the places tried for the base, metres.
const TRY_STEP_M: f64 = 0.1;
/// Places looked at before giving up, best first.
const PLACES_TRIED: usize = 400;
/// Best places that are checked in full before giving up.
const FULL_CHECKS: usize = 40;
/// Working arms to compare before the lightest one is taken.
const COMPARE: usize = 4;

/// The points one arm job is about, in the world.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Handover {
    /// Grip point of the waiting item.
    pub pick: ToolPose,
    /// Grip points where items go, in the order they are filled.
    pub places: Vec<ToolPose>,
    /// The pallet, for a stacking job.
    pub pallet: Option<Obb>,
}

impl Handover {
    fn drop_middle(&self) -> P2 {
        self.pallet
            .map_or_else(|| self.places.first().map_or([0.0; 2], floor), |p| p.center)
    }
}

/// An arm job with its base: what the simulator and the viewer need.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArmCell {
    /// x, y and yaw of the base in the world.
    pub base: [f64; 3],
    /// Everything below is in the frame of the base.
    pub pick: ToolPose,
    /// In filling order: layer by layer, far side first.
    pub places: Vec<ToolPose>,
}

/// Floor under the base plate of an arm standing at `base`.
pub fn foot(base: [f64; 3]) -> Obb {
    Obb {
        center: [base[0], base[1]],
        half: [BASE_HALF_M; 2],
        yaw: base[2],
    }
}

/// Item positions in one pallet layer as (x, y, yaw) from the pallet centre.
///
/// Tries every pattern of four blocks turned against each other, the usual way
/// to fill a pallet with cases that do not divide its sides evenly.
pub fn layer_pattern(pallet_m: [f64; 2], item_m: [f64; 2]) -> Vec<[f64; 3]> {
    let [p, q] = pallet_m;
    let [l, w] = item_m;
    let count = |room: f64, size: f64| ((room + 1e-9) / size).floor().max(0.0) as usize;
    let fits = |a: f64, b: f64, limit: f64| a + b <= limit + 1e-9;
    let size = |n: usize, s: f64| n as f64 * s;
    let mut best = (0, [[0; 2]; 4]);
    // Blocks 0 and 2 lie lengthways in opposite corners, 1 and 3 crossways.
    for a in 0..=count(p, l) {
        for b in 0..=count(q, w) {
            for c in 0..=count(p - size(a, l), w) {
                for d in 0..=count(q, l) {
                    for e in 0..=count(p, l) {
                        for f in 0..=count(q - size(d, l), w) {
                            let clear_02 =
                                fits(size(a, l), size(e, l), p) || fits(size(b, w), size(f, w), q);
                            if !clear_02 {
                                continue;
                            }
                            let g = if f == 0 {
                                count(p, w)
                            } else {
                                count(p - size(e, l), w)
                            };
                            let h = count(q - size(b, w), l);
                            // Shrink the last block if it meets the second one.
                            let g = if fits(size(d, l), size(h, l), q) {
                                g
                            } else {
                                g.min(count(p - size(c, w), w))
                            };
                            let n = a * b + c * d + e * f + g * h;
                            if n > best.0 {
                                best = (n, [[a, b], [c, d], [e, f], [g, h]]);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for (k, [nx, ny]) in best.1.into_iter().enumerate() {
        let (dx, dy, yaw) = if k % 2 == 0 {
            (l, w, 0.0)
        } else {
            (w, l, FRAC_PI_2)
        };
        for ix in 0..nx {
            for iy in 0..ny {
                let (x, y) = ((ix as f64 + 0.5) * dx, (iy as f64 + 0.5) * dy);
                out.push(match k {
                    0 => [x - p / 2.0, y - q / 2.0, yaw],
                    1 => [p / 2.0 - x, y - q / 2.0, yaw],
                    2 => [p / 2.0 - x, q / 2.0 - y, yaw],
                    _ => [x - p / 2.0, q / 2.0 - y, yaw],
                });
            }
        }
    }
    out
}

/// Whole layers that fit under a stack height.
pub fn layers(stack_height_m: f64, item_height_m: f64) -> u32 {
    ((stack_height_m - PALLET_HEIGHT_M.value + 1e-9) / item_height_m)
        .floor()
        .max(0.0) as u32
}

/// Items on a finished pallet.
pub fn items_per_pallet(pallet_m: [f64; 2], item: &Load, stack_height_m: f64) -> u32 {
    let per_layer = layer_pattern(pallet_m, [item.size_m[0], item.size_m[1]]).len() as u32;
    per_layer * layers(stack_height_m, item.size_m[2])
}

fn station<'a>(layout: &'a ConfirmedLayout, id: &str) -> Result<&'a Station, ConceptError> {
    layout
        .layout()
        .station(id)
        .ok_or_else(|| ConceptError::UnknownStation(id.to_string()))
}

/// Points where an item can wait at the edge of a station, as (floor point,
/// outward direction). Low stations hold it on top; at a tall machine it waits
/// on a short table in front.
fn edge_points(s: &Station, item: &Load, layout: &ConfirmedLayout) -> Vec<(P2, f64)> {
    let work = s.work_height_m.unwrap_or(USUAL_WORK_HEIGHT_M.value);
    let on_top = s.height_m <= work + 0.15;
    let inset = item.size_m[0] / 2.0 + 0.03;
    let mut out = Vec::new();
    for side in 0..4 {
        let along_axis = side % 2;
        let sign = if side < 2 { 1.0 } else { -1.0 };
        let depth = s.footprint.half[1 - along_axis];
        let room = s.footprint.half[along_axis] - item.size_m[1] / 2.0;
        let out_dir = s.footprint.yaw + if along_axis == 0 { FRAC_PI_2 } else { 0.0 };
        let out_dir = wrap(if sign > 0.0 { out_dir } else { out_dir + PI });
        let n = (room.max(0.0) * 2.0 / 0.25).ceil() as usize;
        for i in 0..=n {
            let t = if n == 0 {
                0.0
            } else {
                -room + 2.0 * room * i as f64 / n as f64
            };
            let d = sign * if on_top { depth - inset } else { depth + inset };
            let p = if along_axis == 0 {
                s.footprint.at(t, d)
            } else {
                s.footprint.at(d, t)
            };
            if on_top || layout.layout().grid.at(p) == Cell::Free {
                out.push((p, out_dir));
            }
        }
    }
    out
}

/// Every sensible way to hand items over for a job, best guess first.
///
/// # Errors
/// When a station is unknown or the job is not one for a fixed arm.
pub fn handovers(job: &Job, layout: &ConfirmedLayout) -> Result<Vec<Handover>, ConceptError> {
    match &job.kind {
        JobKind::Palletise {
            pick_station,
            pallet_station,
            item,
            pallet_m,
            stack_height_m,
            ..
        } => {
            let from = station(layout, pick_station)?;
            let spot = station(layout, pallet_station)?;
            let pallet = Obb {
                center: spot.footprint.center,
                half: [pallet_m[0] / 2.0, pallet_m[1] / 2.0],
                yaw: spot.footprint.yaw,
            };
            let layer = layer_pattern(*pallet_m, [item.size_m[0], item.size_m[1]]);
            let places: Vec<ToolPose> = (1..=layers(*stack_height_m, item.size_m[2]))
                .flat_map(|k| {
                    let top = PALLET_HEIGHT_M.value + f64::from(k) * item.size_m[2];
                    // Every second layer is mirrored so the layers lock together.
                    let mirror = if k % 2 == 0 { -1.0 } else { 1.0 };
                    layer.iter().map(move |s| {
                        let [x, y] = pallet.at(mirror * s[0], s[1]);
                        ToolPose {
                            xyz: [x, y, top],
                            yaw: wrap(pallet.yaw + s[2]),
                        }
                    })
                })
                .collect();
            if places.is_empty() {
                return Err(ConceptError::NoRoom {
                    what: "one item on this pallet".to_string(),
                    need_m: PALLET_HEIGHT_M.value + item.size_m[2],
                    have_m: *stack_height_m,
                });
            }
            let top = from.work_height_m.unwrap_or(USUAL_WORK_HEIGHT_M.value) + item.size_m[2];
            let mut all: Vec<Handover> = edge_points(from, item, layout)
                .into_iter()
                .map(|(p, yaw)| Handover {
                    pick: ToolPose {
                        xyz: [p[0], p[1], top],
                        yaw,
                    },
                    places: places.clone(),
                    pallet: Some(pallet),
                })
                .collect();
            let far = |h: &Handover| dist([h.pick.xyz[0], h.pick.xyz[1]], pallet.center);
            all.sort_by(|a, b| far(a).total_cmp(&far(b)));
            // The far side of the machine is never the better place to pick from.
            all.truncate(12);
            Ok(all)
        }
        JobKind::Tend {
            station: id, item, ..
        } => {
            let s = station(layout, id)?;
            let top = s.work_height_m.unwrap_or(USUAL_WORK_HEIGHT_M.value) + item.size_m[2];
            let tray = USUAL_WORK_HEIGHT_M.value + item.size_m[2];
            let mut all = Vec::new();
            for (p, dir) in edge_points(s, item, layout) {
                for side in [-1.0, 1.0] {
                    // A tray stands 1 m to the side and 1 m out from the machine.
                    let (sin, cos) = dir.sin_cos();
                    let t = [p[0] + cos - side * sin, p[1] + sin + side * cos];
                    if layout.layout().grid.at(t) == Cell::Free {
                        all.push(Handover {
                            pick: ToolPose {
                                xyz: [p[0], p[1], top],
                                yaw: dir,
                            },
                            places: vec![ToolPose {
                                xyz: [t[0], t[1], tray],
                                yaw: dir,
                            }],
                            pallet: None,
                        });
                    }
                }
            }
            Ok(all)
        }
        _ => Err(ConceptError::NotOffered),
    }
}

/// The way a base at `p` faces: half way between the pick point and the drop
/// area. Also the angle between the two.
fn facing(p: P2, h: &Handover) -> (f64, f64) {
    let toward = |q: P2| (q[1] - p[1]).atan2(q[0] - p[0]);
    let a = toward(floor(&h.pick));
    let spread = wrap(toward(h.drop_middle()) - a);
    (wrap(a + spread / 2.0), spread)
}

/// A place for a base, and which handover it serves.
struct Stand {
    base: [f64; 3],
    handover: usize,
    /// Farthest point to serve, measured from the turning axis.
    far_m: f64,
}

fn floor(p: &ToolPose) -> P2 {
    [p.xyz[0], p.xyz[1]]
}

/// All free places for a base, the shortest reach first. `offset_m` is how far
/// the turning axis sits in front of the middle of the base.
fn stands(all: &[Handover], item: &Load, map: &RouteMap, offset_m: f64) -> Vec<Stand> {
    let keep_off = 0.15 + item.size_m[0].hypot(item.size_m[1]) / 2.0 + 0.05;
    let mut out = Vec::new();
    for (handover, h) in all.iter().enumerate() {
        let target = h.drop_middle();
        // With an offset axis the pallet corners must be covered too.
        let mut points: Vec<P2> = h.places.iter().map(floor).chain([floor(&h.pick)]).collect();
        if offset_m > 0.0 {
            points.extend(h.pallet.iter().flat_map(Obb::corners));
        }
        let mid = [
            (h.pick.xyz[0] + target[0]) / 2.0,
            (h.pick.xyz[1] + target[1]) / 2.0,
        ];
        let n = (LONGEST_REACH_M / TRY_STEP_M) as i32;
        for iy in -n..=n {
            for ix in -n..=n {
                let p = [
                    mid[0] + f64::from(ix) * TRY_STEP_M,
                    mid[1] + f64::from(iy) * TRY_STEP_M,
                ];
                // Half the diagonal of the base plate must be free all round.
                if map.clearance_at(p) < BASE_HALF_M * 2f64.sqrt() {
                    continue;
                }
                let (yaw, spread) = facing(p, h);
                let axis = [p[0] + offset_m * yaw.cos(), p[1] + offset_m * yaw.sin()];
                if points.iter().any(|q| dist(p, *q) < keep_off) {
                    continue;
                }
                let far_m = points.iter().map(|q| dist(axis, *q)).fold(0.0, f64::max);
                out.push((
                    // Wide swings cost time, so a little more reach may be worth it.
                    far_m + 0.2 * spread.abs(),
                    Stand {
                        base: [p[0], p[1], yaw],
                        handover,
                        far_m,
                    },
                ));
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter().map(|(_, s)| s).collect()
}

/// What a six-axis arm on a pedestal has to reach for a job.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReachNeed {
    /// Where it stands: x, y and yaw.
    pub base: [f64; 3],
    /// Farthest point on the floor plan, measured from the middle of the base.
    pub out_m: f64,
    /// Lowest and highest grip point above the floor.
    pub height_m: [f64; 2],
}

impl ReachNeed {
    /// Straight reach needed from a shoulder at the middle of the height range.
    pub fn reach_m(&self) -> f64 {
        self.out_m
            .hypot((self.height_m[1] - self.height_m[0]) / 2.0)
    }

    /// Highest grip point for an arm of this reach on the same pedestal.
    pub fn top_for_m(&self, reach_m: f64) -> f64 {
        let up = (reach_m * reach_m - self.out_m * self.out_m)
            .max(0.0)
            .sqrt();
        (self.height_m[0] + self.height_m[1]) / 2.0 + up
    }
}

/// The place for a base that asks for the least reach, on floor that is free in
/// `map`, and without closing a way that is open in `lanes`. `None` when there is
/// no such place.
pub fn reach_need(
    job: &Job,
    layout: &ConfirmedLayout,
    brief: &SiteBrief,
    map: &RouteMap,
    lanes: &RouteMap,
) -> Option<ReachNeed> {
    let item = job_item(job)?;
    let all = handovers(job, layout).ok()?;
    let ways = ways_in_use(brief, lanes);
    let mut needs: Vec<ReachNeed> = stands(&all, &item, map, 0.0)
        .iter()
        .map(|s| {
            let h = &all[s.handover];
            let heights = || h.places.iter().chain([&h.pick]).map(|p| p.xyz[2]);
            ReachNeed {
                base: s.base,
                out_m: s.far_m,
                height_m: [
                    heights().fold(f64::INFINITY, f64::min),
                    heights().fold(0.0, f64::max) + item.size_m[2] + CARRY_CLEARANCE_M,
                ],
            }
        })
        .collect();
    needs.sort_by(|a, b| a.reach_m().total_cmp(&b.reach_m()));
    needs
        .into_iter()
        .take(PLACES_TRIED)
        .find(|n| keeps_ways_open(&ways, lanes, &foot(n.base)))
}

pub(crate) fn job_item(job: &Job) -> Option<Load> {
    match &job.kind {
        JobKind::Palletise { item, .. } | JobKind::Tend { item, .. } => Some(*item),
        JobKind::Move { load, .. } => Some(*load),
        _ => None,
    }
}

/// Items an arm has to move in an hour.
pub(crate) fn items_per_h(job: &Job) -> f64 {
    match &job.kind {
        JobKind::Palletise { items_per_min, .. } => items_per_min * 60.0,
        // One in and one out per cycle.
        JobKind::Tend { cycles_per_h, .. } => 2.0 * cycles_per_h,
        _ => 0.0,
    }
}

/// The ways other jobs need, each at the best width it has today.
fn ways_in_use(brief: &SiteBrief, map: &RouteMap) -> Vec<(Passage, Route)> {
    let ways = brief.jobs.iter().filter_map(|j| match &j.kind {
        JobKind::Move { from, to, load, .. } => Some((from, to, load)),
        _ => None,
    });
    ways.filter_map(|(from, to, load)| {
        let body = load.size_m[0].min(load.size_m[1]);
        cart_width_needs_m(load).into_iter().find_map(|w| {
            let passage = Passage::new(w, body).with_length(cart_length_m(load));
            Some((passage, map.route(from, to, &passage).ok()?))
        })
    })
    .collect()
}

/// Whether every way still works with the foot of an arm on the floor. An arm
/// that blocks the only way to its own pallet is no use.
fn keeps_ways_open(ways: &[(Passage, Route)], map: &RouteMap, foot: &Obb) -> bool {
    let near = |(passage, route): &&(Passage, Route)| {
        route.points.windows(2).any(|w| {
            let n = (dist(w[0], w[1]) / 0.1).ceil().max(1.0) as usize;
            (0..=n).any(|i| {
                distance_to(foot, lerp(w[0], w[1], i as f64 / n as f64)) < passage.width_m / 2.0
            })
        })
    };
    let touched: Vec<_> = ways.iter().filter(near).collect();
    if touched.is_empty() {
        return true;
    }
    let blocked = map.with_obstacle(foot);
    touched
        .iter()
        .all(|(passage, r)| blocked.has_way(&r.from, &r.to, passage))
}

/// Finds a place for a made-to-measure arm and sizes the arm for it.
///
/// # Errors
/// Says what stands in the way, with the needed and the available figure.
pub fn arm_for(
    job: &Job,
    layout: &ConfirmedLayout,
    map: &RouteMap,
    brief: &SiteBrief,
) -> Result<RobotConcept, ConceptError> {
    let item = job_item(job).ok_or(ConceptError::NotOffered)?;
    let all = handovers(job, layout)?;
    let places = stands(&all, &item, map, SHOULDER_OFFSET_M);
    let Some(nearest) = places.first() else {
        return Err(ConceptError::NoRoom {
            what: "the foot of an arm between the pick point and the drop point".to_string(),
            need_m: 2.0 * BASE_HALF_M,
            have_m: 0.0,
        });
    };
    if nearest.far_m > LONGEST_REACH_M {
        return Err(ConceptError::TooFar {
            need_m: nearest.far_m,
            have_m: LONGEST_REACH_M,
        });
    }
    let ceiling_m = layout.ceiling_lower().ok_or(ConceptError::NoCeiling)?;
    let ways = ways_in_use(brief, map);
    let mut best_error = None;
    let mut found: Vec<RobotConcept> = Vec::new();
    'places: for s in places
        .iter()
        .filter(|s| s.far_m <= LONGEST_REACH_M)
        .take(PLACES_TRIED)
        .filter(|s| keeps_ways_open(&ways, map, &foot(s.base)))
        .take(FULL_CHECKS)
    {
        let h = &all[s.handover];
        let local = |p: &ToolPose| to_base(s.base, *p);
        for elbow_left in [true, false] {
            let task = ArmTask {
                job_id: job.id.clone(),
                item,
                pick: local(&h.pick),
                places: h.places.iter().map(local).collect(),
                corners: h.pallet.map_or_else(Vec::new, |p| {
                    p.corners()
                        .iter()
                        .map(|c| {
                            let q = local(&ToolPose {
                                xyz: [c[0], c[1], 0.0],
                                yaw: 0.0,
                            });
                            floor(&q)
                        })
                        .collect()
                }),
                elbow_left,
                items_per_h: items_per_h(job),
                shift_h: brief.shift_h,
                ceiling_m,
                base: Some(s.base),
            };
            let error = match column_arm(&task) {
                // Another place cannot make the roof higher or the item lighter.
                Err(e @ (ConceptError::TooTall { .. } | ConceptError::TooHeavy { .. })) => {
                    return Err(e);
                }
                Err(e) => e,
                Ok(arm) => match arm_cell(&arm, job, layout) {
                    Some(cell) if sweeps_clear(&arm, &cell, h, &item, layout) => {
                        found.push(arm);
                        if found.len() == COMPARE {
                            break 'places;
                        }
                        continue;
                    }
                    _ => ConceptError::NoRoom {
                        what: "the arm to swing without touching a machine or a wall".to_string(),
                        need_m: arm.reach_m,
                        have_m: map.clearance_at([s.base[0], s.base[1]]),
                    },
                },
            };
            // An arm that fits and is too slow says more than one that does not fit.
            let slow = matches!(error, ConceptError::TooSlow { .. });
            if best_error.is_none()
                || slow && !matches!(best_error, Some(ConceptError::TooSlow { .. }))
            {
                best_error = Some(error);
            }
        }
    }
    found
        .into_iter()
        .min_by(|a, b| a.total_mass_kg.total_cmp(&b.total_mass_kg))
        .ok_or_else(|| {
            best_error.unwrap_or(ConceptError::NoRoom {
                what: "the foot of an arm that leaves the lanes open".to_string(),
                need_m: 2.0 * BASE_HALF_M,
                have_m: 0.0,
            })
        })
}

/// The points an arm concept serves, in its own frame, with the item turned the
/// way that spares the wrist. `None` when the concept has no base, or cannot
/// reach every point of this job.
pub fn arm_cell(arm: &RobotConcept, job: &Job, layout: &ConfirmedLayout) -> Option<ArmCell> {
    let base = arm.base?;
    let item_h = job_item(job)?.size_m[2];
    let mut all = handovers(job, layout).ok()?;
    // The arm was turned to face its own pick point, which tells it apart.
    all.retain(|h| wrap(facing([base[0], base[1]], h).0 - base[2]).abs() < 1e-6);
    all.into_iter().find_map(|h| {
        let easiest = |p: &ToolPose, wrist: f64| {
            let q = to_base(base, *p);
            [q.yaw, q.yaw + PI]
                .into_iter()
                .filter_map(|yaw| {
                    let turn = ik(arm, q.xyz, yaw)?[3];
                    let yaw = wrap(yaw);
                    Some((ToolPose { yaw, ..q }, turn))
                })
                .min_by(|a, b| (a.1 - wrist).abs().total_cmp(&(b.1 - wrist).abs()))
        };
        let (pick, wrist) = easiest(&h.pick, 0.0)?;
        let mut places = h
            .places
            .iter()
            .map(|p| Some(easiest(p, wrist)?.0))
            .collect::<Option<Vec<_>>>()?;
        // Far side first within a layer, so no item is carried over its neighbours.
        let far = |p: &ToolPose| (p.xyz[0] - SHOULDER_OFFSET_M).hypot(p.xyz[1]);
        places.sort_by(|a, b| {
            let layer = (a.xyz[2] - b.xyz[2]).abs() < 1e-6;
            if layer {
                far(b).total_cmp(&far(a))
            } else {
                a.xyz[2].total_cmp(&b.xyz[2])
            }
        });
        places
            .iter()
            .all(|p| arm_cycle(arm, pick, *p, item_h).is_some())
            .then_some(ArmCell { base, pick, places })
    })
}

/// Moves the arm through every swing of the job and checks both links and the
/// carried item against the confirmed floor map and the arm's own column.
fn sweeps_clear(
    arm: &RobotConcept,
    cell: &ArmCell,
    h: &Handover,
    item: &Load,
    layout: &ConfirmedLayout,
) -> bool {
    let grid = &layout.layout().grid;
    let (Some(tube), Some(column)) = (box_side(arm, 2), box_side(arm, 0)) else {
        return false;
    };
    // The item may touch what it is picked from and put on.
    let own = |p: P2| {
        h.pallet.is_some_and(|o| o.contains(p))
            || h.places.iter().chain([&h.pick]).any(|t| {
                dist(floor(t), p) < item.size_m[0].hypot(item.size_m[1]) / 2.0 + grid.cell_m
            })
    };
    let blocked = |local: P2, bottom_m: f64, may_touch: bool| {
        let w = to_world(
            cell.base,
            ToolPose {
                xyz: [local[0], local[1], bottom_m],
                yaw: 0.0,
            },
        );
        let p = floor(&w);
        match grid.index(p) {
            None => true,
            Some(i) => match grid.cells[i] {
                Cell::Unknown => true,
                Cell::Free => false,
                Cell::Occupied => {
                    f64::from(grid.top_m[i]) > bottom_m - 0.02 && !(may_touch && own(p))
                }
            },
        }
    };
    let near_column = |p: P2, keep: f64| {
        let half = column / 2.0;
        (p[0].abs() - half)
            .max(0.0)
            .hypot((p[1].abs() - half).max(0.0))
            < keep
    };
    let pose_is_clear = |q: &[f64], holding: bool| {
        let Some(links) = link_poses(arm, q) else {
            return false;
        };
        let (elbow, wrist, tool) = (links[3].xyz, links[4].xyz, links[5]);
        let shoulder = links[2].xyz;
        let along = |a: [f64; 3], b: [f64; 3], bottom: f64| {
            (0..=12).all(|i| {
                let t = f64::from(i) / 12.0;
                let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                !blocked(p, bottom, false) && !near_column(p, tube / 2.0 + 0.02)
            })
        };
        let (s, c) = tool.yaw.sin_cos();
        let item_clear = !holding
            || [-1.0, 0.0, 1.0].iter().all(|u| {
                [-1.0, 0.0, 1.0].iter().all(|v| {
                    let (dx, dy) = (u * item.size_m[0] / 2.0, v * item.size_m[1] / 2.0);
                    let p = [tool.xyz[0] + c * dx - s * dy, tool.xyz[1] + s * dx + c * dy];
                    !blocked(p, tool.xyz[2] - item.size_m[2], true) && !near_column(p, 0.02)
                })
            });
        along(shoulder, elbow, shoulder[2] - tube / 2.0)
            && along(elbow, wrist, elbow[2] - tube / 2.0)
            && item_clear
    };
    let move_is_clear = |m: &JointMove, holding: bool| {
        (0..=12).all(|i| pose_is_clear(&m.at(m.seconds * f64::from(i) / 12.0), holding))
    };
    cell.places.iter().all(|p| {
        arm_cycle(arm, cell.pick, *p, item.size_m[2])
            .is_some_and(|steps| steps.iter().all(|s| move_is_clear(&s.joints, s.holding)))
    })
}

/// Side of the square tube drawn first on link `i`.
fn box_side(arm: &RobotConcept, i: usize) -> Option<f64> {
    arm.links
        .get(i)?
        .visuals
        .iter()
        .find_map(|v| match v.shape {
            Shape::Box { size } if v.role == "arm" || size[2] > 1.0 => Some(size[1]),
            _ => None,
        })
}
