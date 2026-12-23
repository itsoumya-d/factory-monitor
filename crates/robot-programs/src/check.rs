//! Rules a program must follow before it is worth simulating.
//!
//! Every message says what is wrong, with the needed and the available figure,
//! and what to write instead. Claude reads them, and so does the owner.

use robot_planner::cell::items_per_pallet;
use robot_planner::physics::{END_OF_LIFE, LOAD_S, MOBILE_AUX_W};
use robot_planner::route::RouteError;
use robot_planner::types::{Check, Job, JobKind};

use crate::arms::{grips, guard};
use crate::context::{Arm, Mobile, Robot, TRAY, World};
use crate::types::{Finding, Plan, Severity, Step};

/// Most steps in one program.
pub const MOST_STEPS: usize = 40;
/// Longest time a robot may wait for a signal, seconds.
pub const LONGEST_WAIT_S: f64 = 7200.0;
/// Longest pause and longest loading time, seconds.
pub const LONGEST_PAUSE_S: f64 = 600.0;
/// Range of the two charging levels.
pub const CHARGE_RANGE: [f64; 2] = [0.1, 0.9];
/// Most robots on one job.
pub(crate) const MOST_UNITS: u32 = 8;

/// An item waits at the pick point of an arm.
pub const CASE_READY: &str = "case_ready";
/// A load waits where a mobile robot picks up.
pub const LOAD_READY: &str = "load_ready";
/// The pallet at the pick-up place is full.
pub const PALLET_FULL: &str = "pallet_full";

/// Whether any finding must be fixed before the program can go on.
pub fn has_errors(findings: &[Finding]) -> bool {
    findings.iter().any(|f| f.severity == Severity::Error)
}

/// Checks a program against the confirmed site. An empty list means that nothing
/// was found, not that the program is safe: only a simulation, a trial and a
/// person who releases it can say more.
pub fn check(plan: &Plan, world: &World) -> Vec<Finding> {
    let mut c = Checker {
        plan,
        world,
        found: Vec::new(),
        step: None,
    };
    c.run();
    c.found
}

struct Checker<'a> {
    plan: &'a Plan,
    world: &'a World<'a>,
    found: Vec<Finding>,
    /// Step being looked at.
    step: Option<usize>,
}

impl Checker<'_> {
    fn error(&mut self, code: &str, message: String) {
        self.push(Severity::Error, code, message);
    }

    fn warn(&mut self, code: &str, message: String) {
        self.push(Severity::Warning, code, message);
    }

    fn push(&mut self, severity: Severity, code: &str, message: String) {
        self.found.push(Finding {
            severity,
            step: self.step,
            code: code.to_string(),
            message,
        });
    }

    fn run(&mut self) {
        let (plan, world) = (self.plan, self.world);
        if plan.steps.is_empty() {
            self.error(
                "empty_plan",
                "The program has no steps. Write at least the steps that move one load."
                    .to_string(),
            );
        }
        if plan.steps.len() > MOST_STEPS {
            self.error(
                "too_many_steps",
                format!(
                    "The program has {} steps and may have {MOST_STEPS}. It repeats by itself, so write one round only.",
                    plan.steps.len()
                ),
            );
            return;
        }
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if plan.id.is_empty() || plan.id.len() > 64 || !plan.id.chars().all(plain) {
            self.error(
                "bad_id",
                "id must be 1 to 64 letters, digits, \"-\" or \"_\". File names are made from it."
                    .to_string(),
            );
        }
        self.numbers();
        let Some(job) = world.job(&plan.job_id) else {
            let known: Vec<&str> = world.brief.jobs.iter().map(|j| j.id.as_str()).collect();
            self.error(
                "unknown_job",
                format!(
                    "There is no job {:?}. Use one of: {}.",
                    plan.job_id,
                    known.join(", ")
                ),
            );
            return;
        };
        let Some(robot) = world.robot(&plan.robot_id) else {
            self.error(
                "unknown_robot",
                format!(
                    "There is no robot {:?}. {}",
                    plan.robot_id,
                    self.suggested(job)
                ),
            );
            return;
        };
        let carries = matches!(job.kind, JobKind::Move { .. });
        let stacks = matches!(job.kind, JobKind::Palletise { .. } | JobKind::Tend { .. });
        if !carries && !stacks {
            let why = match &job.kind {
                JobKind::HumanOnly { reason } => format!("It stays with people. {reason}"),
                _ => "This step language has no steps for it.".to_string(),
            };
            self.error(
                "job_not_for_robots",
                format!("No program can be written for the job {}. {why}", job.id),
            );
            return;
        }
        if carries && !robot.is_mobile() || stacks && !robot.is_arm() {
            self.error(
                "wrong_robot_for_job",
                format!(
                    "{} is {}, and this job needs {}. {}",
                    plan.robot_id,
                    kind_of(robot),
                    if carries {
                        "a mobile robot"
                    } else {
                        "a fixed arm"
                    },
                    self.suggested(job)
                ),
            );
            return;
        }
        self.fitness(job, robot);
        if carries {
            self.mobile(job, robot);
        } else {
            self.arm(job, robot);
        }
    }

    fn suggested(&self, job: &Job) -> String {
        let a = self.world.assignment(&job.id);
        let ids: Vec<&str> = a
            .into_iter()
            .flat_map(|a| {
                [
                    a.chosen.as_deref(),
                    a.concept.as_ref().map(|c| c.id.as_str()),
                ]
            })
            .flatten()
            .collect();
        if ids.is_empty() {
            "The planner found no robot for this job.".to_string()
        } else {
            format!("Use {}.", ids.join(" or "))
        }
    }

    /// Figures that make no sense for any robot.
    fn numbers(&mut self) {
        for (i, s) in self.plan.steps.iter().enumerate() {
            self.step = Some(i);
            match s {
                Step::Load { seconds } | Step::Unload { seconds } => {
                    let least = LOAD_S.value;
                    if !(*seconds >= least && *seconds <= LONGEST_PAUSE_S) {
                        self.error(
                            "bad_loading_time",
                            format!(
                                "Loading takes {seconds} s here. Use {least:.0} to {LONGEST_PAUSE_S:.0}. {least:.0} s is the maker's figure for a pallet, and nobody has timed it on this site."
                            ),
                        );
                    }
                }
                Step::Wait { seconds } => {
                    if !(*seconds >= 0.0 && *seconds <= LONGEST_PAUSE_S) {
                        self.error(
                            "wait_never_ends",
                            format!(
                                "This pause is {seconds} s. Use 0 to {LONGEST_PAUSE_S:.0}, or wait_for with a signal."
                            ),
                        );
                    }
                }
                Step::WaitFor { timeout_s, .. } => {
                    if !(*timeout_s > 0.0 && *timeout_s <= LONGEST_WAIT_S) {
                        self.error(
                            "wait_never_ends",
                            format!(
                                "timeout_s is {timeout_s}. A robot may not wait without an end. Use more than 0 and at most {LONGEST_WAIT_S:.0}."
                            ),
                        );
                    }
                }
                Step::GoTo {
                    max_speed_m_s: Some(v),
                    ..
                } if !(*v >= 0.05 && v.is_finite()) => {
                    self.error(
                        "bad_speed",
                        "max_speed_m_s must be at least 0.05. Leave it out to use the safe limit."
                            .to_string(),
                    );
                }
                _ => {}
            }
        }
        self.step = None;
    }

    /// What the planner already found out about this robot and this job.
    fn fitness(&mut self, job: &Job, robot: Robot) {
        let id = &self.plan.robot_id;
        if let Some((need, have)) = self.world.payload(job, robot) {
            match have {
                Some(have) if need > have + 1e-9 => self.error(
                    "too_heavy",
                    format!(
                        "The load needs {need:.1} kg of payload, gripper included, and {id} carries {have:.1} kg. {}",
                        self.suggested(job)
                    ),
                ),
                None => self.error(
                    "figure_missing",
                    format!("The maker of {id} does not say how much it carries. {}", self.suggested(job)),
                ),
                _ => {}
            }
        }
        let told = |c: &Check| {
            matches!(
                c.name.as_str(),
                "Payload" | "Payload with gripper" | "Aisle width" | "Keeps up"
            )
        };
        if let Some(c) = self.world.failed_check(&job.id, id).filter(|c| !told(c)) {
            let have = c
                .have
                .map_or("not known".to_string(), |h| format!("{h:.2} {}", c.unit));
            self.error(
                "robot_does_not_fit",
                format!(
                    "{id} failed the check \"{}\" for this job: it needs {:.2} {} and has {have}. {} {}",
                    c.name,
                    c.need,
                    c.unit,
                    c.why,
                    self.suggested(job)
                ),
            );
        }
    }

    /// Doors have to stay open for people. A robot may only go to one that its job
    /// loads or unloads at, and may not stand there for anything else.
    fn door(&mut self, station: &str, [from, to]: [&str; 2]) {
        if self.world.is_exit(station) && ![from, to].contains(&station) {
            self.error(
                "blocks_exit",
                format!(
                    "{station} is an emergency exit, and this job has nothing to do there. A robot may not drive to it or stand in it. This job needs only {from} and {to}."
                ),
            );
        }
    }

    fn waits_in_door(&mut self, at: Option<&str>) {
        if let Some(door) = at.filter(|a| self.world.is_door(a)) {
            let exit = if self.world.is_exit(door) {
                " It is an emergency exit."
            } else {
                ""
            };
            self.error(
                "blocks_exit",
                format!(
                    "The robot would wait in the door {door}.{exit} People have to get through at all times, so it may stand there only to load and unload. Let it wait before it drives to the door, or go_to another station first."
                ),
            );
        }
    }

    fn mobile(&mut self, job: &Job, robot: Robot) {
        let (plan, world) = (self.plan, self.world);
        if plan.units == 0 || plan.units > MOST_UNITS {
            self.error(
                "bad_units",
                format!("units is {}. Use 1 to {MOST_UNITS}.", plan.units),
            );
        }
        let JobKind::Move { from, to, .. } = &job.kind else {
            return;
        };
        let Some(unit) = world.mobile(job, &plan.robot_id) else {
            self.error(
                "figure_missing",
                format!(
                    "The maker of {} does not give its size or speed, so nobody can say whether it fits. {}",
                    robot.name(),
                    self.suggested(job)
                ),
            );
            return;
        };
        let last_stop = plan.steps.iter().rev().find_map(|s| match s {
            Step::GoTo { station, .. } => Some(station.as_str()),
            _ => None,
        });
        if let Some(stand) = unit.stand() {
            let stacked = world.brief.jobs.iter().any(|j| {
                matches!(&j.kind, JobKind::Palletise { pallet_station, .. } if pallet_station == from)
            });
            let arm = if stacked {
                " An arm stacks this pallet, and its heights are planned for a pallet on the floor. Have the arm planned again with the stand."
            } else {
                ""
            };
            self.warn("needs_stand", format!("{stand}{arm}"));
        }
        // Checked as it will run: round after round.
        let mut came_from = last_stop;
        let mut at: Option<&str> = None;
        // After an unknown station nobody knows where it stands. Say that once.
        let mut lost = false;
        let mut loaded = false;
        let (mut told_ready, mut delivers) = (false, false);
        let mut checked: Vec<[&str; 2]> = Vec::new();
        for (i, s) in plan.steps.iter().enumerate() {
            self.step = Some(i);
            match s {
                Step::GoTo {
                    station,
                    max_speed_m_s,
                } => {
                    self.speed(*max_speed_m_s, &unit);
                    lost = !world.is_place(station);
                    if lost {
                        self.unknown_place(station);
                        came_from = None;
                        at = None;
                        continue;
                    }
                    let way = came_from.filter(|f| f != station && world.is_place(f));
                    if let Some(f) = way {
                        let known = |w: &[&str; 2]| *w == [f, station] || *w == [station, f];
                        if !checked.iter().any(known) {
                            checked.push([f, station]);
                            self.way(&unit, f, station);
                        }
                    }
                    self.door(station, [from, to]);
                    at = Some(station.as_str());
                    came_from = at;
                }
                Step::Load { .. } => {
                    if loaded {
                        self.error(
                            "already_loaded",
                            "The robot already carries a load here. Put it down with unload before the next load.".to_string(),
                        );
                    }
                    if !lost {
                        self.stands_at(at, from, "load", "picks up");
                    }
                    if !told_ready {
                        self.warn(
                            "no_wait_before_load",
                            format!(
                                "Nothing makes sure that a load is ready. Put wait_for with the signal {LOAD_READY:?} before load, or the robot may drive off with nothing."
                            ),
                        );
                    }
                    loaded = true;
                }
                Step::Unload { .. } => {
                    if !loaded {
                        self.error(
                            "unload_without_load",
                            "The robot has nothing on board here. Put a load step before unload."
                                .to_string(),
                        );
                    }
                    if !lost {
                        self.stands_at(at, to, "unload", "delivers");
                    }
                    delivers |= loaded && at == Some(to);
                    loaded = false;
                }
                Step::WaitFor { signal, .. } => {
                    if loaded {
                        self.error(
                            "wait_with_load",
                            "The robot waits for a signal with a load on board. When the time is over, the round would start again and pick up a second one. Put wait_for before load.".to_string(),
                        );
                    }
                    // Before the first go_to it still stands where the last round ended.
                    self.waits_in_door(at.or(came_from));
                    let pallets = world.is_pallet_spot(from);
                    if signal == LOAD_READY || signal == PALLET_FULL && pallets {
                        told_ready = true;
                    } else {
                        let known = if pallets {
                            format!("{LOAD_READY:?} or {PALLET_FULL:?}")
                        } else {
                            format!("{LOAD_READY:?}")
                        };
                        self.error(
                            "unknown_signal",
                            format!(
                                "A mobile robot on this job gets no signal {signal:?}. Use {known}."
                            ),
                        );
                    }
                }
                Step::Wait { .. } => self.waits_in_door(at.or(came_from)),
                Step::Pick { .. } | Step::PlaceOnPallet { .. } | Step::PlaceAt { .. } => {
                    self.error(
                        "wrong_step_for_robot",
                        "A mobile robot has no gripper. Use go_to, load, unload, wait_for and wait."
                            .to_string(),
                    );
                }
            }
        }
        self.step = None;
        if loaded {
            self.error(
                "load_left_on_board",
                format!("The round ends with a load still on board. Add go_to {to:?} and unload."),
            );
        }
        if !delivers && !self.found.iter().any(|f| f.severity == Severity::Error) {
            self.error(
                "job_not_done",
                format!(
                    "The program never takes a load from {from} to {to}. That is the whole job."
                ),
            );
        }
        self.charging(job, &unit);
    }

    fn unknown_place(&mut self, id: &str) {
        let l = self.world.layout.layout();
        let known: Vec<&str> = l
            .stations
            .iter()
            .map(|s| s.id.as_str())
            .chain(l.doors.iter().map(|d| d.id.as_str()))
            .collect();
        self.error(
            "unknown_station",
            format!(
                "There is no confirmed station or door {id:?}. Use one of: {}.",
                known.join(", ")
            ),
        );
    }

    fn speed(&mut self, wish: Option<f64>, unit: &Mobile) {
        let most = unit.top_speed_m_s;
        if let Some(v) = wish.filter(|v| *v > most + 1e-9) {
            let why = if self.world.brief.people_share_aisles {
                " People walk in these aisles."
            } else {
                ""
            };
            self.error(
                "too_fast",
                format!(
                    "max_speed_m_s is {v} and the limit is {most:.1}.{why} Use {most:.1} or less, or leave it out."
                ),
            );
        }
    }

    fn way(&mut self, unit: &Mobile, from: &str, to: &str) {
        let (a, b) = (self.world.label(from), self.world.label(to));
        match self.world.route(unit, from, to) {
            Ok(_) => {}
            Err(RouteError::TooNarrow {
                need_m,
                have_m,
                place,
            }) => {
                let place = place.unwrap_or_else(|| "The narrowest place on the way".to_string());
                self.error(
                    "gap_too_narrow",
                    format!(
                        "{} does not get from {a} to {b}. {place} has {have_m:.2} m on the safe side, and the robot with its load needs {need_m:.2} m. Use other stations or a narrower robot, or widen the gap and scan again.",
                        unit.name
                    ),
                );
            }
            Err(e) => self.error("no_way", format!("{} cannot go there. {e}", unit.name)),
        }
    }

    fn stands_at(&mut self, at: Option<&str>, want: &str, step: &str, does: &str) {
        if at != Some(want) {
            let here = at.map_or("at no station yet".to_string(), |a| format!("at {a}"));
            self.error(
                "wrong_station",
                format!(
                    "The robot is {here} when it should {step}. This job {does} at {want}, so put go_to {want:?} before it."
                ),
            );
        }
    }

    fn charging(&mut self, job: &Job, unit: &Mobile) {
        let plan = self.plan;
        let good = charge_levels(job, unit);
        let good = format!("{} and {} are good values here.", good[0], good[1]);
        let no_charger = self.world.no_charger(&plan.robot_id);
        let [low, high] = CHARGE_RANGE;
        match (plan.charge_below, plan.charge_until) {
            (None, None) if no_charger.is_some() => self.warn(
                "no_charger",
                format!(
                    "There is no charging station for {}. {} Somebody has to charge it when nobody needs it, or make room for a station. The program is right to leave out charge_below and charge_until.",
                    unit.name,
                    no_charger.unwrap_or_default()
                ),
            ),
            (Some(below), Some(until)) => {
                let fits = |v: f64| (low..=high).contains(&v);
                if !fits(below) || !fits(until) || below >= until {
                    self.error(
                        "bad_charge_levels",
                        format!(
                            "charge_below is {below} and charge_until is {until}. Both must be from {low} to {high}, and charge_below must be the smaller one. {good}"
                        ),
                    );
                }
                if let Some(why) = no_charger {
                    self.error(
                        "no_charger",
                        format!(
                            "There is no charging station for {}. {why} Leave out charge_below and charge_until.",
                            unit.name
                        ),
                    );
                }
            }
            _ => self.error(
                "charge_levels_missing",
                format!(
                    "{} has a charging station. It needs both charge_below and charge_until, or its battery runs flat. {good}",
                    unit.name
                ),
            ),
        }
    }

    fn arm(&mut self, job: &Job, robot: Robot) {
        let (plan, world) = (self.plan, self.world);
        if plan.units != 1 {
            self.error(
                "bad_units",
                format!(
                    "units is {}. Only one arm can stand at one pick point, so it must be 1.",
                    plan.units
                ),
            );
        }
        if plan.charge_below.is_some() || plan.charge_until.is_some() {
            self.warn(
                "arm_has_no_battery",
                "A fixed arm has no battery. Leave out charge_below and charge_until.".to_string(),
            );
        }
        let Some(arm) = world.arm(job, &plan.robot_id) else {
            self.error(
                "no_place_for_arm",
                format!(
                    "The planner has no place for the foot of {} on this job. {}",
                    robot.name(),
                    self.suggested(job)
                ),
            );
            return;
        };
        let mut holding = false;
        let mut told_ready = false;
        let mut from = "";
        let mut done: Vec<(&str, &str)> = Vec::new();
        for (i, s) in plan.steps.iter().enumerate() {
            self.step = Some(i);
            match s {
                Step::Pick { station, height_m } => {
                    if holding {
                        self.error(
                            "already_holding",
                            "The gripper already holds an item here. Put it down before the next pick.".to_string(),
                        );
                    }
                    self.height(&arm, job, station, *height_m);
                    if !told_ready {
                        self.warn(
                            "no_wait_before_pick",
                            format!(
                                "Nothing makes sure that an item is there. Put wait_for with the signal {CASE_READY:?} before pick."
                            ),
                        );
                    }
                    holding = true;
                    from = station;
                }
                Step::PlaceOnPallet { station } | Step::PlaceAt { station, .. } => {
                    if !holding {
                        self.error(
                            "place_before_pick",
                            "The gripper holds nothing here. Put a pick step before it.".to_string(),
                        );
                    }
                    match (&job.kind, s) {
                        (JobKind::Palletise { pallet_station, .. }, Step::PlaceOnPallet { .. }) => {
                            if station != pallet_station {
                                self.error(
                                    "wrong_station",
                                    format!("The pallet of this job stands at {pallet_station}, not at {station}."),
                                );
                            }
                        }
                        (JobKind::Tend { .. }, Step::PlaceAt { height_m, .. }) => {
                            self.height(&arm, job, station, *height_m);
                        }
                        (JobKind::Palletise { .. }, _) => self.error(
                            "wrong_step_for_job",
                            "This job stacks a pallet. Use place_on_pallet, which finds the next free slot by itself.".to_string(),
                        ),
                        _ => self.error(
                            "wrong_step_for_job",
                            "This job has no pallet. Use place_at.".to_string(),
                        ),
                    }
                    if holding {
                        done.push((from, station));
                    }
                    holding = false;
                }
                Step::WaitFor { signal, .. } => {
                    if holding {
                        self.error(
                            "wait_with_load",
                            "The arm waits for a signal with an item in the gripper. When the time is over, the round would start again and pick a second one. Put wait_for before pick.".to_string(),
                        );
                    }
                    if signal == CASE_READY {
                        told_ready = true;
                    } else {
                        self.error(
                            "unknown_signal",
                            format!("An arm gets no signal {signal:?}. Use {CASE_READY:?}. It waits by itself while the pallet is full."),
                        );
                    }
                }
                Step::Wait { .. } => {}
                Step::GoTo { .. } | Step::Load { .. } | Step::Unload { .. } => self.error(
                    "wrong_step_for_robot",
                    "A fixed arm cannot drive or carry loads away. Use pick, place_on_pallet, place_at, wait_for and wait.".to_string(),
                ),
            }
        }
        self.step = None;
        if let Some((finding, _)) = guard(plan, job, &arm, world).filter(|(_, p)| !p.keeps_up()) {
            self.found.push(finding);
        }
        if holding {
            self.error(
                "item_left_in_gripper",
                "The round ends with an item in the gripper. Put it down first.".to_string(),
            );
        }
        let has = |a: &str, b: &str| done.contains(&(a, b));
        let complete = match &job.kind {
            JobKind::Palletise {
                pick_station,
                pallet_station,
                ..
            } => has(pick_station, pallet_station),
            JobKind::Tend { station, .. } => has(TRAY, station) && has(station, TRAY),
            _ => true,
        };
        if !complete && !self.found.iter().any(|f| f.severity == Severity::Error) {
            self.error("job_not_done", match &job.kind {
                JobKind::Tend { station, .. } => format!("One round must take the finished item from {station} to the {TRAY} and a new one from the {TRAY} to {station}."),
                _ => "The program never puts an item on the pallet. That is the whole job.".to_string(),
            });
        }
    }

    /// The gripper has to meet the top of the item.
    fn height(&mut self, arm: &Arm, job: &Job, station: &str, height_m: f64) {
        let Some(top) = grip_height_m(arm, job, station) else {
            let known = match &job.kind {
                JobKind::Palletise { pick_station, .. } => pick_station.clone(),
                JobKind::Tend { station, .. } => format!("{station} or {TRAY}"),
                _ => String::new(),
            };
            self.error(
                "wrong_station",
                format!("The arm of this job cannot pick or place at {station}. Use {known}."),
            );
            return;
        };
        let [low, high] = arm.heights_m;
        if !(height_m >= low - 1e-6 && height_m <= high + 1e-6) {
            self.error(
                "out_of_reach",
                format!(
                    "height_m is {height_m} and the arm works from {low:.2} m to {high:.2} m. The top of the item is at {top:.3} m, so use that."
                ),
            );
        } else if !grips(height_m, top) {
            let would = if height_m < top {
                "The gripper would press into the goods."
            } else {
                "The gripper would close above the item and hold nothing."
            };
            self.error(
                "wrong_height",
                format!(
                    "height_m is {height_m}, but the top of the item at {station} is {top:.3} m above the floor. {would} Use {top:.3}."
                ),
            );
        }
    }
}

/// Good charging levels for a robot on a job. Each stop at the charger is short, a
/// third of the time between two loads but at least three minutes. A long one
/// would leave loads standing, and an arm that fills pallets with them.
pub(crate) fn charge_levels(job: &Job, unit: &Mobile) -> [f64; 2] {
    let every_s = match &job.kind {
        JobKind::Move { trips_per_h, .. } => 3600.0 / trips_per_h,
        _ => f64::INFINITY,
    };
    let Some(battery_wh) = unit.battery_wh else {
        return [0.3, 0.8];
    };
    let stop_s = (every_s / 3.0).clamp(180.0, 1800.0);
    let gain_wh = (unit.charge_w - MOBILE_AUX_W.value).max(0.0) * stop_s / 3600.0;
    let share = gain_wh / (battery_wh * END_OF_LIFE.value).max(1.0);
    [
        ((0.8 - share.clamp(0.05, 0.5)) * 100.0).round() / 100.0,
        0.8,
    ]
}

/// How long to wait for the next load or item of a job. Loads that other robots
/// bring come in bunches, so it allows for a long gap.
pub(crate) fn good_timeout_s(job: &Job) -> f64 {
    let every_s = match &job.kind {
        JobKind::Move { trips_per_h, .. } => 3600.0 / trips_per_h,
        JobKind::Palletise { items_per_min, .. } => 60.0 / items_per_min,
        JobKind::Tend { cycles_per_h, .. } => 3600.0 / cycles_per_h,
        _ => 0.0,
    };
    (4.0 * every_s).ceil().clamp(60.0, LONGEST_WAIT_S)
}

/// Height of the top of an item at a place this arm serves, above the floor.
pub(crate) fn grip_height_m(arm: &Arm, job: &Job, station: &str) -> Option<f64> {
    match &job.kind {
        JobKind::Palletise { pick_station, .. } if station == pick_station => {
            Some(arm.cell.pick.xyz[2])
        }
        JobKind::Tend { station: s, .. } if station == s => Some(arm.cell.pick.xyz[2]),
        JobKind::Tend { .. } if station == TRAY => Some(arm.cell.places.first()?.xyz[2]),
        _ => None,
    }
}

/// Items on a finished pallet of a stacking job.
pub(crate) fn items_on_pallet(job: &Job) -> Option<u32> {
    match &job.kind {
        JobKind::Palletise {
            item,
            pallet_m,
            stack_height_m,
            ..
        } => Some(items_per_pallet(*pallet_m, item, *stack_height_m)),
        _ => None,
    }
}

fn kind_of(robot: Robot) -> &'static str {
    if robot.is_mobile() {
        "a mobile robot"
    } else if robot.is_arm() {
        "a fixed arm"
    } else {
        "neither a mobile robot nor a fixed arm"
    }
}
