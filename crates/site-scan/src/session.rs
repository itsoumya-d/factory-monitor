//! The owner checks the sizes the scan worked out.
//!
//! A camera scan gets shape right and size wrong: everything comes out too big or
//! too small by one common factor. Two lengths from a tape fix that factor. Only
//! [`ScanSession::finalise`] can make a [`ConfirmedLayout`], and the planner takes
//! nothing else, so no robot is ever planned on sizes nobody checked.

use crate::math::normal_cdf;
use crate::measure::{local_sigma_m, measure, put_back, rescale};
use crate::types::{Layout, MeasureKind, MeasureStatus, Measurement};

/// Error of a tape or laser reading, one standard deviation.
const TAPE_SIGMA_M: f64 = 0.01;
/// "Looks right" from someone who knows the place, relative.
const EYE_SIGMA: f64 = 0.05;
/// Tape readings needed before anything may be planned.
const NEED_TAPED: usize = 2;
/// Largest share of the floor that may stay unseen.
const MAX_UNKNOWN_SHARE: f64 = 0.25;
/// A reading is disputed when it is off by more than both of these.
const DISPUTE_SIGMAS: f64 = 4.0;
const DISPUTE_SHARE: f64 = 0.08;
/// A size is worth asking about when the chance that it is really on the other
/// side of a robot's limit is at least this.
const ASK_CHANCE: f64 = 0.05;
/// Two typed values this close are the same reading.
const SAME_READING_M: f64 = 0.02;

/// What the owner says about one size.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Answer {
    /// Judged by eye. Weak evidence.
    LooksRight,
    /// Measured with a tape or laser, metres.
    Measured(f64),
}

/// A size worth the owner's time.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Question {
    pub measurement_id: String,
    pub prompt: String,
    pub why: String,
    /// 0 to 1, higher first.
    pub urgency: f64,
}

/// Why the layout can't be used yet.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "kind"))]
pub enum Blocker {
    /// Too few lengths were measured with a tape.
    NeedMoreLengths { have: usize, need: usize },
    /// This reading does not fit the scan and the other readings.
    Disagreement {
        measurement_id: String,
        said_m: f64,
        expected_m: f64,
    },
    /// The readings agree with each other but not at all with the cameras, as when
    /// feet are typed for metres. `scale` is what they would stretch the scan by.
    UnlikelyScale { scale: f64 },
    /// Too much floor was never seen.
    TooMuchUnknown {
        unknown_m2: f64,
        share: f64,
        limit: f64,
    },
}

impl std::fmt::Display for Blocker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedMoreLengths { have, need } => write!(
                f,
                "Please measure {} more with a tape. The scan alone can't set the size.",
                match need.saturating_sub(*have) {
                    1 => "one length".to_owned(),
                    n => format!("{n} lengths"),
                }
            ),
            Self::Disagreement {
                said_m, expected_m, ..
            } => write!(
                f,
                "You gave {said_m:.2} metres, but the other sizes point to {expected_m:.2} metres. Please measure it again."
            ),
            Self::UnlikelyScale { scale } => write!(
                f,
                "Your sizes are {scale:.1} times what the cameras saw. Please check that you typed metres, not feet."
            ),
            Self::TooMuchUnknown { share, limit, .. } => write!(
                f,
                "No camera saw {:.0} percent of the floor. The limit is {:.0} percent. Please scan the hidden parts.",
                share * 100.0,
                limit * 100.0
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SessionError {
    /// No size has this id.
    UnknownMeasurement(String),
    /// A length must be a positive number of metres.
    NotALength(f64),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownMeasurement(id) => write!(f, "There is no size called {id}."),
            Self::NotALength(v) => write!(f, "{v} is not a length in metres."),
        }
    }
}

impl std::error::Error for SessionError {}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Given {
    id: String,
    answer: Answer,
    /// What was on screen when the owner answered.
    shown_m: f64,
    /// Typed again unchanged after we disputed it.
    insisted: bool,
}

/// One tape reading set against the scan.
#[derive(Debug, Clone, Copy)]
struct Reading {
    given: usize,
    scan_m: f64,
    said_m: f64,
    sigma_m: f64,
}

impl Reading {
    /// Off by more than chance and more than a rounding, given a scale.
    fn disputes(&self, scale: f64, scale_sigma: f64) -> bool {
        let expected = scale * self.scan_m;
        let off = (self.said_m - expected).abs();
        off > DISPUTE_SIGMAS * self.sigma_m.hypot(scale_sigma * self.scan_m)
            && off > DISPUTE_SHARE * expected
    }
}

struct Fit {
    scale: f64,
    sigma: f64,
    /// Tape readings that agree with the scale.
    agreed: usize,
    /// Index into `given`, and the size the rest points to.
    disputed: Vec<(usize, f64)>,
}

/// Best scale for pairs of (scan, said, sigma), in the least-squares sense.
fn best_scale(pairs: impl Iterator<Item = (f64, f64, f64)>) -> (f64, f64) {
    let (mut num, mut den) = (0.0, 0.0);
    for (scan, said, sigma) in pairs {
        let w = 1.0 / (sigma * sigma);
        num += w * scan * said;
        den += w * scan * scan;
    }
    (num / den, 1.0 / den.sqrt())
}

/// A scan waiting for the owner's answers. It can be stored and picked up later.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ScanSession {
    scan: Layout,
    prior_scale_sigma: f64,
    given: Vec<Given>,
}

impl ScanSession {
    /// `prior_scale_sigma` is how far off the scan's scale may be before anyone
    /// checks it, relative. 0.15 fits learned depth on a good day.
    pub fn new(layout: Layout, prior_scale_sigma: f64) -> Self {
        Self {
            scan: layout,
            prior_scale_sigma: if prior_scale_sigma.is_finite() {
                prior_scale_sigma.clamp(1e-3, 1.0)
            } else {
                1.0
            },
            given: Vec::new(),
        }
    }

    /// Takes one answer. A new answer for the same size replaces the old one.
    ///
    /// Typing the same gap or door width again after it was disputed keeps it: the
    /// scan can be wrong in one place, and the owner stands in front of it.
    pub fn answer(&mut self, id: &str, answer: Answer) -> Result<(), SessionError> {
        if let Answer::Measured(v) = answer
            && !(v.is_finite() && v > 0.0)
        {
            return Err(SessionError::NotALength(v));
        }
        let fit = self.fit();
        let now = self.sizes(&fit);
        let shown = now
            .iter()
            .find(|m| m.id == id)
            .ok_or_else(|| SessionError::UnknownMeasurement(id.to_owned()))?;
        let own_width = matches!(shown.kind, MeasureKind::GapWidth | MeasureKind::DoorWidth);
        let same_again = |g: &Given| match (g.answer, answer) {
            (Answer::Measured(old), Answer::Measured(new)) => (old - new).abs() <= SAME_READING_M,
            _ => false,
        };
        let insisted = own_width
            && fit
                .disputed
                .iter()
                .filter_map(|(i, _)| self.given.get(*i))
                .any(|g| g.id == id && same_again(g));
        let given = Given {
            id: id.to_owned(),
            answer,
            shown_m: shown.value_m,
            insisted,
        };
        self.given.retain(|g| g.id != id);
        self.given.push(given);
        Ok(())
    }

    /// Forgets the answer for one size.
    pub fn clear_answer(&mut self, id: &str) {
        self.given.retain(|g| g.id != id);
    }

    /// Tape readings, with the scan's own value beside each.
    fn readings(&self) -> Vec<Reading> {
        let local = local_sigma_m(&self.scan);
        let sizes = measure(&self.scan, 0.0);
        self.given
            .iter()
            .enumerate()
            .filter_map(|(given, g)| match g.answer {
                // A stored session may have been edited by hand, so check again.
                Answer::Measured(said_m) if said_m.is_finite() && said_m > 0.0 => {
                    let scan_m = sizes.iter().find(|m| m.id == g.id)?.value_m;
                    (scan_m > 0.0).then(|| Reading {
                        given,
                        scan_m,
                        said_m,
                        sigma_m: TAPE_SIGMA_M.hypot(local * said_m / scan_m),
                    })
                }
                _ => None,
            })
            .collect()
    }

    /// Finds the one scale that most readings share, then sets the rest against it.
    fn fit(&self) -> Fit {
        let prior = (1.0, 1.0, self.prior_scale_sigma);
        let readings = self.readings();
        let pair = |r: &Reading| (r.scan_m, r.said_m, r.sigma_m);
        // Let each reading propose a scale and see who agrees with it.
        let camps: Vec<(Vec<usize>, f64)> = readings
            .iter()
            .map(|r| {
                let (s, sigma) = best_scale(std::iter::once(pair(r)));
                let members = (0..readings.len())
                    .filter(|&i| !readings[i].disputes(s, sigma))
                    .collect();
                (members, ((s - 1.0) / self.prior_scale_sigma).powi(2))
            })
            .collect();
        let best = camps
            .iter()
            .min_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.1.total_cmp(&b.1)));
        let Some((members, distance)) = best else {
            let eye = self.given.iter().filter_map(|g| self.by_eye(g));
            let (scale, sigma) = best_scale(eye.take(1).chain(std::iter::once(prior)));
            return Fit {
                scale,
                sigma,
                agreed: 0,
                disputed: Vec::new(),
            };
        };
        // Once two tape readings agree, a judgement by eye adds nothing.
        let eye = self.given.iter().filter_map(|g| self.by_eye(g));
        let eye = eye.take(if members.len() < NEED_TAPED { 1 } else { 0 });
        let (scale, sigma) = best_scale(
            members
                .iter()
                .map(|&i| pair(&readings[i]))
                .chain(eye)
                .chain(std::iter::once(prior)),
        );
        let mut disputed: Vec<(usize, f64)> = (0..readings.len())
            .filter(|i| !members.contains(i))
            .map(|i| (readings[i].given, scale * readings[i].scan_m))
            .collect();
        // An equally large camp that the cameras find about as likely: we can't
        // tell which side is wrong, so both must be measured again.
        let rival = camps.iter().find(|(m, d)| {
            m.len() == members.len()
                && (d - distance).abs() < 4.0
                && !m.iter().any(|i| members.contains(i))
        });
        if let Some((others, _)) = rival {
            let (s, _) = best_scale(others.iter().map(|&i| pair(&readings[i])));
            disputed.extend(
                members
                    .iter()
                    .map(|&i| (readings[i].given, s * readings[i].scan_m)),
            );
        }
        disputed.sort_by_key(|d| d.0);
        Fit {
            scale,
            sigma,
            agreed: members.len(),
            disputed,
        }
    }

    /// Several "looks right" answers share one eye, so at most one is ever used.
    fn by_eye(&self, g: &Given) -> Option<(f64, f64, f64)> {
        if g.answer != Answer::LooksRight || g.shown_m <= 0.0 || !g.shown_m.is_finite() {
            return None;
        }
        let scan = measure(&self.scan, 0.0)
            .into_iter()
            .find(|m| m.id == g.id)?
            .value_m;
        Some((scan, g.shown_m, EYE_SIGMA * g.shown_m))
    }

    fn sizes(&self, fit: &Fit) -> Vec<Measurement> {
        let mut sizes = measure(&rescale(&self.scan, fit.scale), fit.sigma / fit.scale);
        let raw = measure(&self.scan, 0.0);
        for (m, scan) in sizes.iter_mut().zip(&raw) {
            let scan_value_m = scan.value_m;
            if fit.agreed > 0 {
                m.status = MeasureStatus::Rescaled { scan_value_m };
            }
            let Some((i, g)) = self.given.iter().enumerate().find(|(_, g)| g.id == m.id) else {
                continue;
            };
            let disputed = fit.disputed.iter().any(|d| d.0 == i);
            match g.answer {
                Answer::LooksRight if (m.value_m / g.shown_m - 1.0).abs() <= EYE_SIGMA => {
                    m.status = MeasureStatus::Confirmed;
                }
                Answer::Measured(said) if !disputed || g.insisted => {
                    // Where the owner insists on more room than the scan saw, the
                    // spread reaches down to the scan's own value.
                    m.sigma_m = if disputed && said > m.value_m {
                        (said - m.value_m) / 2.0
                    } else {
                        TAPE_SIGMA_M
                    };
                    m.value_m = said;
                    m.status = MeasureStatus::Corrected { scan_value_m };
                }
                _ => {}
            }
        }
        sizes
    }

    /// All sizes as they stand after the answers so far.
    pub fn measurements(&self) -> Vec<Measurement> {
        self.sizes(&self.fit())
    }

    /// The map as it stands after the answers so far. For showing, not planning.
    pub fn layout(&self) -> Layout {
        let fit = self.fit();
        self.layout_with(&fit, &self.sizes(&fit))
    }

    fn layout_with(&self, fit: &Fit, sizes: &[Measurement]) -> Layout {
        let mut out = rescale(&self.scan, fit.scale);
        for m in sizes {
            if matches!(m.status, MeasureStatus::Corrected { .. }) {
                put_back(&mut out, m);
            }
        }
        out
    }

    /// What to ask next, most urgent first. `thresholds_m` are the widths and
    /// heights at which a robot choice would change.
    ///
    /// Until two lengths are taped only those are asked for, because they usually
    /// settle most of the rest. Sizes that would change nothing are never asked.
    pub fn questions(&self, thresholds_m: &[f64]) -> Vec<Question> {
        let fit = self.fit();
        let sizes = self.sizes(&fit);
        let mut out: Vec<Question> = fit
            .disputed
            .iter()
            .filter_map(|(i, expected)| {
                let g = self.given.get(*i).filter(|g| !g.insisted)?;
                let m = sizes.iter().find(|m| m.id == g.id)?;
                Some(Question {
                    measurement_id: g.id.clone(),
                    prompt: format!("Please measure this again. {}", ask(m)),
                    why: format!(
                        "Your number does not fit the other sizes. They point to {expected:.2} metres."
                    ),
                    urgency: 1.0,
                })
            })
            .collect();
        let missing = NEED_TAPED.saturating_sub(fit.agreed);
        if missing > 0 {
            out.extend(self.scale_questions(&sizes, missing));
            return out;
        }
        let mut close: Vec<Question> = sizes
            .iter()
            .filter(|m| {
                matches!(
                    m.kind,
                    MeasureKind::GapWidth | MeasureKind::DoorWidth | MeasureKind::CeilingHeight
                ) && !self.given.iter().any(|g| g.id == m.id)
            })
            .filter_map(|m| {
                let chance = |t: f64| normal_cdf(-(m.value_m - t).abs() / m.sigma_m);
                let limit = thresholds_m
                    .iter()
                    .copied()
                    .max_by(|a, b| chance(*a).total_cmp(&chance(*b)))?;
                (chance(limit) >= ASK_CHANCE).then(|| Question {
                    measurement_id: m.id.clone(),
                    prompt: ask(m),
                    why: format!(
                        "A robot choice changes at {limit:.2} metres, and the scan can't tell which side this is on."
                    ),
                    urgency: 2.0 * chance(limit),
                })
            })
            .collect();
        close.sort_by(|a, b| b.urgency.total_cmp(&a.urgency));
        out.extend(close);
        out
    }

    /// The longest sizes in clearly different directions: a long length pins the
    /// scale best, and two directions expose a stretched scan.
    fn scale_questions(&self, sizes: &[Measurement], count: usize) -> Vec<Question> {
        let direction = |m: &Measurement| {
            let d = crate::math::sub(m.line[1], m.line[0]);
            crate::math::unit(d).unwrap_or_default()
        };
        let mut taken: Vec<[f64; 3]> = sizes
            .iter()
            .filter(|m| matches!(m.status, MeasureStatus::Corrected { .. }))
            .map(direction)
            .collect();
        let mut open: Vec<&Measurement> = sizes
            .iter()
            .filter(|m| !self.given.iter().any(|g| g.id == m.id))
            .collect();
        open.sort_by(|a, b| b.value_m.total_cmp(&a.value_m));
        let mut out = Vec::new();
        for _ in 0..count {
            let fresh = |m: &&Measurement| {
                taken.iter().all(|t| {
                    crate::math::dot(*t, direction(m)).abs() < std::f64::consts::FRAC_1_SQRT_2
                })
            };
            let Some(i) = open
                .iter()
                .position(fresh)
                .or((!open.is_empty()).then_some(0))
            else {
                break;
            };
            let m = open.remove(i);
            taken.push(direction(m));
            out.push(Question {
                measurement_id: m.id.clone(),
                prompt: ask(m),
                why: "This sets the scale of the whole map.".into(),
                urgency: 1.0,
            });
        }
        out
    }

    /// Leave-one-out error: each taped length is predicted from the others, and the
    /// typical miss is returned as a share of the length. `None` with fewer than two.
    /// This is the honest answer to "how far off is the scan", but only for the kind
    /// of size that was taped. Two hall lengths say little about a single gap.
    pub fn holdout_error(&self) -> Option<f64> {
        let readings = self.readings();
        let fit = self.fit();
        let trusted = |r: &Reading| !fit.disputed.iter().any(|d| d.0 == r.given);
        let misses: Vec<f64> = readings
            .iter()
            .filter_map(|r| {
                let others: Vec<_> = readings
                    .iter()
                    .filter(|o| o.given != r.given && trusted(o))
                    .map(|o| (o.scan_m, o.said_m, o.sigma_m))
                    .collect();
                (!others.is_empty()).then(|| {
                    let (s, _) = best_scale(others.into_iter());
                    (s * r.scan_m / r.said_m - 1.0).powi(2)
                })
            })
            .collect();
        (misses.len() >= 2).then(|| (misses.iter().sum::<f64>() / misses.len() as f64).sqrt())
    }

    /// Turns the answers into a layout robots may be planned on, or says what is
    /// still in the way.
    pub fn finalise(&self) -> Result<ConfirmedLayout, Vec<Blocker>> {
        let fit = self.fit();
        let mut blockers = Vec::new();
        if fit.agreed < NEED_TAPED {
            blockers.push(Blocker::NeedMoreLengths {
                have: fit.agreed,
                need: NEED_TAPED,
            });
        }
        for (i, expected_m) in &fit.disputed {
            if let Some(g) = self.given.get(*i)
                && let Answer::Measured(said_m) = g.answer
                && !g.insisted
            {
                blockers.push(Blocker::Disagreement {
                    measurement_id: g.id.clone(),
                    said_m,
                    expected_m: *expected_m,
                });
            }
        }
        if fit.agreed > 0 && (fit.scale - 1.0).abs() > DISPUTE_SIGMAS * self.prior_scale_sigma {
            blockers.push(Blocker::UnlikelyScale { scale: fit.scale });
        }
        let sizes = self.sizes(&fit);
        let layout = self.layout_with(&fit, &sizes);
        let share = layout.unknown_share();
        if share > MAX_UNKNOWN_SHARE {
            blockers.push(Blocker::TooMuchUnknown {
                unknown_m2: layout.unknown_area_m2(),
                share,
                limit: MAX_UNKNOWN_SHARE,
            });
        }
        if !blockers.is_empty() {
            return Err(blockers);
        }
        Ok(ConfirmedLayout {
            layout,
            measurements: sizes,
            scale: fit.scale,
            holdout_error: self.holdout_error(),
        })
    }
}

/// The question itself, with what the scan says, in words that can be read aloud.
fn ask(m: &Measurement) -> String {
    let what = m.label.split_once(" of ").map_or(m.label.as_str(), |p| p.1);
    let question = match m.kind {
        MeasureKind::RoomLength => "How long is the hall, wall to wall?".to_owned(),
        MeasureKind::RoomWidth => "How wide is the hall, wall to wall?".to_owned(),
        MeasureKind::CeilingHeight => {
            "How high is the lowest beam, duct or light under the roof?".to_owned()
        }
        MeasureKind::StationLength => format!("How long is this: {what}?"),
        MeasureKind::StationWidth | MeasureKind::DoorWidth => format!("How wide is this: {what}?"),
        MeasureKind::StationHeight => format!("How high is this: {what}?"),
        MeasureKind::GapWidth => format!("How wide is this at its narrowest: {}?", m.label),
    };
    format!(
        "{question} The scan says {:.2} metres, give or take {:.0} centimetres.",
        m.value_m,
        m.sigma_m * 100.0
    )
}

/// A layout whose scale the owner has checked. The fields are private and there is
/// no constructor: [`ScanSession::finalise`] is the only way to get one.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ConfirmedLayout {
    layout: Layout,
    measurements: Vec<Measurement>,
    scale: f64,
    holdout_error: Option<f64>,
}

impl ConfirmedLayout {
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn measurements(&self) -> &[Measurement] {
        &self.measurements
    }

    /// Factor the scan was multiplied by.
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// See [`ScanSession::holdout_error`].
    pub fn holdout_error(&self) -> Option<f64> {
        self.holdout_error
    }

    fn lower(&self, id: &str) -> Option<f64> {
        let m = self.measurements.iter().find(|m| m.id == id)?;
        Some((m.value_m - 2.0 * m.sigma_m).max(0.0))
    }

    /// Width a robot may count on in this gap: two standard deviations below the
    /// best value. `None` when there is no such gap.
    pub fn gap_width_lower(&self, gap_id: &str) -> Option<f64> {
        self.lower(&format!("gap:{gap_id}:width"))
    }

    /// The same for a door.
    pub fn door_width_lower(&self, door_id: &str) -> Option<f64> {
        self.lower(&format!("door:{door_id}:width"))
    }

    /// Clear height a robot may count on. `None` when the scan saw no roof.
    pub fn ceiling_lower(&self) -> Option<f64> {
        self.lower("room:ceiling")
    }
}
