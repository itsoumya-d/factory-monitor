//! Behaviour trees for robots that drive with Nav2.

use std::fmt::Write as _;

use super::{DRAFT, EmitError, checked, comment};
use crate::context::{World, stops};
use crate::types::{Plan, Step};

/// Nodes of BehaviorTree.CPP 4 and Nav2 that an exported tree may use.
pub const STANDARD_NODES: &[&str] = &[
    "Sequence",
    "Fallback",
    "Inverter",
    "RecoveryNode",
    "NavigateToPose",
    "Wait",
    "IsBatteryLow",
    "DockRobot",
    "UndockRobot",
];
/// Actions that Nav2 does not have. Whoever installs the robot has to write them.
pub const CUSTOM_NODES: &[&str] = &[
    "LimitSpeed",
    "TakeLoad",
    "PutLoadDown",
    "WaitForSignal",
    "WaitForBattery",
];

/// One round of a program as a behaviour tree for Nav2.
///
/// Goals are blackboard entries such as `{pallet_spot_lane}`. Their poses stand in
/// the comment on top, because the launch file has to fill them in.
///
/// # Errors
/// When the checks find a mistake or the robot is a fixed arm.
pub fn nav2_tree(plan: &Plan, world: &World) -> Result<String, EmitError> {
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

    let mut goals: Vec<String> = Vec::new();
    let mut steps = String::new();
    let mut here = "";
    if let (Some(below), Some(until)) = (plan.charge_below, plan.charge_until) {
        let serves = |c: &&robot_planner::types::ChargerSite| c.serves.contains(&plan.robot_id);
        if let Some(c) = world.proposal.chargers.iter().find(serves) {
            let _ = write!(
                steps,
                r#"      <Fallback name="charge_when_low">
        <Inverter>
          <IsBatteryLow min_battery="{below:.2}" battery_topic="/battery_status"/>
        </Inverter>
        <Sequence name="charge">
          <DockRobot dock_id="{}"/>
          <WaitForBattery level="{until:.2}"/>
          <UndockRobot/>
        </Sequence>
      </Fallback>
"#,
                attribute(&c.id)
            );
        }
    }
    for (i, step) in plan.steps.iter().enumerate() {
        let line = match step {
            Step::GoTo {
                station,
                max_speed_m_s,
            } => {
                here = station;
                let limit = max_speed_m_s
                    .unwrap_or(f64::INFINITY)
                    .min(unit.top_speed_m_s);
                let key = format!("{}_lane", key(station));
                if let Some((dock, _)) = &stops[i] {
                    let pose = format!(
                        "{key}: x {:.3}, y {:.3}, yaw {:.4}",
                        dock.lane[0], dock.lane[1], dock.yaw
                    );
                    if !goals.contains(&pose) {
                        goals.push(pose);
                    }
                }
                format!(
                    r#"      <LimitSpeed max_speed_m_s="{limit:.2}"/>
      <RecoveryNode number_of_retries="2" name="go_to_{key}">
        <NavigateToPose goal="{{{key}}}"/>
        <Wait wait_duration="5.0"/>
      </RecoveryNode>"#
                )
            }
            Step::Load { seconds } => format!(
                r#"      <TakeLoad station="{}" seconds="{seconds}"/>"#,
                attribute(here)
            ),
            Step::Unload { seconds } => format!(
                r#"      <PutLoadDown station="{}" seconds="{seconds}"/>"#,
                attribute(here)
            ),
            Step::WaitFor { signal, timeout_s } => format!(
                r#"      <WaitForSignal signal="{}" timeout_s="{timeout_s}"/>"#,
                attribute(signal)
            ),
            Step::Wait { seconds } => format!(r#"      <Wait wait_duration="{seconds:.1}"/>"#),
            Step::Pick { .. } | Step::PlaceOnPallet { .. } | Step::PlaceAt { .. } => continue,
        };
        steps.push_str(&line);
        steps.push('\n');
    }
    let models: String = [
        ("LimitSpeed", "max_speed_m_s"),
        ("TakeLoad", "station;seconds"),
        ("PutLoadDown", "station;seconds"),
        ("WaitForSignal", "signal;timeout_s"),
        ("WaitForBattery", "level"),
    ]
    .iter()
    .map(|(id, ports)| {
        let ports: String = ports
            .split(';')
            .map(|p| format!("      <input_port name=\"{p}\"/>\n"))
            .collect();
        format!("    <Action ID=\"{id}\">\n{ports}    </Action>\n")
    })
    .collect();
    Ok(format!(
        r#"<!-- {DRAFT}
     Job: {}. Robot: {}, {} on this job.
     This tree is one round. Whoever starts it has to start it again when it ends, whether it ends well or not.
     LimitSpeed, TakeLoad, PutLoadDown, WaitForSignal and WaitForBattery are not Nav2 nodes. They have to be written for this robot.
     LimitSpeed must hold until the next LimitSpeed. In Nav2 it can publish a SpeedLimit message for the controller server.
     {:.2} m/s is the most this robot may drive here. Where the way is narrower than {:.2} m it is 0.3 m/s. Set that zone in Nav2 with a speed filter: this tree does not.
     TakeLoad and PutLoadDown also drive the last bit to the station and back out again.
     WaitForSignal has to fail when timeout_s is over. Then the round ends and starts again from the top, as in the simulation.
     Goals in the frame of the hall map, in metres and radians:
       {}
-->
<root BTCPP_format="4" main_tree_to_execute="Main">
  <BehaviorTree ID="Main">
    <Sequence name="one_round">
{steps}    </Sequence>
  </BehaviorTree>
  <TreeNodesModel>
{models}  </TreeNodesModel>
</root>
"#,
        comment(
            &world
                .job(&plan.job_id)
                .map_or(String::new(), |j| j.label.clone())
        ),
        comment(&unit.name),
        plan.units,
        unit.top_speed_m_s,
        unit.lane.open_m,
        goals
            .iter()
            .map(|g| comment(g))
            .collect::<Vec<_>>()
            .join("\n       "),
    ))
}

/// A station id as a blackboard key: letters, digits and underscores.
fn key(id: &str) -> String {
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// Text for inside an XML attribute.
fn attribute(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}
