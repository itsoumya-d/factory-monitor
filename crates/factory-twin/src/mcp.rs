//! The connection to Claude: a Model Context Protocol server on standard input and
//! output, one JSON message per line.
//!
//! Claude can read the site, pass on sizes the owner has taped, ask for robots, and
//! write programs that are checked and simulated. It can't mark a size as confirmed
//! by itself, it can't move a robot, and it can't keep a program that fails.

use std::io::{self, BufRead, Write};

use serde_json::{Map, Value, json};

use crate::store::Store;

/// Versions of the protocol whose messages this server speaks, newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Plans robots for one factory. Work in this order. \
1) get_site. If there is none, start_demo or start_from_photos. \
2) Ask the owner every question in `questions`, and pass on only numbers the owner read from a tape. Never guess a size and never take one from this chat's own estimates. \
3) If no jobs are listed, ask what work is done and call set_jobs. \
4) propose_robots, and tell the owner what does not fit and what stays with people, not only what works. \
5) For each job that gets a robot: program_briefing, write the plan, try_program, read the findings, mend the plan, and try again. \
Everything is simulated. Say so. A trained person has to check and release any program before a robot runs it.";

/// What `start_from_photos` takes, as Claude has to write it.
const PHOTOS: &str = r#"Start over with photos on which the owner tapped floor marks, clear floor and machines. Replaces the current site. Pixels count from the top left of the picture. Floor positions are metres that the owner taped, x to the right and y to the left of x as on a map. Only pass on taps and lengths from the owner. Photos taken from about 2.2 m or higher work best.
{"site": "name",
 "photos": [{"id": "p1", "width": 1920, "height": 1080,
   "floor_marks": [{"pixel": [600, 900], "floor_m": [0, 0]}, at least 4, such as the corners of a taped rectangle],
   "free_floor": [[x, y] in pixels, the outline of floor that is clear to drive on],
   "things": [{"id": "press", "label": "Press", "kind": "machine | wet_machine | conveyor | tank | storage | pallet_spot | office",
     "base": [three corners where it meets the floor, in order round it], "top": [the pixel straight above the corner base[top_over]], "top_over": 0,
     "stage": 1, "work_height_m": 0.9}],
   "doors": [{"id": "gate", "a": [x, y], "b": [x, y], "is_exit": false}],
   "ceiling": {"base": [x, y], "top": [x, y]}}],
 "hall": {"min": [0, 0], "max": [10, 8]}}
Can be left out: free_floor, things, doors, ceiling, hall, stage, work_height_m, top_over."#;

/// What `set_jobs` takes. The test reads this very example.
const JOBS: &str = r#"Say what work is done on the site. Replaces the whole list, so start from `brief` in get_site. Ask the owner for weights, sizes and how often. Example:
{"site": "name", "shift_h": 8, "shifts_per_day": 1, "people_share_aisles": true, "floor_slope_pct": 0, "access_points": [[5, 4, 3]],
 "jobs": [
  {"id": "kits", "label": "Bring kits to the bench", "labour_min_per_shift": 60,
   "kind": {"kind": "move", "from": "STATION_ID", "to": "STATION_ID", "load": {"mass_kg": 12, "size_m": [0.6, 0.4, 0.3]}, "trips_per_h": 6}},
  {"id": "stack", "label": "Stack cases", "labour_min_per_shift": 240,
   "kind": {"kind": "palletise", "pick_station": "STATION_ID", "pallet_station": "STATION_ID", "item": {"mass_kg": 9, "size_m": [0.4, 0.3, 0.25]}, "items_per_min": 5, "pallet_m": [1.2, 1.0], "stack_height_m": 1.5}},
  {"id": "press", "label": "Load the press", "labour_min_per_shift": 200,
   "kind": {"kind": "tend", "station": "STATION_ID", "item": {"mass_kg": 2, "size_m": [0.2, 0.2, 0.1]}, "cycles_per_h": 60}},
  {"id": "look", "label": "Check seals", "labour_min_per_shift": 60, "kind": {"kind": "inspect", "station": "STATION_ID", "checks_per_h": 30}},
  {"id": "sweep", "label": "Clean the floor", "labour_min_per_shift": 30, "kind": {"kind": "clean_floor", "area_m2": 80, "times_per_day": 1}},
  {"id": "tools", "label": "Change over", "labour_min_per_shift": 45, "kind": {"kind": "human_only", "reason": "It takes judgement and two hands"}}]}
`access_points` are the Wi-Fi boxes as x, y, height in metres, or an empty list."#;

/// Answers messages until the input ends.
pub fn serve(input: impl BufRead, mut output: impl Write, store: &mut Store) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = answer(&line, store) {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}

/// The reply to one message, or `None` for a notification.
fn answer(line: &str, store: &mut Store) -> Option<Value> {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Some(failure(&Value::Null, -32700, "This is not JSON."));
    };
    let id = message.get("id")?.clone();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match message.get("method").and_then(Value::as_str) {
        Some("initialize") => json!({
            "protocolVersion": agreed_version(&params),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "shado-twin", "version": env!("CARGO_PKG_VERSION") },
            "instructions": INSTRUCTIONS,
        }),
        Some("ping") => json!({}),
        Some("tools/list") => json!({ "tools": tools() }),
        Some("tools/call") => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let (text, is_error) = match run(name, args, store) {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
        }
        _ => return Some(failure(&id, -32601, "This server has no such method.")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn failure(id: &Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn agreed_version(params: &Value) -> &'static str {
    let wanted = params.get("protocolVersion").and_then(Value::as_str);
    VERSIONS
        .into_iter()
        .find(|v| wanted == Some(v))
        .unwrap_or(VERSIONS[0])
}

fn tools() -> Vec<Value> {
    let tool = |name: &str, about: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": about,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
        })
    };
    let job =
        json!({ "job_id": { "type": "string", "description": "Id of a job from get_site." } });
    vec![
        tool(
            "get_site",
            "The site as it stands: machines, gaps, sizes, open questions for the owner, jobs and kept programs.",
            json!({}),
            &[],
        ),
        tool(
            "start_demo",
            "Start over with a made-up factory. Replaces the current site.",
            json!({ "scene": { "type": "string", "enum": site_scan::scene::PRESETS } }),
            &["scene"],
        ),
        tool(
            "start_from_photos",
            PHOTOS,
            json!({ "scan": { "type": "object" } }),
            &["scan"],
        ),
        tool(
            "answer_size",
            "Pass on what the owner said about one size: the length they read from a tape in metres, or that the shown size looks right. Only use a number the owner gave you.",
            json!({
                "id": { "type": "string", "description": "Id of the size, such as room:length." },
                "measured_m": { "type": "number", "exclusiveMinimum": 0 },
                "looks_right": { "type": "boolean" },
            }),
            &["id"],
        ),
        tool(
            "set_jobs",
            JOBS,
            json!({ "brief": { "type": "object" } }),
            &["brief"],
        ),
        tool(
            "propose_robots",
            "Which robots fit which job and why, forces, power, chargers, and what stays with people. Works only after the owner has confirmed the sizes.",
            json!({}),
            &[],
        ),
        tool(
            "program_briefing",
            "Everything needed to write the program for one job: the job, robots, places, the step language, the rules and an example.",
            job.clone(),
            &["job_id"],
        ),
        tool(
            "try_program",
            "Check a program and simulate a shift with people and the other robots in the way. It is kept only if it passes, and then replaces the program kept for that job. The findings say what to mend. A long day on a large site can take a minute.",
            json!({
                "plan": { "type": "object", "description": "The plan as described by program_briefing." },
                "hours": { "type": "number", "exclusiveMinimum": 0, "maximum": 24, "description": "Simulated hours. One shift when left out. With more shifts a day, the findings say when a longer run is needed for the batteries." },
            }),
            &["plan"],
        ),
        tool(
            "export_program",
            "The program of one job as a draft for a robot system. Never send it to a robot without a trained person's release.",
            json!({
                "job_id": { "type": "string" },
                "format": { "type": "string", "enum": ["vda5050", "nav2", "urscript"] },
            }),
            &["job_id", "format"],
        ),
        tool(
            "robot_design_file",
            "The made-to-measure robot of one job as a URDF file. A concept for an engineer, not a drawing to build from.",
            job,
            &["job_id"],
        ),
    ]
}

fn run(name: &str, args: Value, store: &mut Store) -> Result<String, String> {
    let mut call =
        |method: &str, params: Value| store.call(method, params).map_err(|e| e.to_string());
    let text = |v: Value| match v {
        Value::String(s) => s,
        other => other.to_string(),
    };
    match name {
        "get_site" => call("state", json!({})).map(|s| site(&s).to_string()),
        "start_demo" => call("start_demo", args).map(|r| site(&r["state"]).to_string()),
        "start_from_photos" => call("start_photos", args).map(|r| {
            json!({ "photos": r["photos"], "things": r["things"], "site": site(&r["state"]) })
                .to_string()
        }),
        "answer_size" => call("answer", args).map(|s| site(&s).to_string()),
        "set_jobs" => call("set_brief", args).map(|s| site(&s).to_string()),
        "propose_robots" => {
            let state = call("state", json!({}))?;
            if state["proposal"].is_null() {
                let todo: Vec<&str> = list(&state["blockers"]).filter_map(Value::as_str).collect();
                return Err(todo.join(" "));
            }
            Ok(proposal(&state["proposal"]).to_string())
        }
        "program_briefing" => call("briefing", args).map(text),
        "try_program" => call("try_program", args).map(|o| outcome(&o)),
        "export_program" => call("export", args).map(text),
        "robot_design_file" => call("design_file", args).map(text),
        other => Err(format!("There is no tool called {other:?}.")),
    }
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn pick(v: &Value, keys: &[&str]) -> Value {
    let kept: Map<String, Value> = keys
        .iter()
        .filter(|k| !v[**k].is_null())
        .map(|k| ((*k).to_owned(), v[*k].clone()))
        .collect();
    Value::Object(kept)
}

/// The state without the parts that only a drawing needs.
fn site(state: &Value) -> Value {
    let layout = &state["layout"];
    let all = |v: &Value, keys: &[&str]| list(v).map(|x| pick(x, keys)).collect::<Vec<_>>();
    json!({
        "site": state["site"],
        "provenance": layout["provenance"],
        "bounds": layout["bounds"],
        "ceiling_m": layout["ceiling_m"],
        "stations": all(&layout["stations"], &["id", "label", "kind", "footprint", "height_m", "work_height_m", "stage"]),
        "doors": all(&layout["doors"], &["id", "is_exit", "height_m"]),
        "sizes": all(&state["measurements"], &["id", "label", "value_m", "sigma_m", "status"]),
        "unknown_share": layout["unknown_share"],
        "questions": state["questions"],
        "blockers": state["blockers"],
        "sizes_confirmed": state["sizes_confirmed"],
        "typical_miss": state["typical_miss"],
        "brief": state["brief"],
        "kept_programs": all(&state["programs"], &["id", "job_id", "robot_id", "units"]),
    })
}

fn proposal(p: &Value) -> Value {
    let assignments: Vec<Value> = list(&p["assignments"])
        .map(|a| {
            let rejected: Vec<Value> = list(&a["candidates"])
                .filter(|c| c["verdict"] != "pass")
                .map(|c| {
                    let why = list(&c["checks"])
                        .find(|k| k["verdict"] == c["verdict"])
                        .map_or(Value::Null, |k| k["why"].clone());
                    json!({ "robot": c["name"], "verdict": c["verdict"], "why": why })
                })
                .collect();
            let mut out = pick(
                a,
                &["job_id", "chosen", "units", "effort", "automatable", "note"],
            );
            out["rejected"] = json!(rejected);
            if !a["route"].is_null() {
                out["route"] = pick(
                    &a["route"],
                    &["length_m", "min_width_m", "narrowest_gap", "min_rssi_dbm"],
                );
            }
            if !a["concept"].is_null() {
                out["made_to_measure"] = pick(
                    &a["concept"],
                    &[
                        "id",
                        "name",
                        "total_mass_kg",
                        "payload_kg",
                        "reach_m",
                        "height_range_m",
                        "envelope_m",
                        "battery_wh",
                        "tip_over_factor",
                        "effort",
                        "reasons",
                    ],
                );
            }
            out
        })
        .collect();
    json!({
        "assignments": assignments,
        "chargers": p["chargers"],
        "no_charger": p["no_charger"],
        "automated_share": p["automated_share"],
        "stays_human": p["stays_human"],
        "connected_load_w": p["connected_load_w"],
        "warnings": p["warnings"],
        "assumptions": p["assumptions"],
    })
}

fn outcome(o: &Value) -> String {
    let round = &o["rounds"][0];
    let mut report = round["report"].clone();
    if let Some(r) = report.as_object_mut() {
        // Said once is enough.
        r.remove("findings");
    }
    let verdict = if o["accepted"] == json!(true) {
        "PASSED in simulation and kept."
    } else {
        "NOT accepted, not kept."
    };
    json!({
        "verdict": verdict,
        "note": o["note"],
        "findings": round["findings"],
        "report": report,
    })
    .to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use robot_planner::types::{JobKind, SiteBrief};
    use site_scan::marks::PhotoScan;

    #[test]
    fn the_examples_that_claude_goes_by_are_right() {
        let json = &JOBS[JOBS.find('{').unwrap()..=JOBS.rfind('}').unwrap()];
        let brief: SiteBrief = serde_json::from_str(json).unwrap();
        assert_eq!(brief.jobs.len(), 6);
        assert!(matches!(brief.jobs[5].kind, JobKind::HumanOnly { .. }));

        // Words stand where the owner's taps go.
        let json = &PHOTOS[PHOTOS.find('{').unwrap()..=PHOTOS.rfind('}').unwrap()];
        let json = json
            .replace(", at least 4, such as the corners of a taped rectangle", "")
            .replace(
                "[x, y] in pixels, the outline of floor that is clear to drive on",
                "[1, 2]",
            )
            .replace(
                "three corners where it meets the floor, in order round it",
                "[1, 2]",
            )
            .replace("the pixel straight above the corner base[top_over]", "1, 2")
            .replace("[x, y]", "[1, 2]")
            .replace(
                "machine | wet_machine | conveyor | tank | storage | pallet_spot | office",
                "machine",
            );
        let scan: PhotoScan = serde_json::from_str(&json).unwrap();
        assert!(scan.photos[0].ceiling.is_some() && scan.hall.is_some());
    }
}
