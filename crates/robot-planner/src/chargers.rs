//! Where charging stations can stand.

use std::f64::consts::{FRAC_PI_2, PI};

use site_scan::session::ConfirmedLayout;
use site_scan::types::{Cell, Door, Obb, StationKind};

use crate::physics::{ASSUMED, Constant};
use crate::route::{
    Passage, RouteMap, SHARP_RAD, WET_ZONE_M, dist, distance_to, ends_of_lane, lerp,
};
use crate::types::ChargerSite;

type P2 = [f64; 2];

const MIR250: &str = "https://www.hartfiel.com/wp-content/uploads/2024/04/MiR250-Specs.pdf";
const HDI: &str = "https://www.hdi.global/globalassets/downloadcenter/ch_de/risk-consulting/en/reg_batterieladegeraete_eng_170814.pdf";

const fn rule(name: &'static str, value: f64, source: &'static str) -> Constant {
    Constant {
        name,
        value,
        unit: "m",
        source,
    }
}

/// Clear floor in front of a charger, as the MiR250 asks for.
pub const CLEAR_FRONT_M: Constant = rule("Free floor in front of a charger", 2.8, MIR250);
/// Clear floor on the two sides of the charger marker.
pub const CLEAR_RIGHT_M: Constant =
    rule("Free floor to the right of a charger marker", 0.7, MIR250);
pub const CLEAR_LEFT_M: Constant = rule("Free floor to the left of a charger marker", 0.35, MIR250);
pub const FROM_DOOR_M: Constant =
    rule("Distance from a charger to a door or an exit", 1.0, ASSUMED);
pub const FROM_STORAGE_M: Constant = rule(
    "Distance from a charger to stored goods that can burn",
    2.5,
    HDI,
);
pub const FROM_WET_M: Constant = rule(
    "Distance from a charger to a wet machine",
    WET_ZONE_M,
    ASSUMED,
);
pub const BETWEEN_CHARGERS_M: Constant = rule("Distance between two chargers", 0.8, MIR250);
/// Free strip from a door into the hall that stays open for people.
const DOOR_STRIP_M: f64 = 1.5;
/// Gap kept behind the charger for its cables and air, metres.
const OFF_WALL_M: f64 = 0.1;
/// Space between a charger and the nose of a robot that docks, metres.
const NOSE_GAP_M: f64 = 0.15;
/// Room round a robot that turns in front of a charger, metres.
const TURN_ROOM_M: f64 = 0.05;
/// The last bit up to a charger is straight, so the contacts meet squarely, metres.
const SQUARE_M: f64 = 0.3;

pub const CHARGER_CONSTANTS: &[Constant] = &[
    CLEAR_FRONT_M,
    CLEAR_RIGHT_M,
    CLEAR_LEFT_M,
    FROM_DOOR_M,
    FROM_STORAGE_M,
    FROM_WET_M,
    BETWEEN_CHARGERS_M,
];

/// Robots that will share chargers.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChargeNeed {
    /// Robot ids, as in the proposal.
    pub serves: Vec<String>,
    /// Length and width of the biggest of them.
    pub robot_m: [f64; 2],
    pub chargers: u32,
    /// Lanes the robots drive in.
    pub lanes: Vec<Vec<P2>>,
    /// What the robots need of a lane, the comfortable width first. Empty when
    /// nobody knows it: then a way as wide as the robot has to do.
    #[cfg_attr(feature = "serde", serde(default))]
    pub passages: Vec<Passage>,
    /// Lanes of other robots, and half the width that has to stay free there.
    #[cfg_attr(feature = "serde", serde(default))]
    pub other_lanes: Vec<(Vec<P2>, f64)>,
}

/// Chargers for a fleet, and why there are not more of them.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChargerPlan {
    pub sites: Vec<ChargerSite>,
    /// Set when fewer fit than asked for: what is missing, in plain words.
    pub missing: Option<String>,
}

/// Floor a charger and a docked robot take up. The robot drives in nose first,
/// so it faces the wall.
pub fn parking_area(site: &ChargerSite, robot_m: [f64; 2]) -> Obb {
    from_wall(site, 0.0, OFF_WALL_M + robot_m[0] + 0.2, robot_m[1], 0.0)
}

/// Floor that must be free in front of the marker for docking. Seen by the
/// robot, there is more of it on the right.
pub fn clear_area(site: &ChargerSite, robot_m: [f64; 2]) -> Obb {
    let (right, left) = (CLEAR_RIGHT_M.value, CLEAR_LEFT_M.value);
    let deep = CLEAR_FRONT_M.value.max(robot_m[0] + 1.0);
    let extra = (robot_m[1] + 0.2 - left - right).max(0.0);
    from_wall(
        site,
        OFF_WALL_M,
        deep,
        left + right + extra,
        (right - left) / 2.0,
    )
}

/// Rectangle from the wall into the hall, `wide` across, moved `right` metres
/// to the right-hand side of a robot that faces the wall.
fn from_wall(site: &ChargerSite, start: f64, end: f64, wide: f64, right: f64) -> Obb {
    let (s, c) = site.yaw.sin_cos();
    let mid = (start + end) / 2.0;
    let [x, y] = site.position;
    Obb {
        center: [x - c * mid + s * right, y - s * mid - c * right],
        half: [(end - start) / 2.0, wide / 2.0],
        yaw: site.yaw,
    }
}

/// Where a robot stands before it turns in to a charger.
pub fn gate(site: &ChargerSite, robot_m: [f64; 2]) -> P2 {
    let (s, c) = site.yaw.sin_cos();
    let out = CLEAR_FRONT_M.value.max(robot_m[0] + 1.0) - robot_m[0] / 2.0;
    [site.position[0] - c * out, site.position[1] - s * out]
}

/// Middle of a robot that stands at a charger with its nose to the wall.
pub fn bay(site: &ChargerSite, robot_m: [f64; 2]) -> P2 {
    let (s, c) = site.yaw.sin_cos();
    let off = robot_m[0] / 2.0 + NOSE_GAP_M;
    [site.position[0] - c * off, site.position[1] - s * off]
}

/// Where a robot turns before it pulls in to a charger, and its way in from there.
/// Straight in front if there is room to turn, or else a little to the side, away
/// from a wall beside the charger. `None` when it has no room to turn anywhere
/// near, or would touch something on the way in.
pub fn way_in(map: &RouteMap, site: &ChargerSite, robot_m: [f64; 2]) -> Option<Vec<P2>> {
    let (s, c) = site.yaw.sin_cos();
    let bay = bay(site, robot_m);
    let front = gate(site, robot_m);
    let turning = robot_m[0].hypot(robot_m[1]) / 2.0 + TURN_ROOM_M;
    let square = [bay[0] - c * SQUARE_M, bay[1] - s * SQUARE_M];
    let heading = |a: P2, b: P2| (b[1] - a[1]).atan2(b[0] - a[0]);
    let fits = |way: &[P2]| {
        way.windows(2).all(|w| {
            let n = (dist(w[0], w[1]) / 0.1).ceil().max(1.0) as usize;
            (0..=n).all(|i| {
                map.is_free(&Obb {
                    center: lerp(w[0], w[1], i as f64 / n as f64),
                    half: robot_m.map(|m| m / 2.0),
                    yaw: heading(w[0], w[1]),
                })
            })
        })
    };
    for further in [0.0, 0.5, 1.0, 1.5] {
        for aside in [0.0, 0.2, -0.2, 0.4, -0.4, 0.6, -0.6] {
            let p = [
                front[0] - c * further - s * aside,
                front[1] - s * further + c * aside,
            ];
            let bend = crate::kinematics::wrap(site.yaw - heading(p, square)).abs();
            if bend >= SHARP_RAD || map.clearance_at(p) < turning {
                continue;
            }
            let way = if aside == 0.0 {
                vec![p, bay]
            } else {
                vec![p, square, bay]
            };
            if fits(&way) {
                return Some(way);
            }
        }
    }
    None
}

/// Best charger spots, up to `need.chargers` of them. Fewer when the rules leave
/// no more room.
pub fn place_chargers(
    layout: &ConfirmedLayout,
    map: &RouteMap,
    need: &ChargeNeed,
    first_id: usize,
    taken: &[ChargerSite],
) -> Vec<ChargerSite> {
    plan_chargers(layout, map, need, first_id, taken).sites
}

/// How robots get from their lanes to a charger.
struct Reach<'a> {
    map: &'a RouteMap,
    need: &'a ChargeNeed,
    passages: Vec<Passage>,
    /// Where the robots leave their stations.
    ends: Vec<P2>,
    /// Driving distance from the nearest of those, for each passage.
    far_m: Vec<Vec<f32>>,
}

impl<'a> Reach<'a> {
    fn new(map: &'a RouteMap, need: &'a ChargeNeed) -> Self {
        let lanes = need.lanes.iter();
        let ends: Vec<P2> = lanes.filter_map(|l| ends_of_lane(l)).flatten().collect();
        let passages = if need.passages.is_empty() {
            vec![Passage::new(need.robot_m[1] + 0.1, need.robot_m[1])]
        } else {
            need.passages.clone()
        };
        let far_m = passages.iter().map(|p| map.distances(&ends, p)).collect();
        Self {
            map,
            need,
            passages,
            ends,
            far_m,
        }
    }

    /// Metres to a point from where the robots already are. `None` when they
    /// cannot get there.
    fn distance(&self, to: P2) -> Option<f64> {
        let cell = self.map.index(to)?;
        let mut far = self.far_m.iter().map(|f| f64::from(f[cell]));
        far.find(|d| d.is_finite())
    }

    /// Whether the robots can really drive there from every one of their stops.
    fn leads_from_all_stops_to(&self, to: P2) -> bool {
        self.ends.iter().all(|end| {
            let mut widths = self.passages.iter();
            widths.any(|p| self.map.way(*end, to, p).is_some())
        })
    }

    /// Whether the robots would get to one of these spots if water did not matter.
    fn only_past_wet_machines(&self, spots: &[ChargerSite]) -> bool {
        let dry = Passage {
            avoid_wet: false,
            ..self.passages[self.passages.len() - 1]
        };
        self.passages.iter().any(|p| p.avoid_wet)
            && spots.iter().any(|site| {
                way_in(self.map, site, self.need.robot_m).is_some_and(|way| {
                    let mut ends = self.ends.iter();
                    ends.all(|end| self.map.way(*end, way[0], &dry).is_some())
                })
            })
    }

    /// Whether these robots can turn at a spot and get there from all their stops.
    fn can_use(&self, site: &ChargerSite) -> bool {
        way_in(self.map, site, self.need.robot_m)
            .is_some_and(|way| self.leads_from_all_stops_to(way[0]))
    }
}

/// Whether robots of another kind can charge at a spot that is already planned.
pub fn can_use(
    layout: &ConfirmedLayout,
    map: &RouteMap,
    need: &ChargeNeed,
    site: &ChargerSite,
) -> bool {
    follows_rules(site, layout, need) && Reach::new(map, need).can_use(site)
}

/// Best charger spots, up to `need.chargers` of them, and what is missing when
/// there are fewer. A spot counts only if the robot has room to turn in front of
/// it and a way there from all its stops, as wide as it needs with its load.
pub fn plan_chargers(
    layout: &ConfirmedLayout,
    map: &RouteMap,
    need: &ChargeNeed,
    first_id: usize,
    taken: &[ChargerSite],
) -> ChargerPlan {
    let l = layout.layout();
    // Facing each wall, in the order Rect::walls lists them.
    let facing = [-FRAC_PI_2, 0.0, FRAC_PI_2, PI];
    let reach = Reach::new(map, need);
    let (mut allowed, mut can_turn) = (false, false);
    let mut spots: Vec<ChargerSite> = Vec::new();
    // What stops a robot at one spot stops it right beside that spot as well.
    let mut shut: Vec<ChargerSite> = Vec::new();
    let far_from = |shut: &[ChargerSite], site: &ChargerSite| {
        let mut shut = shut.iter();
        shut.all(|s| dist(s.position, site.position) >= 0.5)
    };
    for ((name, [a, b]), yaw) in l.bounds.walls().into_iter().zip(facing) {
        if !l.wall_seen(name) {
            continue;
        }
        let n = (dist(a, b) / 0.1).floor() as usize;
        for i in 1..n {
            let mut site = ChargerSite {
                id: String::new(),
                position: lerp(a, b, i as f64 / n as f64),
                yaw,
                serves: need.serves.clone(),
                detour_m: 0.0,
                why: Vec::new(),
            };
            if !follows_rules(&site, layout, need) {
                continue;
            }
            allowed = true;
            let Some(way) = way_in(map, &site, need.robot_m) else {
                continue;
            };
            can_turn = true;
            // There and back from the nearest place where the robots already wait.
            let Some(far) = reach.distance(way[0]) else {
                if far_from(&shut, &site) {
                    shut.push(site);
                }
                continue;
            };
            site.detour_m = 2.0 * (far + dist(way[0], site.position));
            let side = name.trim_start_matches("wall:");
            site.why = reasons(&site, side, layout);
            spots.push(site);
        }
    }
    spots.sort_by(|x, y| x.detour_m.total_cmp(&y.detour_m));
    let mut can_get_there = false;
    let mut chosen: Vec<ChargerSite> = Vec::new();
    for mut site in spots {
        if chosen.len() >= need.chargers as usize {
            break;
        }
        let here = clear_area(&site, need.robot_m);
        let apart = taken.iter().chain(&chosen).all(|o| {
            dist(o.position, site.position)
                >= CLEAR_LEFT_M.value + CLEAR_RIGHT_M.value + BETWEEN_CHARGERS_M.value
                && !overlap(&here, &clear_area(o, need.robot_m))
        });
        // The way there is worked out last, because that takes longest.
        if !far_from(&shut, &site) || !apart && can_get_there {
            continue;
        }
        if !reach.can_use(&site) {
            shut.push(site);
            continue;
        }
        can_get_there = true;
        if apart {
            site.id = format!("charger_{}", first_id + chosen.len());
            chosen.push(site);
        }
    }
    let missing = (chosen.len() < need.chargers as usize).then(|| {
        let [long, wide] = need.robot_m;
        let clear = clear_area(&ChargerSite::default(), need.robot_m);
        let narrowest = reach.passages.iter().map(|p| p.width_m);
        if !allowed {
            format!(
                "No wall has {:.1} m by {:.1} m of free floor in front of it that is away from doors, stored goods, wet machines and the driving lanes",
                2.0 * clear.half[0] + OFF_WALL_M,
                2.0 * clear.half[1]
            )
        } else if !can_turn {
            format!(
                "It needs a free circle of {:.1} m to turn in front of a charger, and no free wall has that",
                long.hypot(wide) + 2.0 * TURN_ROOM_M
            )
        } else if !can_get_there && reach.only_past_wet_machines(&shut) {
            "It is not splash-proof, and its only way to a free wall leads past a wet machine"
                .to_string()
        } else if !can_get_there {
            format!(
                "It has no way from its stops to a free wall that is {:.2} m wide, with room to turn",
                narrowest.fold(f64::INFINITY, f64::min)
            )
        } else {
            "Other chargers take up the walls it can get to".to_string()
        }
    });
    ChargerPlan {
        sites: chosen,
        missing,
    }
}

/// The hard rules. Breaking one rules a spot out, however handy it is.
fn follows_rules(site: &ChargerSite, layout: &ConfirmedLayout, need: &ChargeNeed) -> bool {
    let l = layout.layout();
    let clear = clear_area(site, need.robot_m);
    let parked = parking_area(site, need.robot_m);
    let free = |o: &Obb| {
        let step = l.grid.cell_m / 2.0;
        let (nx, ny) = (
            (2.0 * o.half[0] / step).ceil() as i32,
            (2.0 * o.half[1] / step).ceil() as i32,
        );
        (0..=nx).all(|i| {
            (0..=ny).all(|j| {
                let u = -o.half[0] + 2.0 * o.half[0] * f64::from(i) / f64::from(nx.max(1));
                let v = -o.half[1] + 2.0 * o.half[1] * f64::from(j) / f64::from(ny.max(1));
                l.grid.at(o.at(u, v)) == Cell::Free
            })
        })
    };
    let away = l.stations.iter().all(|s| {
        let least = match s.kind {
            StationKind::Storage => FROM_STORAGE_M.value,
            StationKind::WetMachine => FROM_WET_M.value,
            _ => 0.0,
        };
        between(&parked, &s.footprint) >= least
    });
    let doors = l.doors.iter().all(|d| {
        let (line, strip) = door_areas(d, site_center(l.bounds.min, l.bounds.max));
        between(&parked, &line) >= FROM_DOOR_M.value && !overlap(&parked, &strip)
    });
    let half = need.robot_m[1] / 2.0 + 0.1;
    let own = need.lanes.iter().map(|lane| (lane, half));
    let others = need.other_lanes.iter().map(|(lane, half)| (lane, *half));
    let out_of_lane = own.chain(others).all(|(lane, half)| {
        lane.windows(2).all(|w| {
            let n = (dist(w[0], w[1]) / 0.1).ceil().max(1.0) as usize;
            (0..=n).all(|i| distance_to(&parked, lerp(w[0], w[1], i as f64 / n as f64)) >= half)
        })
    });
    away && doors && out_of_lane && free(&clear)
}

fn site_center(min: P2, max: P2) -> P2 {
    lerp(min, max, 0.5)
}

/// The door opening itself, and the strip in front of it.
fn door_areas(d: &Door, inside: P2) -> (Obb, Obb) {
    let mid = lerp(d.a, d.b, 0.5);
    let along = (d.b[1] - d.a[1]).atan2(d.b[0] - d.a[0]);
    let half = dist(d.a, d.b) / 2.0;
    let line = Obb {
        center: mid,
        half: [half, 0.0],
        yaw: along,
    };
    let [_, across] = line.axes();
    let sign = ((inside[0] - mid[0]) * across[0] + (inside[1] - mid[1]) * across[1]).signum() / 2.0;
    let strip = Obb {
        center: [
            mid[0] + across[0] * DOOR_STRIP_M * sign,
            mid[1] + across[1] * DOOR_STRIP_M * sign,
        ],
        half: [half, DOOR_STRIP_M / 2.0],
        yaw: along,
    };
    (line, strip)
}

fn reasons(site: &ChargerSite, wall: &str, layout: &ConfirmedLayout) -> Vec<String> {
    let l = layout.layout();
    let mut out = vec![
        format!(
            "It stands against the {wall} wall with {} m of free floor in front, so a robot can dock.",
            CLEAR_FRONT_M.value
        ),
        format!(
            "It is {:.0} m of extra driving per charge, there and back from where the robots wait anyway.",
            site.detour_m
        ),
        "It is out of the driving lane and clear of doors and exits.".to_string(),
    ];
    let nearest = |kind: StationKind| {
        l.stations
            .iter()
            .filter(|s| s.kind == kind)
            .map(|s| (distance_to(&s.footprint, site.position), &s.label))
            .min_by(|a, b| a.0.total_cmp(&b.0))
    };
    if let Some((d, label)) = nearest(StationKind::Storage) {
        out.push(format!(
            "The nearest stored goods, {label}, are {d:.1} m away. Batteries can burn, so {} m is the least.",
            FROM_STORAGE_M.value
        ));
    }
    if let Some((d, label)) = nearest(StationKind::WetMachine) {
        out.push(format!(
            "The nearest wet machine, {label}, is {d:.1} m away. The least is {} m.",
            FROM_WET_M.value
        ));
    }
    out
}

/// Shortest distance between two rectangles. 0 when they overlap.
pub(crate) fn between(a: &Obb, b: &Obb) -> f64 {
    if overlap(a, b) {
        return 0.0;
    }
    // Between two shapes with straight sides, one end is always a corner.
    let corner = |from: &Obb, to: &Obb| {
        from.corners()
            .iter()
            .map(|p| distance_to(to, *p))
            .fold(f64::INFINITY, f64::min)
    };
    corner(a, b).min(corner(b, a))
}

/// Whether two rectangles share any floor (separating axis test).
fn overlap(a: &Obb, b: &Obb) -> bool {
    let apart_on = |axis: P2| {
        let span = |o: &Obb| {
            o.corners()
                .iter()
                .map(|c| c[0] * axis[0] + c[1] * axis[1])
                .fold((f64::INFINITY, f64::NEG_INFINITY), |m, v| {
                    (m.0.min(v), m.1.max(v))
                })
        };
        let (p, q) = (span(a), span(b));
        p.1 <= q.0 || q.1 <= p.0
    };
    !a.axes().into_iter().chain(b.axes()).any(apart_on)
}
