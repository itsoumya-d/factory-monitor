//! One site from scan to programs, through the same door the app and Claude use.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use factory_twin::{Store, Twin, TwinError, mcp};
use serde_json::{Value, json};

fn call(site: &mut Option<Twin>, method: &str, params: Value) -> Value {
    Twin::call(site, method, params).unwrap_or_else(|e| panic!("{method}: {e}"))
}

fn refusal(site: &mut Option<Twin>, method: &str, params: Value) -> String {
    Twin::call(site, method, params).unwrap_err().to_string()
}

/// Answers the two scale questions with the true sizes of the made-up hall.
fn tape_the_hall(site: &mut Option<Twin>) -> Value {
    let mut state = call(site, "state", json!({}));
    for id in ["room:length", "room:width"] {
        let truth = state["demo_tape"][id].clone();
        state = call(site, "answer", json!({ "id": id, "measured_m": truth }));
    }
    state
}

fn size(state: &Value, id: &str) -> f64 {
    state["measurements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id)
        .unwrap_or_else(|| panic!("no size {id}"))["value_m"]
        .as_f64()
        .unwrap()
}

#[test]
fn nothing_is_planned_until_the_owner_has_taped_two_lengths() {
    let mut site = None;
    assert_eq!(
        Twin::call(&mut site, "state", json!({})).unwrap_err(),
        TwinError::NoSite
    );
    let started = call(&mut site, "start_demo", json!({ "scene": "workshop" }));
    assert!(started["cloud"].as_array().unwrap().len() > 10_000);
    let state = &started["state"];
    assert_eq!(state["sizes_confirmed"], false);
    assert!(state["proposal"].is_null());
    assert!(refusal(&mut site, "briefing", json!({ "job_id": "kits" })).contains("not confirmed"));

    let id = "station:test_rig:height";
    let truth = state["demo_tape"][id].as_f64().unwrap();
    assert!(
        size(state, id) > 1.1 * truth,
        "the raw scan reads too large"
    );

    // "Looks right" is not a measurement.
    for id in ["room:length", "room:width"] {
        call(
            &mut site,
            "answer",
            json!({ "id": id, "looks_right": true }),
        );
    }
    assert_eq!(
        call(&mut site, "state", json!({}))["sizes_confirmed"],
        false
    );

    let state = tape_the_hall(&mut site);
    assert_eq!(state["sizes_confirmed"], true);
    assert!((size(&state, id) - truth).abs() < 0.03);
    let share = state["proposal"]["automated_share"].as_f64().unwrap();
    assert!(share > 0.0 && share < 1.0);

    // Taking an answer back closes the gate again.
    let state = call(&mut site, "clear_answer", json!({ "id": "room:width" }));
    assert_eq!(state["sizes_confirmed"], false);
    assert!(state["proposal"].is_null());
}

#[test]
fn a_program_is_kept_only_when_it_passes_and_goes_when_a_size_changes() {
    let mut site = None;
    call(&mut site, "start_demo", json!({ "scene": "workshop" }));
    tape_the_hall(&mut site);
    let good = call(
        &mut site,
        "simulate",
        json!({ "hours": 0.1, "track_s": [0, 60] }),
    )["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["job_id"] == "kits")
        .unwrap()
        .clone();

    let mut lost = good.clone();
    lost["steps"][0]["station"] = json!("moon_base");
    let out = call(&mut site, "try_program", json!({ "plan": lost }));
    assert_eq!(out["accepted"], false);
    assert!(
        out["rounds"][0]["findings"]
            .to_string()
            .contains("moon_base")
    );
    let mut odd = good.clone();
    odd["run_shell"] = json!("rm");
    assert!(refusal(&mut site, "try_program", json!({ "plan": odd })).contains("run_shell"));
    assert_eq!(call(&mut site, "state", json!({}))["programs"], json!([]));

    let out = call(&mut site, "try_program", json!({ "plan": good }));
    assert_eq!(out["accepted"], true, "{out}");
    assert_eq!(out["report"]["collisions"], 0);
    let state = call(&mut site, "state", json!({}));
    assert_eq!(state["programs"].as_array().unwrap().len(), 1);
    // It is this job's own program now, though it began as a copy of the standard one.
    let label = &state["brief"]["jobs"][0]["label"];
    let standard = out["rounds"][0]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["code"] == "standard_program")
        .unwrap()["message"]
        .to_string();
    assert!(!standard.contains(label.as_str().unwrap()), "{standard}");
    let order = call(
        &mut site,
        "export",
        json!({ "job_id": "kits", "format": "vda5050" }),
    );
    assert!(serde_json::from_str::<Value>(order.as_str().unwrap()).is_ok());

    let truth = state["demo_tape"]["gap:bench_1~bench_2:width"].clone();
    let state = call(
        &mut site,
        "answer",
        json!({ "id": "gap:bench_1~bench_2:width", "measured_m": truth }),
    );
    assert_eq!(state["programs"], json!([]));
}

#[test]
fn a_made_to_measure_robot_comes_with_a_design_file() {
    let mut site = None;
    call(&mut site, "start_demo", json!({ "scene": "workshop" }));
    tape_the_hall(&mut site);
    let urdf = call(&mut site, "design_file", json!({ "job_id": "stack" }));
    assert!(urdf.as_str().unwrap().contains("<robot"));
    assert!(refusal(&mut site, "design_file", json!({ "job_id": "nope" })).contains("nope"));
}

#[test]
fn jobs_must_name_places_on_the_map_and_real_loads() {
    let mut site = None;
    let state = call(&mut site, "start_demo", json!({ "scene": "workshop" }))["state"].clone();
    let with = |change: &dyn Fn(&mut Value)| {
        let mut brief = state["brief"].clone();
        change(&mut brief["jobs"][0]);
        json!({ "brief": brief })
    };
    let nowhere = with(&|job| job["kind"]["to"] = json!("moon_base"));
    assert!(refusal(&mut site, "set_brief", nowhere).contains("moon_base"));
    let weightless = with(&|job| job["kind"]["load"]["mass_kg"] = json!(0));
    assert!(refusal(&mut site, "set_brief", weightless).contains("weight"));
    call(
        &mut site,
        "set_brief",
        with(&|job| job["label"] = json!("New name")),
    );
}

/// Sends messages to the server the way Claude does and returns the replies.
fn talk(store: &mut Store, messages: &[Value]) -> Vec<Value> {
    let input: String = messages.iter().map(|m| format!("{m}\n")).collect();
    let mut output = Vec::new();
    mcp::serve(input.as_bytes(), &mut output, store).unwrap();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn tool(id: u32, name: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": arguments } })
}

#[test]
fn claude_can_work_through_a_site_and_the_file_carries_it_over() {
    let dir = std::env::temp_dir().join(format!("shado-twin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("site.json");
    let mut store = Store::new(Some(file.clone()));
    let replies = talk(
        &mut store,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26" } }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            tool(3, "get_site", json!({})),
            tool(4, "start_demo", json!({ "scene": "workshop" })),
            tool(5, "propose_robots", json!({})),
            tool(
                6,
                "answer_size",
                json!({ "id": "room:length", "measured_m": 10.0 }),
            ),
            tool(
                7,
                "answer_size",
                json!({ "id": "room:width", "measured_m": 8.0 }),
            ),
            tool(8, "propose_robots", json!({})),
            tool(9, "program_briefing", json!({ "job_id": "kits" })),
            json!({ "jsonrpc": "2.0", "id": 10, "method": "resources/list" }),
        ],
    );
    // The notification gets no reply.
    let ids: Vec<u64> = replies.iter().map(|r| r["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 10);
    let text = |i: usize| replies[i]["result"]["content"][0]["text"].as_str().unwrap();
    let failed = |i: usize| replies[i]["result"]["isError"] == json!(true);
    assert!(failed(2) && text(2).contains("no scan"));
    assert!(!failed(3) && text(3).contains("room:length"));
    assert!(failed(4) && text(4).contains("tape"), "{}", text(4));
    assert!(!failed(7) && text(7).contains("automated_share"));
    assert!(!failed(8) && text(8).contains("\"kits\""));
    assert_eq!(replies[9]["error"]["code"], -32601);

    // The dashboard opens the same file and sees the confirmed site.
    let mut other = Store::new(Some(file));
    let state = other.call("state", json!({})).unwrap();
    assert_eq!(state["sizes_confirmed"], true);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_broken_site_file_is_reported_and_left_alone() {
    let dir = std::env::temp_dir().join(format!("shado-twin-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("site.json");
    std::fs::write(&file, "{ not json").unwrap();
    let mut store = Store::new(Some(file.clone()));
    let said = store
        .call("start_demo", json!({ "scene": "workshop" }))
        .unwrap_err()
        .to_string();
    assert!(said.contains("site file"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
    std::fs::remove_dir_all(dir).unwrap();
}
