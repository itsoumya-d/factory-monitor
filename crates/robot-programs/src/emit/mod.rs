//! Turns a checked program into the formats that robots and fleet managers read.
//!
//! Every file says on top that it is a simulated draft. None of them has run on
//! a robot, in Nav2 or in a robot maker's simulator.

mod nav2;
mod urscript;
mod vda5050;

use std::fmt;

pub use nav2::{CUSTOM_NODES, STANDARD_NODES, nav2_tree};
pub use urscript::{URSCRIPT_CALLS, urscript};
pub use vda5050::vda5050_order;

use crate::check::{check, has_errors};
use crate::context::World;
use crate::types::{Finding, Plan};

/// First words of every exported file.
pub const DRAFT: &str = "SIMULATED DRAFT. This program has not run on a robot. A trained person must check it, try it slowly and release it.";

/// Why a program cannot be exported in a format.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "kind"))]
pub enum EmitError {
    /// The checks still find mistakes. Those are for the writer to fix.
    HasErrors { findings: Vec<Finding> },
    /// The format is for another kind of robot.
    WrongRobot { robot_id: String, needs: String },
    /// The format has no word for a step. Steps are counted from 0.
    NoSuchStep { step: usize, why: String },
}

impl fmt::Display for EmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HasErrors { findings } => {
                write!(
                    f,
                    "The program still has {} findings, so it is not exported.",
                    findings.len()
                )?;
                match findings.first() {
                    Some(first) => write!(f, " The first: {}", first.message),
                    None => Ok(()),
                }
            }
            Self::WrongRobot { robot_id, needs } => {
                write!(f, "This format is for {needs}, and {robot_id} is not one.")
            }
            Self::NoSuchStep { step, why } => {
                write!(
                    f,
                    "Step {step} cannot be exported. Steps are counted from 0. {why}"
                )
            }
        }
    }
}

impl std::error::Error for EmitError {}

/// Lets only a program through that the checks find no mistake in.
fn checked(plan: &Plan, world: &World) -> Result<(), EmitError> {
    let mut findings = check(plan, world);
    if has_errors(&findings) {
        findings.retain(|f| f.severity == crate::types::Severity::Error);
        return Err(EmitError::HasErrors { findings });
    }
    Ok(())
}

/// One line of text without anything that could end a comment early.
fn comment(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .replace("--", "- ")
}
