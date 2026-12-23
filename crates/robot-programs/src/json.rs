//! Reads a program out of the text that Claude sends back.

use std::fmt;

use serde_json::Value;
use serde_json::error::Category;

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
    /// Not JSON, or something stands around it.
    Invalid {
        line: usize,
        column: usize,
        why: String,
    },
    /// Good JSON that is not a [`Plan`]: a field is missing, not known or of the
    /// wrong kind.
    WrongFields {
        /// Step with the mistake, counted from 0.
        step: Option<usize>,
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
                "The answer is not JSON. Line {line}, column {column}: {why}. Send one JSON object and nothing else, with only the fields in the briefing."
            ),
            Self::WrongFields { step, why } => {
                let place = step.map_or(String::new(), |s| format!("Step {s}, counted from 0: "));
                write!(
                    f,
                    "The answer is JSON, but not a program yet. {place}{why} Send the whole object again."
                )
            }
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
        let why = why.split(" at line ").next().unwrap_or(&why).to_string();
        if e.classify() != Category::Data {
            return PlanJsonError::Invalid {
                line: e.line(),
                column: e.column(),
                why,
            };
        }
        let found = serde_json::from_str(text).ok().and_then(|v| mistake(&v));
        let (step, why) = found.unwrap_or((None, format!("{why}.")));
        PlanJsonError::WrongFields { step, why }
    })
}

/// Name of a field, what has to stand in it, and whether it may be left out.
type Field = (&'static str, Kind, bool);

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Number,
    Count,
    List,
}

impl Kind {
    fn holds(self, v: &Value) -> bool {
        match self {
            Self::Text => v.is_string(),
            Self::Number => v.is_number(),
            Self::Count => v.as_u64().is_some_and(|n| u32::try_from(n).is_ok()),
            Self::List => v.is_array(),
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::Text => "text in quotes",
            Self::Number => "a number",
            Self::Count => "a whole number, 0 or more",
            Self::List => "a list in square brackets",
        }
    }
}

const PLAN: &[Field] = &[
    ("id", Kind::Text, false),
    ("job_id", Kind::Text, false),
    ("robot_id", Kind::Text, false),
    ("units", Kind::Count, false),
    ("steps", Kind::List, false),
    ("charge_below", Kind::Number, true),
    ("charge_until", Kind::Number, true),
];

/// What `do` may be, and the other fields of such a step.
const STEPS: &[(&str, &[Field])] = &[
    (
        "go_to",
        &[
            ("station", Kind::Text, false),
            ("max_speed_m_s", Kind::Number, true),
        ],
    ),
    ("load", &[("seconds", Kind::Number, false)]),
    ("unload", &[("seconds", Kind::Number, false)]),
    (
        "pick",
        &[
            ("station", Kind::Text, false),
            ("height_m", Kind::Number, false),
        ],
    ),
    ("place_on_pallet", &[("station", Kind::Text, false)]),
    (
        "place_at",
        &[
            ("station", Kind::Text, false),
            ("height_m", Kind::Number, false),
        ],
    ),
    (
        "wait_for",
        &[
            ("signal", Kind::Text, false),
            ("timeout_s", Kind::Number, false),
        ],
    ),
    ("wait", &[("seconds", Kind::Number, false)]),
];

/// The first mistake in a program that the strict reader has refused, and the step
/// it is in. The strict reader decides. This only finds words for it.
fn mistake(v: &Value) -> Option<(Option<usize>, String)> {
    if let Some(why) = wrong_field(v, PLAN, None) {
        return Some((None, why));
    }
    let steps = v.get("steps")?.as_array()?.iter().enumerate();
    steps.into_iter().find_map(|(i, step)| {
        let names = || STEPS.iter().map(|s| s.0).collect::<Vec<_>>().join(", ");
        let why = match step.get("do") {
            None if step.is_object() => {
                format!("The field \"do\" is missing. It is one of: {}.", names())
            }
            None => "A step is one object in curly brackets.".to_string(),
            Some(kind) => match STEPS.iter().find(|s| kind == s.0) {
                Some((name, fields)) => wrong_field(step, fields, Some(name))?,
                None => format!("There is no step {kind}. \"do\" is one of: {}.", names()),
            },
        };
        Some((Some(i), why))
    })
}

fn wrong_field(v: &Value, fields: &[Field], step: Option<&str>) -> Option<String> {
    let Some(object) = v.as_object() else {
        return Some("It has to be one object in curly brackets.".to_string());
    };
    let of = step.map_or(String::new(), |s| format!(" of {s:?}"));
    for (name, kind, may_miss) in fields {
        match object.get(*name) {
            None if !may_miss => {
                return Some(format!(
                    "The field {name:?}{of} is missing. It has to be {}.",
                    kind.words()
                ));
            }
            Some(v) if !(kind.holds(v) || *may_miss && v.is_null()) => {
                return Some(format!(
                    "The field {name:?}{of} is {v} and has to be {}.",
                    kind.words()
                ));
            }
            _ => {}
        }
    }
    let known = |k: &str| fields.iter().any(|f| f.0 == k) || step.is_some() && k == "do";
    let odd = object.keys().find(|k| !known(k))?;
    let names: Vec<&str> = fields.iter().map(|f| f.0).collect();
    Some(format!(
        "There is no field {odd:?}{of}. Use only: {}.",
        names.join(", ")
    ))
}
