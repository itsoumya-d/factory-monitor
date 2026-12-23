//! Who writes a program, and the loop that sends it back until it passes.
//!
//! Claude writes a [`Plan`]; it never moves a robot. Every draft is checked,
//! then simulated, and what went wrong goes back as text. A plan that still
//! fails after the last round is returned as not accepted.

use std::fmt;
use std::fmt::Write as _;

use robot_planner::physics::LOAD_S;
use robot_planner::types::{Job, JobKind};

use crate::briefing::{briefing, no_program};
use crate::check::{
    CASE_READY, LOAD_READY, PALLET_FULL, charge_levels, check, good_timeout_s, grip_height_m,
    has_errors,
};
use crate::context::{TRAY, World};
use crate::sim::{SimOptions, TOO_SHORT, simulate};
use crate::types::{Finding, Plan, Severity, SimReport, Step};

/// What an accepted plan is, and what it is not.
pub const RELEASE_NOTE: &str = "Simulated draft. It passed the checks and a simulated shift. No robot has run it. A trained person must check it, try it slowly and release it.";

/// Whether to use a bought robot or the made-to-measure one where both exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Prefer {
    Bought,
    MadeToMeasure,
}

/// The plain program for a job, straight from the proposal. `None` when the job
/// has no robot.
pub fn template_plan(world: &World, job_id: &str, prefer: Prefer) -> Option<Plan> {
    let a = world.assignment(job_id)?;
    let concept = a.concept.as_ref().map(|c| c.id.clone());
    let robot_id = match prefer {
        Prefer::Bought => a.chosen.clone().or(concept),
        Prefer::MadeToMeasure => concept.or_else(|| a.chosen.clone()),
    }?;
    template_for(world, world.job(job_id)?, &robot_id)
}

/// Id of the plain program for a job.
pub(crate) fn template_id(job_id: &str) -> String {
    format!("{job_id}-template")
}

/// The plain program for a job with this robot.
pub(crate) fn template_for(world: &World, job: &Job, robot_id: &str) -> Option<Plan> {
    let wait = |signal: &str| Step::WaitFor {
        signal: signal.to_string(),
        timeout_s: good_timeout_s(job),
    };
    let steps = match &job.kind {
        JobKind::Move { from, to, .. } => {
            let go = |station: &String| Step::GoTo {
                station: station.clone(),
                max_speed_m_s: None,
            };
            let signal = if world.is_pallet_spot(from) {
                PALLET_FULL
            } else {
                LOAD_READY
            };
            let seconds = LOAD_S.value;
            // Nobody waits in a door, so there it waits before it drives up.
            let [first, second] = if world.is_door(from) {
                [wait(signal), go(from)]
            } else {
                [go(from), wait(signal)]
            };
            vec![
                first,
                second,
                Step::Load { seconds },
                go(to),
                Step::Unload { seconds },
            ]
        }
        JobKind::Palletise {
            pick_station,
            pallet_station,
            ..
        } => {
            let arm = world.arm(job, robot_id)?;
            vec![
                wait(CASE_READY),
                Step::Pick {
                    station: pick_station.clone(),
                    height_m: grip_height_m(&arm, job, pick_station)?,
                },
                Step::PlaceOnPallet {
                    station: pallet_station.clone(),
                },
            ]
        }
        JobKind::Tend { station, .. } => {
            let arm = world.arm(job, robot_id)?;
            let (machine, tray) = (
                grip_height_m(&arm, job, station)?,
                grip_height_m(&arm, job, TRAY)?,
            );
            let pick = |station: &str, height_m| Step::Pick {
                station: station.to_string(),
                height_m,
            };
            let put = |station: &str, height_m| Step::PlaceAt {
                station: station.to_string(),
                height_m,
            };
            vec![
                wait(CASE_READY),
                pick(station, machine),
                put(TRAY, tray),
                pick(TRAY, tray),
                put(station, machine),
            ]
        }
        _ => return None,
    };
    let mobile = matches!(job.kind, JobKind::Move { .. });
    let charges = mobile && world.no_charger(robot_id).is_none();
    let levels = world.mobile(job, robot_id).filter(|_| charges);
    let levels = levels.map(|unit| charge_levels(job, &unit));
    Some(Plan {
        id: template_id(&job.id),
        job_id: job.id.clone(),
        robot_id: robot_id.to_string(),
        units: world.units(job, robot_id),
        steps,
        charge_below: levels.map(|l| l[0]),
        charge_until: levels.map(|l| l[1]),
    })
}

/// Plain programs for every job that has a robot.
pub fn template_plans(world: &World, prefer: Prefer) -> Vec<Plan> {
    let jobs = world.brief.jobs.iter();
    jobs.filter_map(|j| template_plan(world, &j.id, prefer))
        .collect()
}

/// Somebody who writes programs: Claude, a person, or a template.
pub trait PlanAuthor {
    /// Writes a program. `brief` is the text of [`briefing`]. `feedback` is what
    /// went wrong with the draft before, and empty the first time.
    ///
    /// # Errors
    /// [`AuthorError::NotAPlan`] when the answer was no program: it goes back as
    /// feedback. [`AuthorError::NoAnswer`] ends the loop.
    fn draft(&mut self, brief: &str, feedback: &[Finding]) -> Result<Plan, AuthorError>;
}

/// Why there is no draft.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "snake_case", tag = "kind", content = "why")
)]
pub enum AuthorError {
    /// No connection, no more budget, or the writer gave up.
    NoAnswer(String),
    /// Something came back that is not a program.
    NotAPlan(String),
}

impl fmt::Display for AuthorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAnswer(why) => write!(f, "The writer did not answer. {why}"),
            Self::NotAPlan(why) => write!(f, "The answer is not a program. {why}"),
        }
    }
}

impl std::error::Error for AuthorError {}

/// Always hands in the plain program from the proposal.
#[derive(Debug, Clone)]
pub struct TemplateAuthor {
    plan: Option<Plan>,
}

impl TemplateAuthor {
    pub fn new(world: &World, job_id: &str, prefer: Prefer) -> Self {
        Self {
            plan: template_plan(world, job_id, prefer),
        }
    }
}

impl PlanAuthor for TemplateAuthor {
    fn draft(&mut self, _brief: &str, _feedback: &[Finding]) -> Result<Plan, AuthorError> {
        let none = || AuthorError::NoAnswer("There is no template for this job.".to_string());
        self.plan.clone().ok_or_else(none)
    }
}

/// One draft and what became of it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RoundLog {
    /// `None` when the answer was no program.
    pub plan: Option<Plan>,
    /// What the checks and the simulation found, warnings included.
    pub findings: Vec<Finding>,
    /// `None` when the checks already found a mistake, so nothing was simulated.
    pub report: Option<SimReport>,
}

/// How writing a program ended.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AuthorOutcome {
    /// The last draft. Use it only when `accepted` is true.
    pub plan: Option<Plan>,
    pub report: Option<SimReport>,
    pub rounds: Vec<RoundLog>,
    /// Passed the checks and the simulated shift. Not a release for a real robot.
    pub accepted: bool,
    /// What this means, in plain words for the owner.
    pub note: String,
}

/// Lets `author` write the program for a job until it passes, or until the rounds
/// are used up. A program that still fails is never accepted.
///
/// `alongside` are the programs of the other jobs. They run in the same simulated
/// shift, because robots that share a floor get in each other's way. One for the
/// same job is left out. They should pass on their own first: the author cannot
/// mend them.
pub fn author_loop(
    author: &mut dyn PlanAuthor,
    world: &World,
    job_id: &str,
    alongside: &[Plan],
    options: &SimOptions,
    max_rounds: usize,
) -> AuthorOutcome {
    let mut out = AuthorOutcome {
        plan: None,
        report: None,
        rounds: Vec::new(),
        accepted: false,
        note: String::new(),
    };
    if let Some(why) = no_program(world, job_id) {
        out.note = why;
        return out;
    }
    let brief = briefing(world, job_id);
    let others: Vec<&Plan> = alongside.iter().filter(|p| p.job_id != job_id).collect();
    let mut feedback: Vec<Finding> = Vec::new();
    while out.rounds.len() < max_rounds {
        let round = match author.draft(&brief, &feedback) {
            Ok(plan) => try_out(plan, world, job_id, &others, options),
            Err(AuthorError::NotAPlan(why)) => RoundLog {
                plan: None,
                findings: vec![error("not_a_plan", why)],
                report: None,
            },
            Err(e @ AuthorError::NoAnswer(_)) => {
                out.note = format!("There is no finished program. {e}");
                return out;
            }
        };
        out.accepted = passes(&round);
        feedback.clone_from(&round.findings);
        out.plan.clone_from(&round.plan);
        out.report.clone_from(&round.report);
        out.rounds.push(round);
        if out.accepted {
            out.note = RELEASE_NOTE.to_string();
            return out;
        }
    }
    let why = feedback
        .iter()
        .find(|f| f.severity == Severity::Error)
        .or_else(|| feedback.iter().find(|f| f.code == TOO_SHORT));
    let rounds = match out.rounds.len() {
        1 => "1 round".to_string(),
        n => format!("{n} rounds"),
    };
    out.note = format!("Not accepted after {rounds}. Do not use this program.");
    if let Some(f) = why {
        let _ = write!(out.note, " {}", f.message);
    }
    out
}

fn error(code: &str, message: String) -> Finding {
    Finding {
        severity: Severity::Error,
        step: None,
        code: code.to_string(),
        message,
    }
}

fn try_out(
    plan: Plan,
    world: &World,
    job_id: &str,
    others: &[&Plan],
    options: &SimOptions,
) -> RoundLog {
    let mut findings = check(&plan, world);
    if plan.job_id != job_id {
        findings.push(error(
            "wrong_job",
            format!(
                "This program is for {:?}. Write one for {job_id:?}.",
                plan.job_id
            ),
        ));
    }
    let mut report = None;
    if !has_errors(&findings) {
        let mut all = vec![plan.clone()];
        all.extend(others.iter().map(|p| (*p).clone()));
        match simulate(&all, world, options) {
            Ok(run) => {
                let new = |f: &&Finding| !findings.contains(f);
                let more: Vec<Finding> = run.report.findings.iter().filter(new).cloned().collect();
                findings.extend(more);
                report = Some(run.report);
            }
            Err(e) => findings.push(error("cannot_start", e.to_string())),
        }
    }
    RoundLog {
        plan: Some(plan),
        findings,
        report,
    }
}

fn passes(round: &RoundLog) -> bool {
    // A run that is too short to show a backlog proves nothing.
    let too_short = round.findings.iter().any(|f| f.code == TOO_SHORT);
    let clean = |r: &SimReport| r.collisions == 0 && r.kept_up;
    !has_errors(&round.findings) && !too_short && round.report.as_ref().is_some_and(clean)
}

/// Findings as the text that goes back to Claude, mistakes first.
pub fn feedback_text(findings: &[Finding]) -> String {
    let errors = findings.iter().filter(|f| f.severity == Severity::Error);
    let count = errors.clone().count();
    let mut out = if count == 0 {
        "No mistakes were found.\n".to_string()
    } else {
        format!(
            "The program did not pass: {count} to fix. Steps are counted from 0. Write the whole program again with these fixed.\n"
        )
    };
    let warnings = findings.iter().filter(|f| f.severity == Severity::Warning);
    for f in errors.chain(warnings) {
        let kind = match f.severity {
            Severity::Error => "FIX",
            Severity::Warning => "note",
        };
        let step = f.step.map_or(String::new(), |s| format!(", step {s}"));
        // Writing to a String cannot fail.
        let _ = writeln!(out, "- {kind}{step} [{}]: {}", f.code, f.message);
    }
    out
}
