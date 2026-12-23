//! VDA 5050 version 3 orders for mobile robots.

use std::fmt::Write as _;

use robot_planner::physics::SLOW_ZONE_M_S;

use super::{DRAFT, EmitError, checked};
use crate::context::{Mobile, P2, Stop, World, samples, stops};
use crate::types::{Plan, Step};

struct Node {
    id: String,
    at: P2,
    theta: Option<f64>,
    actions: Vec<String>,
    /// Speed on the way to it.
    max_speed_m_s: f64,
}

/// One round of a program as a VDA 5050 order, version 3.0.1.
///
/// Only the node where the robot stands already is released. The rest is the
/// horizon, so a robot that is sent this file does not move until somebody
/// releases it. The time stamp is the first second of 1970 on purpose: whoever
/// sends the order has to put in the real one, and the serial number too.
/// Charging is left to the fleet manager.
///
/// The parameter names of `waitForTrigger` are not checked against the standard.
/// The standard has no time limit for that action. The first node says that the
/// fleet manager has to cancel the order when the time is over and send it again,
/// which is what the simulation does.
///
/// # Errors
/// When the checks find a mistake, the robot is a fixed arm, or a step has no
/// counterpart in the standard.
pub fn vda5050_order(plan: &Plan, world: &World) -> Result<String, EmitError> {
    checked(plan, world)?;
    let wrong = || EmitError::WrongRobot {
        robot_id: plan.robot_id.clone(),
        needs: "mobile robots".to_string(),
    };
    let unit = world
        .job(&plan.job_id)
        .and_then(|j| world.mobile(j, &plan.robot_id))
        .ok_or_else(wrong)?;
    let stops = stops(plan, &unit, world).map_err(|_| wrong())?;
    let nodes = nodes(plan, &unit, &stops, world)?;

    let map = json_text(&world.brief.site);
    let maker = world
        .robots
        .iter()
        .find(|r| r.id == plan.robot_id)
        .map_or("made to measure", |r| r.maker.as_str());
    let mut out = String::new();
    // Writing to a String cannot fail.
    let _ = write!(
        out,
        "{{\n \"orderId\": {},\n \"headerId\": 0,\n \"timestamp\": \"1970-01-01T00:00:00.000Z\",\n \"version\": \"3.0.1\",\n \"manufacturer\": {},\n \"serialNumber\": \"NOT-SET\",\n \"orderUpdateId\": 0,\n \"nodes\": [",
        json_text(&format!("simulated-draft-{}", plan.id)),
        json_text(maker)
    );
    for (i, n) in nodes.iter().enumerate() {
        let theta = n
            .theta
            .map_or(String::new(), |t| format!("\"theta\": {t:.5}, "));
        let note = if i == 0 {
            let note = format!("{DRAFT}{}", time_limits(plan));
            format!("\"nodeDescriptor\": {}, ", json_text(&note))
        } else {
            String::new()
        };
        let _ = write!(
            out,
            "{}\n  {{\"nodeId\": {}, {note}\"sequenceId\": {}, \"released\": {}, \"nodePosition\": {{\"x\": {:.3}, \"y\": {:.3}, {theta}\"mapId\": {map}}}, \"actions\": [{}]}}",
            if i == 0 { "" } else { "," },
            json_text(&n.id),
            2 * i,
            i == 0,
            n.at[0],
            n.at[1],
            n.actions.join(", ")
        );
    }
    out.push_str("\n ],\n \"edges\": [");
    for (i, n) in nodes.iter().enumerate().skip(1) {
        let _ = write!(
            out,
            "{}\n  {{\"edgeId\": \"e{i}\", \"sequenceId\": {}, \"released\": false, \"maximumSpeed\": {:.2}, \"actions\": []}}",
            if i == 1 { "" } else { "," },
            2 * i - 1,
            n.max_speed_m_s
        );
    }
    out.push_str("\n ]\n}\n");
    Ok(out)
}

/// What the order itself cannot say about waits that take too long.
fn time_limits(plan: &Plan) -> String {
    let steps = plan.steps.iter().enumerate();
    let limits = steps.filter_map(|(i, s)| match s {
        Step::WaitFor { timeout_s, .. } => Some(format!(
            " The action step-{i} may wait {timeout_s:.0} s. After that the fleet manager has to cancel this order and send it again, so that the round starts again from step 0."
        )),
        _ => None,
    });
    limits.collect()
}

fn nodes(
    plan: &Plan,
    unit: &Mobile,
    stops: &[Stop],
    world: &World,
) -> Result<Vec<Node>, EmitError> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut here = None;
    for (i, step) in plan.steps.iter().enumerate() {
        match step {
            Step::GoTo { max_speed_m_s, .. } => {
                let Some((dock, lane)) = &stops[i] else {
                    continue;
                };
                let wish = max_speed_m_s.unwrap_or(f64::INFINITY);
                for (k, p) in lane.iter().enumerate() {
                    if k == 0 && !nodes.is_empty() {
                        continue;
                    }
                    let id = if k + 1 == lane.len() {
                        format!("{}-lane", dock.station)
                    } else if k == 0 {
                        "start".to_string()
                    } else {
                        format!("way-{i}-{k}")
                    };
                    let narrow = k > 0
                        && samples(lane[k - 1], *p, 0.05)
                            .any(|q| world.map.width_at(q) < unit.lane.open_m);
                    let limit = if narrow {
                        SLOW_ZONE_M_S.value
                    } else {
                        unit.top_speed_m_s
                    };
                    nodes.push(Node {
                        id,
                        at: *p,
                        theta: None,
                        actions: Vec::new(),
                        max_speed_m_s: limit.min(wish),
                    });
                }
                here = Some(dock);
            }
            Step::Load { .. } | Step::Unload { .. } => {
                let Some(dock) = here else { continue };
                let kind = if matches!(step, Step::Load { .. }) {
                    "pick"
                } else {
                    "drop"
                };
                let name = json_text(&dock.station);
                nodes.push(Node {
                    id: format!("{}-dock", dock.station),
                    at: dock.stop,
                    theta: Some(dock.yaw),
                    actions: vec![action(
                        i,
                        kind,
                        &format!("{{\"key\": \"stationName\", \"value\": {name}}}"),
                    )],
                    max_speed_m_s: SLOW_ZONE_M_S.value,
                });
                nodes.push(Node {
                    id: format!("{}-lane", dock.station),
                    at: dock.lane,
                    theta: Some(dock.yaw),
                    actions: Vec::new(),
                    max_speed_m_s: SLOW_ZONE_M_S.value,
                });
            }
            Step::WaitFor { signal, .. } => {
                let trigger = format!(
                    "{{\"key\": \"triggerType\", \"value\": {}}}",
                    json_text(signal)
                );
                if let Some(n) = nodes.last_mut() {
                    n.actions.push(action(i, "waitForTrigger", &trigger));
                }
            }
            Step::Wait { .. } => {
                return Err(EmitError::NoSuchStep {
                    step: i,
                    why: "The standard has no plain pause. Use wait_for with a signal.".to_string(),
                });
            }
            Step::Pick { .. } | Step::PlaceOnPallet { .. } | Step::PlaceAt { .. } => {}
        }
    }
    Ok(nodes)
}

fn action(step: usize, kind: &str, parameter: &str) -> String {
    format!(
        "{{\"actionId\": \"step-{step}\", \"actionType\": \"{kind}\", \"blockingType\": \"HARD\", \"actionParameters\": [{parameter}]}}"
    )
}

/// A JSON string with everything escaped that has to be.
fn json_text(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::json_text;

    #[test]
    fn quotes_backslashes_and_line_breaks_are_escaped() {
        assert_eq!(json_text("a\"b\\c\nd"), "\"a\\\"b\\\\c\\u000ad\"");
    }
}
