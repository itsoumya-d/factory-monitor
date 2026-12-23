//! Checks the made-to-measure robots by a second route: every figure is worked
//! out again from the finished parts list, not from the code that sized them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use robot_planner::column_arm::{ArmTask, column_arm};
use robot_planner::concept::ConceptError;
use robot_planner::kinematics::{
    JointMove, ToolPose, arm_cycle, cycle_time_s, fk, ik, link_poses, moving_joints, to_base,
    to_world,
};
use robot_planner::lift_cart::{CartTask, lift_cart, top_speed_m_s};
use robot_planner::types::{Load, RobotConcept};
use robot_planner::urdf::to_urdf;

const G: f64 = 9.81;
const CASE: Load = Load {
    mass_kg: 12.3,
    size_m: [0.34, 0.255, 0.30],
};

fn close(what: &str, got: f64, want: f64, share: f64) {
    assert!(
        (got - want).abs() <= share * want.abs(),
        "{what}: got {got}, want {want}"
    );
}

/// Five layers of cases on a pallet to the front left, pick point to the right.
fn task() -> ArmTask {
    let mut places = Vec::new();
    for layer in 1..=5 {
        for (x, y) in [(0.95, 0.6), (1.75, 0.6), (0.95, 1.2), (1.75, 1.2)] {
            places.push(ToolPose {
                xyz: [x, y, 0.16 + 0.3 * f64::from(layer)],
                yaw: 0.0,
            });
        }
    }
    ArmTask {
        job_id: "stack".to_string(),
        item: CASE,
        pick: ToolPose {
            xyz: [1.3, -0.6, 1.2],
            yaw: 0.0,
        },
        places,
        corners: vec![[0.75, 0.4], [1.95, 0.4], [0.75, 1.4], [1.95, 1.4]],
        elbow_left: true,
        items_per_h: 240.0,
        shift_h: 8.0,
        ceiling_m: 5.0,
        base: None,
    }
}

/// Centre of mass of link `i` in the base frame.
fn com(c: &RobotConcept, poses: &[ToolPose], i: usize) -> [f64; 3] {
    to_world(
        [poses[i].xyz[0], poses[i].xyz[1], poses[i].yaw],
        ToolPose {
            xyz: c.links[i].com,
            yaw: 0.0,
        },
    )
    .xyz
}

#[test]
fn tool_goes_exactly_where_it_is_sent_all_over_the_pallet() {
    let c = column_arm(&task()).unwrap();
    let mut points = 0;
    for ix in 0..=12 {
        for iy in 0..=10 {
            for layer in 1..=5 {
                for yaw in [0.0, 1.2, -2.0] {
                    let xyz = [
                        0.75 + 0.1 * f64::from(ix),
                        0.4 + 0.1 * f64::from(iy),
                        0.16 + 0.3 * f64::from(layer),
                    ];
                    let q = ik(&c, xyz, yaw).unwrap_or_else(|| panic!("cannot reach {xyz:?}"));
                    let back = fk(&c, &q).unwrap();
                    for k in 0..3 {
                        assert!((back.xyz[k] - xyz[k]).abs() < 1e-9, "{back:?} {xyz:?}");
                    }
                    assert!((back.yaw - yaw).abs() < 1e-9);
                    points += 1;
                }
            }
        }
    }
    assert_eq!(points, 13 * 11 * 5 * 3);
    // Outside its limits it says so instead of guessing.
    assert!(ik(&c, [3.0, 0.0, 1.0], 0.0).is_none());
    assert!(ik(&c, [1.0, 0.5, 3.0], 0.0).is_none());
}

#[test]
fn shoulder_moment_matches_the_weights_of_the_finished_links() {
    let c = column_arm(&task()).unwrap();
    // Straight out: joint values of zero.
    let poses = link_poses(&c, &[0.0; 4]).unwrap();
    let shoulder = poses[2].xyz[0];
    let mut moment = 0.0;
    for i in 2..c.links.len() {
        moment += c.links[i].mass_kg * G * (com(&c, &poses, i)[0] - shoulder);
    }
    moment += CASE.mass_kg * G * (poses.last().unwrap().xyz[0] - shoulder);
    close(
        "static moment at the shoulder",
        c.effort.peak_joint_torque_nm.unwrap(),
        moment,
        1e-6,
    );
    // The case and gripper alone make up a good part of it.
    let reach = poses.last().unwrap().xyz[0] - shoulder;
    let tip = (CASE.mass_kg + c.links[4].mass_kg) * G * reach;
    assert!(moment > 1.3 * tip && moment < 4.0 * tip, "{moment} {tip}");
}

#[test]
fn motor_torques_match_the_inertia_of_the_finished_links() {
    let c = column_arm(&task()).unwrap();
    let joints = moving_joints(&c);
    let accel: Vec<f64> = joints.iter().map(|j| j.accel).collect();
    // Speeds of all links for unit speeds of shoulder, elbow and wrist, by
    // small steps of the forward kinematics.
    let still = [0.0; 4];
    let poses = link_poses(&c, &still).unwrap();
    let h = 1e-6;
    let speeds: Vec<Vec<[f64; 3]>> = (1..4)
        .map(|j| {
            let mut q = still;
            q[j] = h;
            let moved = link_poses(&c, &q).unwrap();
            let mut rows: Vec<[f64; 3]> = (0..c.links.len())
                .map(|i| {
                    let (a, b) = (com(&c, &poses, i), com(&c, &moved, i));
                    let turn = (moved[i].yaw - poses[i].yaw) / h;
                    [(b[0] - a[0]) / h, (b[1] - a[1]) / h, turn]
                })
                .collect();
            rows.push(*rows.last().unwrap());
            rows
        })
        .collect();
    let mut bodies: Vec<(f64, f64)> = c.links.iter().map(|l| (l.mass_kg, l.inertia[2])).collect();
    let [l, w, _] = CASE.size_m;
    bodies.push((CASE.mass_kg, CASE.mass_kg * (l * l + w * w) / 12.0));
    let mass = |i: usize, j: usize| -> f64 {
        bodies
            .iter()
            .enumerate()
            .map(|(k, (m, inertia))| {
                let (a, b) = (speeds[i][k], speeds[j][k]);
                m * (a[0] * b[0] + a[1] * b[1]) + inertia * a[2] * b[2]
            })
            .sum()
    };
    let lean = 1f64.to_radians().sin();
    let holds = [
        c.effort.peak_joint_torque_nm.unwrap(),
        (3..5)
            .map(|i| c.links[i].mass_kg * (com(&c, &poses, i)[0] - poses[3].xyz[0]))
            .sum::<f64>()
            * G
            + CASE.mass_kg * G * (poses[5].xyz[0] - poses[3].xyz[0]),
        0.0,
    ];
    for i in 0..3 {
        let need: f64 = (0..3).map(|j| mass(i, j) * accel[j + 1]).sum::<f64>() + lean * holds[i];
        close(&joints[i + 1].name, joints[i + 1].effort, 1.5 * need, 0.02);
    }
    // The lift raises everything but the base, and the case.
    let raised: f64 = c.links[1..].iter().map(|l| l.mass_kg).sum::<f64>() + CASE.mass_kg;
    close(
        "lift force",
        joints[0].effort,
        1.5 * raised * (G + accel[0]),
        1e-6,
    );
    for j in &joints {
        assert!(j.motor_w >= j.effort * j.velocity, "{} is too weak", j.name);
    }
    let parts: f64 = c.links.iter().map(|l| l.mass_kg).sum();
    close("total mass", c.total_mass_kg, parts, 1e-9);
}

#[test]
fn energy_is_more_than_the_lifting_work_and_not_absurdly_more() {
    let t = task();
    let c = column_arm(&t).unwrap();
    let idle_w = 150.0 + 55.0;
    let moving_w = c.effort.average_power_w - idle_w;
    // Work that no design can avoid: raising the case itself to carry height.
    let rise: f64 = t
        .places
        .iter()
        .map(|p| 1.2f64.max(p.xyz[2] + 0.30) + 0.05 - 1.2)
        .sum::<f64>()
        / t.places.len() as f64;
    let least_w = CASE.mass_kg * G * rise * t.items_per_h / 3600.0;
    assert!(moving_w > least_w / 0.75, "{moving_w} {least_w}");
    // The arm itself weighs several times the case and is raised twice.
    let moved_kg: f64 = c.links[1..].iter().map(|l| l.mass_kg).sum::<f64>() + CASE.mass_kg;
    let most_w = 4.0 * moved_kg * G * 1.6 / 0.75 * t.items_per_h / 3600.0;
    assert!(moving_w < most_w, "{moving_w} {most_w}");
    close(
        "energy per shift",
        c.effort.energy_per_shift_wh,
        c.effort.average_power_w * 8.0,
        1e-9,
    );
    assert!(c.effort.peak_power_w > c.effort.average_power_w);
}

#[test]
fn tipping_factor_matches_a_count_from_the_parts() {
    let c = column_arm(&task()).unwrap();
    let joints = moving_joints(&c);
    let poses = link_poses(&c, &[joints[0].upper, 0.0, 0.0, 0.0]).unwrap();
    // The plate is the first shape of the base.
    let robot_planner::types::Shape::Box { size } = c.links[0].visuals[0].shape else {
        panic!("the plate is a box")
    };
    let edge = size[0] / 2.0;
    let mut push = CASE.mass_kg * G * (poses[5].xyz[0] - edge);
    for i in 1..5 {
        push += c.links[i].mass_kg * G * (com(&c, &poses, i)[0] - edge);
    }
    // The arm stops hard at the top. The tip decelerates with α·3L.
    let l = joints[2].origin[0];
    let tip_accel = joints[1].accel * 3.0 * l;
    let swinging: f64 = c.links[2..].iter().map(|l| l.mass_kg).sum::<f64>() + CASE.mass_kg;
    push += swinging * tip_accel * poses[1].xyz[2];
    let hold = c.links[0].mass_kg * G * edge + 2.0 * 5000.0 * (size[0] - 0.10);
    close("tipping factor", c.tip_over_factor, hold / push, 0.05);
    assert!(c.tip_over_factor >= 1.5);
    assert!(c.reasons.iter().any(|r| r.contains("bolted to the floor")));
}

#[test]
fn moves_stay_inside_the_speed_and_acceleration_limits() {
    let t = task();
    let c = column_arm(&t).unwrap();
    let steps = arm_cycle(&c, t.pick, t.places[18], 0.30).unwrap();
    assert_eq!(steps.len(), 6);
    let limits: Vec<(f64, f64)> = moving_joints(&c)
        .iter()
        .map(|j| (j.velocity, j.accel))
        .collect();
    let dt = 1e-3;
    for s in &steps {
        let m: &JointMove = &s.joints;
        assert_eq!(m.at(0.0), m.from);
        assert_eq!(m.at(m.seconds), m.to);
        let mut t = dt;
        while t < m.seconds - dt {
            let (a, b, c) = (m.at(t - dt), m.at(t), m.at(t + dt));
            for (i, (v, acc)) in limits.iter().enumerate() {
                assert!(((c[i] - a[i]) / (2.0 * dt)).abs() <= v * 1.001);
                assert!(((c[i] - 2.0 * b[i] + a[i]) / (dt * dt)).abs() <= acc * 1.01);
            }
            t += dt;
        }
    }
    // The carried case passes 5 cm above the layer it goes on.
    let over = fk(&c, &steps[1].joints.to).unwrap();
    assert!((over.xyz[2] - 0.30 - (t.places[18].xyz[2] + 0.05)).abs() < 1e-9);
    let sum: f64 = steps.iter().map(|s| s.joints.seconds + s.pause_s).sum();
    let cycle = cycle_time_s(&c, t.pick, t.places[18], 0.30).unwrap();
    assert!((sum - cycle).abs() < 1e-12);
}

#[test]
fn an_arm_that_cannot_work_is_refused_with_the_figures() {
    let low_roof = ArmTask {
        ceiling_m: 2.2,
        ..task()
    };
    match column_arm(&low_roof) {
        Err(ConceptError::TooTall { need_m, have_m }) => {
            assert!(need_m > 2.3 && need_m < 3.0, "{need_m}");
            assert_eq!(have_m, 2.2);
        }
        other => panic!("{other:?}"),
    }
    let rushed = ArmTask {
        items_per_h: 900.0,
        ..task()
    };
    match column_arm(&rushed) {
        // 900 an hour is 4 s each, and 80 % of that is 3.2 s.
        Err(ConceptError::TooSlow { need_s, best_s }) => {
            assert!((need_s - 3.2).abs() < 1e-9 && best_s > need_s);
        }
        other => panic!("{other:?}"),
    }
    let mut wide = task();
    wide.corners.push([3.0, 1.0]);
    assert!(matches!(
        column_arm(&wide),
        Err(ConceptError::TooFar { .. })
    ));
    let mut anvil = task();
    anvil.item.mass_kg = 900.0;
    match column_arm(&anvil) {
        Err(ConceptError::TooHeavy { droop_mm, .. }) => assert!(droop_mm > 2.0),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_heavier_item_or_a_longer_reach_makes_a_stronger_arm() {
    let full = column_arm(&task()).unwrap();
    let mut short = task();
    short.corners.clear();
    let near = column_arm(&short).unwrap();
    assert!(near.reach_m < full.reach_m);
    assert!(near.total_mass_kg <= full.total_mass_kg);
    short.item.mass_kg = 20.7;
    let jar = column_arm(&short).unwrap();
    assert!(jar.total_mass_kg > near.total_mass_kg);
    assert!(jar.effort.peak_joint_torque_nm > near.effort.peak_joint_torque_nm);
}

#[test]
fn frames_change_back_and_forth() {
    let base = [3.0, -2.0, 2.5];
    let p = ToolPose {
        xyz: [4.0, 1.0, 0.7],
        yaw: -3.0,
    };
    let back = to_world(base, to_base(base, p));
    for k in 0..3 {
        assert!((back.xyz[k] - p.xyz[k]).abs() < 1e-12);
    }
    assert!((back.yaw - p.yaw).abs() < 1e-12);
    // One metre in front of a robot that faces +y is one metre further in y.
    let front = to_world(
        [1.0, 1.0, std::f64::consts::FRAC_PI_2],
        ToolPose {
            xyz: [1.0, 0.0, 0.0],
            yaw: 0.0,
        },
    );
    assert!((front.xyz[0] - 1.0).abs() < 1e-12 && (front.xyz[1] - 2.0).abs() < 1e-12);
}

fn cart(narrowest_m: f64, people: bool, load: Load) -> CartTask {
    CartTask {
        job_id: "carry".to_string(),
        load,
        narrowest_m,
        narrowest_label: "the gap between A and B".to_string(),
        people_share_aisles: people,
        slope_pct: 1.0,
        one_way_m: 25.0,
        trips_per_h: 5.0,
        shift_h: 8.0,
        battery_h: None,
        work_heights_m: None,
    }
}

const PALLET: Load = Load {
    mass_kg: 763.0,
    size_m: [1.2, 1.0, 1.66],
};
const TOTE: Load = Load {
    mass_kg: 15.0,
    size_m: [0.6, 0.4, 0.3],
};

#[test]
fn a_cart_is_always_narrower_than_its_gap() {
    for people in [true, false] {
        for load in [PALLET, TOTE] {
            for step in 0..30 {
                let gap = 0.7 + 0.1 * f64::from(step);
                if let Ok(c) = lift_cart(&cart(gap, people, load)) {
                    // The load may be wider than the cart that carries it.
                    let width = c.envelope_m[1].max(load.size_m[1]);
                    assert!(width + 2.0 * 0.16 <= gap + 1e-9, "{width} in {gap}");
                    // Without 0.5 m on each side it must call for a slow zone.
                    let tight = people && width + 1.0 > gap + 1e-9;
                    assert_eq!(tight, c.reasons[0].contains("Paint the floor"), "{gap}");
                }
            }
        }
    }
    match lift_cart(&cart(1.25, true, PALLET)) {
        Err(ConceptError::NoRoom { need_m, have_m, .. }) => {
            assert!((need_m - 1.32).abs() < 1e-9 && have_m == 1.25);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn cart_forces_and_battery_match_a_hand_calculation() {
    let c = lift_cart(&cart(2.5, true, PALLET)).unwrap();
    let kg = c.total_mass_kg + 763.0;
    // Rolling, 1 % slope and 0.3 m/s² together.
    let force = kg * (0.02 * G + 0.01 * G + 0.3);
    close("push", c.effort.traction_force_n.unwrap(), force, 1e-3);
    let wheel = c.joints.iter().find(|j| j.name.contains("wheel")).unwrap();
    close("wheel torque", wheel.effort, 1.5 * force * 0.1 / 2.0, 1e-3);
    assert!((top_speed_m_s(&c).unwrap() - 1.2).abs() < 1e-9);
    let shift_wh = c.effort.average_power_w * 8.0;
    let usable = c.battery_wh.unwrap() * 0.8 * 0.8;
    assert!(usable >= shift_wh && usable < shift_wh + 100.0);
    // Between a third and a half of the payload, like carts one can buy.
    assert!((0.2..0.6).contains(&(c.total_mass_kg / 763.0)));
    let parts: f64 = c.links.iter().map(|l| l.mass_kg).sum();
    close("total mass", c.total_mass_kg, parts, 1e-9);
}

#[test]
fn a_cart_that_would_tip_or_slip_is_refused() {
    let tower = Load {
        mass_kg: 250.0,
        size_m: [0.45, 0.45, 2.8],
    };
    match lift_cart(&cart(2.5, true, tower)) {
        Err(ConceptError::Unstable { need, have, .. }) => assert!(have < need),
        other => panic!("{other:?}"),
    }
    let steep = CartTask {
        slope_pct: 25.0,
        ..cart(2.5, true, TOTE)
    };
    assert!(matches!(
        lift_cart(&steep),
        Err(ConceptError::Unstable { .. })
    ));
}

/// Walks through XML and returns (element name, attributes) for every element.
/// Panics when a tag is not closed or a quote is missing.
fn elements(xml: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut open: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for piece in xml.split('<').skip(1) {
        let (tag, _) = piece.split_once('>').expect("a tag that never ends");
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            assert_eq!(open.pop().as_deref(), Some(name));
            continue;
        }
        let (tag, single) = tag.strip_suffix('/').map_or((tag, false), |t| (t, true));
        let (name, rest) = tag.split_once(' ').unwrap_or((tag, ""));
        let quoted: Vec<&str> = rest.split('"').collect();
        assert_eq!(quoted.len() % 2, 1, "odd quotes in {tag}");
        let attributes = quoted
            .chunks_exact(2)
            .map(|p| {
                (
                    p[0].trim().trim_end_matches('=').to_string(),
                    p[1].to_string(),
                )
            })
            .collect();
        out.push((name.to_string(), attributes));
        if !single {
            open.push(name.to_string());
        }
    }
    assert!(open.is_empty(), "not closed: {open:?}");
    out
}

#[test]
fn urdf_is_well_formed_and_forms_one_tree() {
    let arm = column_arm(&task()).unwrap();
    let mut cart = lift_cart(&cart(2.5, true, PALLET)).unwrap();
    cart.id = "a<b> & \"c\"".to_string();
    for c in [arm, cart] {
        let xml = to_urdf(&c);
        let all = elements(&xml);
        let attribute = |e: &(String, Vec<(String, String)>), key: &str| {
            e.1.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
        };
        let names = |element: &str, key: &str| -> Vec<String> {
            all.iter()
                .filter(|e| e.0 == element)
                .filter_map(|e| attribute(e, key))
                .collect()
        };
        let links = names("link", "name");
        assert_eq!(links.len(), c.links.len());
        let children = names("child", "link");
        for parent in names("parent", "link").iter().chain(&children) {
            assert!(links.contains(parent));
        }
        // Every link but one is the child of exactly one joint.
        let roots: Vec<_> = links.iter().filter(|l| !children.contains(l)).collect();
        assert_eq!(roots.len(), 1);
        assert_eq!(children.len(), links.len() - 1);
        let mass: f64 = names("mass", "value")
            .iter()
            .map(|m| m.parse::<f64>().unwrap())
            .sum();
        assert!((mass - c.total_mass_kg).abs() < 0.01);
        let limits = all.iter().filter(|e| e.0 == "limit").count();
        assert_eq!(limits, moving_joints(&c).len());
        for (name, attributes) in &all {
            for (key, value) in attributes {
                if key != "name" && key != "link" && key != "type" && name != "?xml" {
                    for number in value.split(' ') {
                        assert!(number.parse::<f64>().unwrap().is_finite(), "{name} {key}");
                    }
                }
            }
        }
        let wheels = xml.matches("type=\"continuous\"").count();
        assert_eq!(wheels, if c.mobile { 2 } else { 0 });
    }
}
