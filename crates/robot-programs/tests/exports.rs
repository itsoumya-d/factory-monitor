//! The exported files, read back by small readers written only for these tests.
//! None of the files has been loaded into a robot or its maker's simulator.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeSet;
use std::f64::consts::PI;

use common::*;
use robot_planner::types::JobKind;
use robot_programs::World;
use robot_programs::author::{Prefer, template_plans};
use robot_programs::emit::{
    CUSTOM_NODES, DRAFT, EmitError, STANDARD_NODES, URSCRIPT_CALLS, nav2_tree, urscript,
    vda5050_order,
};
use robot_programs::types::{Plan, Step};
use serde_json::Value;

/// Every plain program for a mobile robot, on every site.
fn mobile_plans() -> Vec<(&'static Site, Plan)> {
    let mut out = Vec::new();
    for site in [&*WORKSHOP, &*BOTTLING, &*LARGE] {
        let world = site.world();
        for prefer in [Prefer::Bought, Prefer::MadeToMeasure] {
            for p in template_plans(&world, prefer) {
                if matches!(site.job(&p.job_id).kind, JobKind::Move { .. }) {
                    out.push((site, p));
                }
            }
        }
    }
    assert!(out.len() >= 20);
    out
}

fn has(v: &Value, fields: &[&str]) {
    for f in fields {
        assert!(v.get(f).is_some(), "{f} is missing in {v}");
    }
}

fn check_actions(v: &Value, names: &mut Vec<String>) {
    for a in v["actions"].as_array().unwrap() {
        has(a, &["actionId", "actionType", "blockingType"]);
        assert!(["NONE", "SOFT", "SINGLE", "HARD"].contains(&a["blockingType"].as_str().unwrap()));
        for p in a["actionParameters"].as_array().unwrap() {
            has(p, &["key", "value"]);
        }
        names.push(a["actionType"].as_str().unwrap().to_string());
    }
}

/// The required fields of the order schema, version 3, and the rule that nodes and
/// edges share one count, which the schema cannot check.
#[test]
fn orders_have_the_shape_of_vda_5050_version_3() {
    for (site, plan) in mobile_plans() {
        let world = site.world();
        let text = vda5050_order(&plan, &world).unwrap();
        let o: Value = serde_json::from_str(&text).unwrap();
        has(
            &o,
            &[
                "headerId",
                "timestamp",
                "version",
                "manufacturer",
                "serialNumber",
                "orderId",
                "orderUpdateId",
                "nodes",
                "edges",
            ],
        );
        assert_eq!(o["version"], "3.0.1");
        assert!(
            o["orderId"]
                .as_str()
                .unwrap()
                .starts_with("simulated-draft-")
        );
        // Names from version 2 that version 3 has dropped.
        for old in ["startNodeId", "endNodeId", "maxSpeed", "nodeDescription"] {
            assert!(!text.contains(old), "{old}");
        }
        let (nodes, edges) = (
            o["nodes"].as_array().unwrap(),
            o["edges"].as_array().unwrap(),
        );
        let note = nodes[0]["nodeDescriptor"].as_str().unwrap();
        // The standard has no time limit for a wait, so the note gives it.
        let limit = plan.steps.iter().find_map(|s| match s {
            Step::WaitFor { timeout_s, .. } => Some(format!("{timeout_s:.0} s")),
            _ => None,
        });
        assert!(note.starts_with(DRAFT) && note.contains(&limit.unwrap()));
        assert!(note.contains("starts again from step 0"), "{note}");
        assert_eq!(edges.len() + 1, nodes.len());

        let mut all: Vec<&Value> = nodes.iter().chain(edges).collect();
        all.sort_by_key(|v| v["sequenceId"].as_u64().unwrap());
        for (i, v) in all.iter().enumerate() {
            assert_eq!(v["sequenceId"], i, "no gaps and nothing twice");
            assert_eq!(
                v.get("nodeId").is_some(),
                i % 2 == 0,
                "nodes and edges in turn"
            );
        }

        let mut did = Vec::new();
        let unit = world
            .mobile(site.job(&plan.job_id), &plan.robot_id)
            .unwrap();
        for (i, n) in nodes.iter().enumerate() {
            has(n, &["nodeId", "sequenceId", "released", "actions"]);
            // A person has to release everything after the start.
            assert_eq!(n["released"], i == 0);
            let at = &n["nodePosition"];
            has(at, &["x", "y", "mapId"]);
            if let Some(t) = at.get("theta") {
                assert!(t.as_f64().unwrap().abs() <= PI);
            }
            check_actions(n, &mut did);
        }
        for e in edges {
            has(e, &["edgeId", "sequenceId", "released", "actions"]);
            assert_eq!(e["released"], false);
            let v = e["maximumSpeed"].as_f64().unwrap();
            assert!(v > 0.0 && v <= unit.top_speed_m_s + 1e-9);
            check_actions(e, &mut did);
        }
        assert_eq!(did, ["waitForTrigger", "pick", "drop"]);

        // Picks up at the right station and brings it to the right one.
        let JobKind::Move { from, to, .. } = &site.job(&plan.job_id).kind else {
            panic!()
        };
        let station = |kind: &str| {
            let has_it = |n: &&Value| n["actions"][0]["actionType"] == kind;
            let n = nodes.iter().find(has_it).unwrap();
            n["actions"][0]["actionParameters"][0]["value"].clone()
        };
        assert_eq!(
            (station("pick"), station("drop")),
            (from.as_str().into(), to.as_str().into())
        );

        // Between the stations it keeps to floor that is wide enough.
        let point = |n: &Value| {
            let at = &n["nodePosition"];
            [at["x"].as_f64().unwrap(), at["y"].as_f64().unwrap()]
        };
        for w in nodes.windows(2) {
            if w.iter()
                .any(|n| n["nodeId"].as_str().unwrap().ends_with("-dock"))
            {
                continue;
            }
            let (a, b) = (point(&w[0]), point(&w[1]));
            for i in 0..=100 {
                let t = f64::from(i) / 100.0;
                let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                assert!(
                    world.map.clearance_at(p) >= unit.lane.body_m / 2.0,
                    "{} at {p:?}",
                    plan.id
                );
            }
        }
    }
}

#[test]
fn narrow_places_and_wishes_lower_the_speed_in_the_order() {
    let mut plan = bought(&BOTTLING, "dispatch");
    let speeds = |p: &Plan| -> Vec<f64> {
        let o: Value = serde_json::from_str(&vda5050_order(p, &BOTTLING.world()).unwrap()).unwrap();
        let edges = o["edges"].as_array().unwrap();
        edges
            .iter()
            .map(|e| e["maximumSpeed"].as_f64().unwrap())
            .collect()
    };
    let before = speeds(&plan);
    assert!(before.contains(&1.2) && before.contains(&0.3), "{before:?}");
    for s in &mut plan.steps {
        if let Step::GoTo { max_speed_m_s, .. } = s {
            *max_speed_m_s = Some(0.5);
        }
    }
    assert!(speeds(&plan).iter().all(|v| *v <= 0.5));
}

#[test]
fn every_wish_for_a_lower_speed_is_in_the_tree() {
    let world = BOTTLING.world();
    let mut plan = bought(&BOTTLING, "preforms");
    // Slower on the way with the load only.
    let Step::GoTo { max_speed_m_s, .. } = &mut plan.steps[3] else {
        panic!()
    };
    *max_speed_m_s = Some(0.6);
    let (found, comments) = read_xml(&nav2_tree(&plan, &world).unwrap()).unwrap();
    // The limit that holds when each drive begins.
    let mut limit = None;
    let mut drives = Vec::new();
    for e in &found {
        match e.0.as_str() {
            "LimitSpeed" => limit = value(e, "max_speed_m_s").map(|v| v.parse::<f64>().unwrap()),
            "NavigateToPose" => drives.push(limit.unwrap()),
            _ => {}
        }
    }
    assert_eq!(drives, [1.2, 0.6]);
    assert!(comments[0].contains("LimitSpeed must hold until the next LimitSpeed"));
    assert!(comments[0].contains("starts again from the top"));
}

// ---- Behaviour trees ----

/// Element names and attributes of an XML text, or what is wrong with it.
type Element = (String, Vec<(String, String)>);

fn read_xml(text: &str) -> Result<(Vec<Element>, Vec<String>), String> {
    let (mut found, mut comments, mut open) = (Vec::new(), Vec::new(), Vec::<String>::new());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        let between = &rest[..at];
        if !between.trim().is_empty() {
            return Err(format!("loose text {between:?}"));
        }
        rest = &rest[at..];
        if let Some(c) = rest.strip_prefix("<!--") {
            let end = c.find("--").ok_or("comment without an end")?;
            if !c[end..].starts_with("-->") {
                return Err("two dashes in a comment".to_string());
            }
            comments.push(c[..end].to_string());
            rest = &c[end + 3..];
            continue;
        }
        let end = rest.find('>').ok_or("tag without an end")?;
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if let Some(name) = tag.strip_prefix('/') {
            if open.pop().as_deref() != Some(name) {
                return Err(format!("{name} closes something else"));
            }
            continue;
        }
        let closed = tag.ends_with('/');
        let tag = tag.trim_end_matches('/').trim();
        let (name, mut left) = tag.split_once(' ').unwrap_or((tag, ""));
        let mut attributes = Vec::new();
        while !left.trim().is_empty() {
            let (key, more) = left
                .trim()
                .split_once("=\"")
                .ok_or("attribute without a value")?;
            let (value, more) = more.split_once('"').ok_or("value without an end")?;
            if value.contains('<') || key.contains(' ') {
                return Err(format!("bad attribute {key}"));
            }
            attributes.push((key.to_string(), value.to_string()));
            left = more;
        }
        if open.is_empty() && !found.is_empty() {
            return Err("two roots".to_string());
        }
        found.push((name.to_string(), attributes));
        if !closed {
            open.push(name.to_string());
        }
    }
    if !open.is_empty() || !rest.trim().is_empty() {
        return Err(format!("left open: {open:?}"));
    }
    Ok((found, comments))
}

fn value<'a>(e: &'a Element, key: &str) -> Option<&'a str> {
    e.1.iter().find(|a| a.0 == key).map(|a| a.1.as_str())
}

#[test]
fn the_xml_reader_of_these_tests_finds_mistakes() {
    for bad in [
        "<a><b></a></b>",
        "<a>",
        "<a/><b/>",
        "<a x=1/>",
        "<!-- a -- b --><a/>",
        "<a>x</a>",
    ] {
        assert!(read_xml(bad).is_err(), "{bad}");
    }
    assert!(read_xml("<!-- a --><a x=\"1\"><b/></a>").is_ok());
}

#[test]
fn trees_are_well_formed_and_use_known_nodes_only() {
    for (site, plan) in mobile_plans() {
        let world = site.world();
        let text = nav2_tree(&plan, &world).unwrap();
        assert!(text.starts_with(&format!("<!-- {DRAFT}")));
        let (found, comments) = read_xml(&text).unwrap();
        let root = &found[0];
        assert_eq!(
            (root.0.as_str(), value(root, "BTCPP_format")),
            ("root", Some("4"))
        );
        assert_eq!(value(root, "main_tree_to_execute"), Some("Main"));
        assert_eq!(
            (found[1].0.as_str(), value(&found[1], "ID")),
            ("BehaviorTree", Some("Main"))
        );

        let split = found.iter().position(|e| e.0 == "TreeNodesModel").unwrap();
        let declared: BTreeSet<&str> = found[split..]
            .iter()
            .filter(|e| e.0 == "Action")
            .filter_map(|e| value(e, "ID"))
            .collect();
        assert_eq!(declared, CUSTOM_NODES.iter().copied().collect());
        for e in &found[2..split] {
            let name = e.0.as_str();
            assert!(
                STANDARD_NODES.contains(&name) || CUSTOM_NODES.contains(&name),
                "{name}"
            );
            if CUSTOM_NODES.contains(&name) {
                assert!(
                    comments[0].contains(name),
                    "{name} is not marked as our own"
                );
            }
            // A goal is a blackboard entry, and the comment says what to put there.
            if let Some(goal) = value(e, "goal") {
                let key = goal.trim_matches(['{', '}']);
                assert!(comments[0].contains(&format!("{key}: x ")), "{key}");
            }
        }
        let drives = found.iter().filter(|e| e.0 == "NavigateToPose").count();
        assert_eq!(drives, 2);
        let charges = found.iter().any(|e| e.0 == "DockRobot");
        assert_eq!(charges, plan.charge_below.is_some());
    }
}

// ---- URScript ----

/// Lines without comments.
fn code(text: &str) -> Vec<&str> {
    let lines = text
        .lines()
        .map(|l| l.split('#').next().unwrap().trim_end());
    lines.filter(|l| !l.is_empty()).collect()
}

/// Checks blocks, indentation and calls. Returns the names it defines.
fn well_formed(text: &str) -> Vec<String> {
    let mut depth = 0_usize;
    let mut own: Vec<String> = Vec::new();
    for l in code(text) {
        let word = l.trim_start();
        if word == "end" {
            depth = depth.checked_sub(1).expect("an end too many");
        }
        assert_eq!(l.len() - word.len(), 2 * depth, "indentation of {l:?}");
        if ["def ", "while ", "if "]
            .iter()
            .any(|k| word.starts_with(k))
        {
            assert!(word.ends_with(':'), "{l}");
            depth += 1;
        }
        if let Some(d) = word.strip_prefix("def ") {
            own.push(d.split('(').next().unwrap().to_string());
        }
        assert_eq!(l.matches('(').count(), l.matches(')').count(), "{l}");
        assert_eq!(l.matches('[').count(), l.matches(']').count(), "{l}");
    }
    assert_eq!(depth, 0, "a block is left open");
    for l in code(text) {
        for (i, _) in l.match_indices('(') {
            let name = l[..i]
                .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap();
            assert!(
                URSCRIPT_CALLS.contains(&name) || own.iter().any(|o| o == name),
                "{name} is not a documented call"
            );
        }
    }
    own
}

/// Numbers of every line that calls `name`, in order.
fn calls(text: &str, names: &[&str]) -> Vec<(String, Vec<f64>)> {
    let mut out = Vec::new();
    for l in code(text) {
        let Some((name, rest)) = l.trim().split_once('(') else {
            continue;
        };
        let numbers: Result<Vec<f64>, _> = rest
            .trim_end_matches(')')
            .split(',')
            .map(|n| n.trim().parse())
            .collect();
        if let (true, Ok(n)) = (names.contains(&name), numbers) {
            out.push((name.to_string(), n));
        }
    }
    out
}

/// Turns the vector (1, 0, 0) and (0, 0, 1) by an axis-angle vector (Rodrigues).
fn turned(r: [f64; 3]) -> [[f64; 3]; 2] {
    let angle = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt();
    let k = r.map(|v| v / angle);
    let (s, c) = angle.sin_cos();
    [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]].map(|v| {
        let dot = k[0] * v[0] + k[1] * v[1] + k[2] * v[2];
        let cross = [
            k[1] * v[2] - k[2] * v[1],
            k[2] * v[0] - k[0] * v[2],
            k[0] * v[1] - k[1] * v[0],
        ];
        [0, 1, 2].map(|i| v[i] * c + cross[i] * s + k[i] * dot * (1.0 - c))
    })
}

#[test]
fn stacking_scripts_put_every_item_on_the_pallet() {
    // At a speed that is safe near people the arm is too slow for the bottling
    // line, and the script says so.
    stacks(&BOTTLING, "stack_cases", 60, "Too slow for this job.");
    // Here the arm stands at an odd angle to the pallet.
    stacks(&WORKSHOP, "stack", 18, "Fast enough for this job.");
}

fn stacks(site: &Site, job: &str, items: usize, says: &str) {
    let plan = bought(site, job);
    let world = site.world();
    let text = urscript(&plan, &world).unwrap();
    assert!(text.starts_with(&format!("# {DRAFT}")));
    assert_eq!(well_formed(&text)[0], job);
    assert!(text.contains(says), "{}", &text[..900]);

    let base = world.assignment(job).unwrap().base.unwrap();
    let (s, c) = base[2].sin_cos();
    let on_map = |x: f64, y: f64| [base[0] + c * x - s * y, base[1] + s * x + c * y];
    let spot = site
        .layout
        .layout()
        .station("pallet_spot")
        .unwrap()
        .footprint;
    let JobKind::Palletise {
        item,
        stack_height_m,
        ..
    } = &site.job(job).kind
    else {
        panic!()
    };
    let put = calls(&text, &["put_item"]);
    assert_eq!(put.len(), items);
    assert_eq!(calls(&text, &["pick_item"]).len(), items);
    let mut placed: Vec<([f64; 2], [f64; 2], f64)> = Vec::new();
    for (_, n) in &put {
        let [x, y, rx, ry, z, clear] = n[..] else {
            panic!("{n:?}")
        };
        let [across, down] = turned([rx, ry, 0.0]);
        assert!(down[2] < -0.999_999, "the tool has to point down: {down:?}");
        assert!(clear > z + item.size_m[2]);
        // Half sizes of the item along the axes of the hall.
        let yaw = across[1].atan2(across[0]) + base[2];
        let (sy, cy) = (yaw.sin().abs(), yaw.cos().abs());
        let [l, w, _] = item.size_m;
        let half = [(l * cy + w * sy) / 2.0, (l * sy + w * cy) / 2.0];
        let at = on_map(x, y);
        for i in 0..2 {
            let out = (at[i] - spot.center[i]).abs() + half[i] - spot.half[i];
            assert!(out < 0.002, "an item hangs {out:.3} m over the edge");
        }
        for (b, h, bz) in &placed {
            let deep =
                (half[0] + h[0] - (at[0] - b[0]).abs()).min(half[1] + h[1] - (at[1] - b[1]).abs());
            assert!(
                (bz - z).abs() > 0.1 || deep < 0.002,
                "two items in one place"
            );
        }
        assert!(
            placed.last().is_none_or(|p| z >= p.2 - 1e-6),
            "from the bottom to the top"
        );
        placed.push((at, half, z));
    }
    assert!((placed.last().unwrap().2 - stack_height_m).abs() < 1e-6);
}

#[test]
fn scripts_stay_slow_near_people_within_reach_and_off_their_own_foot() {
    for (site, job) in [
        (&*WORKSHOP, "leak_test"),
        (&*WORKSHOP, "stack"),
        (&*BOTTLING, "stack_cases"),
    ] {
        let plan = bought(site, job);
        let text = urscript(&plan, &site.world()).unwrap();
        well_formed(&text);
        let set = |name: &str| -> f64 {
            let line = code(&text)
                .into_iter()
                .find(|l| l.trim().starts_with(name))
                .unwrap();
            line.split('=').nth(1).unwrap().trim().parse().unwrap()
        };
        assert!(site.brief.people_share_aisles);
        assert_eq!(set("speed ="), 0.25);
        for l in code(&text).iter().filter(|l| l.contains("movel(")) {
            assert!(l.ends_with("v=speed)") || l.ends_with("v=0.25)"), "{l}");
        }
        let spec = site.robots.iter().find(|r| r.id == plan.robot_id).unwrap();
        let reach = spec.reach_mm.unwrap() / 1000.0;
        let shoulder = set("pedestal_m =") + 0.2;
        let moves = calls(&text, &["over", "pick_item", "put_item"]);
        let mut before: Option<[f64; 2]> = None;
        for (name, n) in &moves {
            let at = [n[0], n[1]];
            let heights = if name == "over" {
                vec![n[4]]
            } else {
                vec![n[4], n[5]]
            };
            for h in heights {
                let far = (at[0].hypot(at[1])).hypot(h - shoulder);
                assert!(
                    far <= reach,
                    "{job}: {far:.3} m is out of reach of {reach} m"
                );
            }
            if let Some(a) = before {
                let near = (0..=50).map(|i| {
                    let t = f64::from(i) / 50.0;
                    (a[0] + (at[0] - a[0]) * t).hypot(a[1] + (at[1] - a[1]) * t)
                });
                let near = near.fold(f64::INFINITY, f64::min);
                assert!(
                    near > 0.5,
                    "{job}: passes {near:.2} m from the middle of the base"
                );
            }
            before = Some(at);
        }
    }
}

#[test]
fn a_script_starts_the_round_again_when_no_item_comes() {
    let world = BOTTLING.world();
    let plan = bought(&BOTTLING, "stack_cases");
    let text = urscript(&plan, &world).unwrap();
    let lines = code(&text);
    assert!(
        lines.iter().all(|l| l.trim() != "halt"),
        "it never gives up"
    );
    // Each of the 60 rounds repeats until its item is on the pallet, and moves the
    // arm only after the wait.
    let count = |w: &str| lines.iter().filter(|l| l.trim().starts_with(w)).count();
    assert_eq!(count("while done == False:"), 60);
    assert_eq!(count("if wait_for_input(0, "), 60);
    let mut waited = false;
    for l in lines.iter().map(|l| l.trim()) {
        match l {
            _ if l.starts_with("if wait_for_input") => waited = true,
            "done = False" => waited = false,
            _ if l.starts_with("pick_item(") => assert!(waited),
            _ => {}
        }
    }
    // After the arm has moved it could not start again from the first step.
    let mut late = bought(&WORKSHOP, "leak_test");
    let wait = late.steps.remove(0);
    late.steps.insert(2, wait);
    let r = urscript(&late, &WORKSHOP.world());
    assert!(
        matches!(r, Err(EmitError::NoSuchStep { step: 2, .. })),
        "{r:?}"
    );
}

/// The checks, the simulation and the script count with the same seconds.
#[test]
fn the_script_and_the_finding_name_the_same_time_for_an_item() {
    let world = BOTTLING.world();
    let plan = bought(&BOTTLING, "stack_cases");
    let after = |text: &str, words: &str| -> f64 {
        let at = text.find(words).unwrap() + words.len();
        text[at..].split(' ').next().unwrap().parse().unwrap()
    };
    let script = urscript(&plan, &world).unwrap();
    let found = robot_programs::check::check(&plan, &world);
    let said = &found
        .iter()
        .find(|f| f.code == "arm_needs_guard")
        .unwrap()
        .message;
    let takes = after(said, "one item takes about ");
    assert_eq!(takes, after(&script, "one item takes about "));
    assert!(takes > 12.0, "slower than the line");
}

// ---- What must not come out ----

#[test]
fn programs_with_mistakes_or_for_other_robots_are_not_exported() {
    let world = BOTTLING.world();
    let mut bad = bought(&BOTTLING, "preforms");
    bad.steps.pop();
    for r in [
        vda5050_order(&bad, &world),
        nav2_tree(&bad, &world),
        urscript(&bad, &world),
    ] {
        let Err(EmitError::HasErrors { findings }) = r else {
            panic!("{r:?}")
        };
        assert_eq!(codes(&findings), ["load_left_on_board"]);
    }
    let arm = bought(&BOTTLING, "stack_cases");
    assert!(matches!(
        vda5050_order(&arm, &world),
        Err(EmitError::WrongRobot { .. })
    ));
    assert!(matches!(
        nav2_tree(&arm, &world),
        Err(EmitError::WrongRobot { .. })
    ));
    for other in [
        concept(&BOTTLING, "stack_cases"),
        bought(&BOTTLING, "preforms"),
    ] {
        assert!(matches!(
            urscript(&other, &world),
            Err(EmitError::WrongRobot { .. })
        ));
    }
    // The standard has no plain pause, and nothing is dropped in silence.
    let mut pause = bought(&BOTTLING, "preforms");
    pause.steps.push(Step::Wait { seconds: 5.0 });
    let r = vda5050_order(&pause, &world);
    assert!(
        matches!(r, Err(EmitError::NoSuchStep { step: 5, .. })),
        "{r:?}"
    );
    let said = r.unwrap_err().to_string();
    assert!(said.contains("Step 5") && said.contains("from 0"), "{said}");
    assert!(
        nav2_tree(&pause, &world)
            .unwrap()
            .contains("wait_duration=\"5.0\"")
    );
}

#[test]
fn a_name_from_the_site_cannot_break_out_of_a_comment() {
    let mut brief = BOTTLING.brief.clone();
    brief.site = "Hall \"A\"\\\n1".to_string();
    for j in &mut brief.jobs {
        j.label = "x --> <evil/> \nmovej([0,0,0,0,0,0])\n".to_string();
    }
    let world = World::new(
        &BOTTLING.layout,
        &brief,
        &BOTTLING.proposal,
        &BOTTLING.robots,
    );
    let tree = nav2_tree(&bought(&BOTTLING, "preforms"), &world).unwrap();
    let (found, _) = read_xml(&tree).unwrap();
    assert!(found.iter().all(|e| e.0 != "evil"));
    let script = urscript(&bought(&BOTTLING, "stack_cases"), &world).unwrap();
    well_formed(&script);
    assert!(code(&script).iter().all(|l| !l.contains("movej")));
    let order = vda5050_order(&bought(&BOTTLING, "preforms"), &world).unwrap();
    let o: Value = serde_json::from_str(&order).unwrap();
    assert_eq!(o["nodes"][0]["nodePosition"]["mapId"], "Hall \"A\"\\\n1");
}
