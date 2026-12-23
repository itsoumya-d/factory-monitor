//! How much of today's work can move to machines. Never all of it.

use crate::physics::Constant;
use crate::types::{Assignment, HumanTask, Job, JobKind};

const MCKINSEY_TASKS: &str = "https://www.mckinsey.com/capabilities/tech-and-ai/our-insights/where-machines-could-replace-humans-and-where-they-cant-yet";
const MCKINSEY_FACTORIES: &str = "https://www.mckinsey.com/capabilities/operations/our-insights/human-plus-machine-a-new-era-of-automation-in-manufacturing";

/// Stacking, carrying, loading machines and cleaning: the same moves every time.
pub const PREDICTABLE_SHARE: Constant = Constant {
    name: "Share of steady physical work that machines can technically do",
    value: 0.78,
    unit: "",
    source: MCKINSEY_TASKS,
};
/// Looking and judging, counted as support work.
pub const SUPPORT_SHARE: Constant = Constant {
    name: "Share of factory support work that machines can technically do",
    value: 0.45,
    unit: "",
    source: MCKINSEY_FACTORIES,
};

pub const SHARE_CONSTANTS: &[Constant] = &[PREDICTABLE_SHARE, SUPPORT_SHARE];

/// Share of a job a robot can take over when a fitting robot exists.
pub fn automatable_share(kind: &JobKind) -> f64 {
    match kind {
        JobKind::Move { .. }
        | JobKind::Palletise { .. }
        | JobKind::Tend { .. }
        | JobKind::CleanFloor { .. } => PREDICTABLE_SHARE.value,
        JobKind::Inspect { .. } => SUPPORT_SHARE.value,
        JobKind::HumanOnly { .. } => 0.0,
    }
}

/// Share of all minutes that can move to machines, weighted by minutes. 0 when
/// the brief names no work at all.
pub fn total_share(jobs: &[Job], assignments: &[Assignment]) -> f64 {
    let all: f64 = jobs.iter().map(|j| j.labour_min_per_shift).sum();
    if all <= 0.0 {
        return 0.0;
    }
    jobs.iter()
        .map(|j| j.labour_min_per_shift * share_of(j, assignments))
        .sum::<f64>()
        / all
}

fn share_of(job: &Job, assignments: &[Assignment]) -> f64 {
    assignments
        .iter()
        .find(|a| a.job_id == job.id)
        .map_or(0.0, |a| a.automatable)
}

/// The work people keep: whole jobs, and what is left of the shared ones.
pub fn stays_human(jobs: &[Job], assignments: &[Assignment]) -> Vec<HumanTask> {
    jobs.iter()
        .map(|j| {
            let share = share_of(j, assignments);
            let (label, reason) = match &j.kind {
                JobKind::HumanOnly { reason } => (j.label.clone(), reason.clone()),
                _ if share <= 0.0 => (
                    j.label.clone(),
                    "No robot passed every check for this job, so people keep doing it for now."
                        .to_string(),
                ),
                JobKind::Inspect { .. } => (
                    format!("{}: the rest", j.label),
                    "A person decides about the doubtful ones the camera points out.".to_string(),
                ),
                _ => (
                    format!("{}: the rest", j.label),
                    "Somebody clears jams, handles odd items and steps in when the robot stops."
                        .to_string(),
                ),
            };
            HumanTask {
                label,
                reason,
                labour_min_per_shift: j.labour_min_per_shift * (1.0 - share),
            }
        })
        .collect()
}
