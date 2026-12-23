//! Reads a program out of the text that Claude sends back.

use std::fmt;

use crate::types::Plan;

/// Longest text that is read, in bytes. A full program of 40 steps needs about
/// 5,000.
pub const LONGEST_TEXT: usize = 32 * 1024;

/// Why a text is not a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanJsonError {
    TooLong {
        bytes: usize,
    },
    /// Not JSON, or not the shape of a [`Plan`].
    Invalid {
        line: usize,
        column: usize,
        why: String,
    },
}

impl fmt::Display for PlanJsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong { bytes } => write!(
                f,
                "The answer is {bytes} bytes long and may have {LONGEST_TEXT}. Send one JSON object and nothing else."
            ),
            Self::Invalid { line, column, why } => write!(
                f,
                "The answer is not a program in JSON. Line {line}, column {column}: {why}. Send one JSON object and nothing else, with only the fields in the briefing."
            ),
        }
    }
}

impl std::error::Error for PlanJsonError {}

/// Reads one program. Strict on purpose: a field that is not known may be a step
/// that somebody believes the robot carries out.
///
/// # Errors
/// When the text is too long, has anything around the JSON object, misses a
/// field or has one that is not known.
pub fn plan_from_json(text: &str) -> Result<Plan, PlanJsonError> {
    if text.len() > LONGEST_TEXT {
        return Err(PlanJsonError::TooLong { bytes: text.len() });
    }
    serde_json::from_str(text).map_err(|e| {
        let why = e.to_string();
        // serde_json adds the position, which has its own fields here.
        let why = why.split(" at line ").next().unwrap_or(&why);
        PlanJsonError::Invalid {
            line: e.line(),
            column: e.column(),
            why: why.to_string(),
        }
    })
}
