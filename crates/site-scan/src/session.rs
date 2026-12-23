//! The owner checks the sizes the scan worked out.
//!
//! A camera scan gets shape right and size wrong: everything comes out too big or
//! too small by one common factor. Two lengths from a tape fix that factor. Only
//! [`ScanSession::finalise`] can make a [`ConfirmedLayout`], and the planner takes
//! nothing else, so no robot is ever planned on sizes nobody checked.

use std::collections::{BTreeMap, BTreeSet};

use crate::math::normal_cdf;
use crate::measure::{measure, put_back, rescale};
use crate::types::{Layout, MeasureKind, MeasureStatus, Measurement};

/// Error of a tape or laser reading, one standard deviation.
pub(crate) const TAPE_SIGMA_M: f64 = 0.01;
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
/// A size read from marks counts as a tape reading only when the marks give it at
/// least this well, relative. A vaguer one would agree with almost any number.
pub(crate) const MAX_CHECK_SIGMA: f64 = 0.05;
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
    /// This length was taped before the photo was marked, and the map was built on it.
    AlreadyTaped(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownMeasurement(id) => write!(f, "There is no size called {id}."),
            Self::NotALength(v) => write!(f, "{v} is not a length in metres."),
            Self::AlreadyTaped(id) => write!(
                f,
                "The size {id} was measured before the photo was marked. To change it, mark the photo again."
            ),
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

/// What is known about a size that was read from marked photos.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct SizeNote {
    /// Its own error before any answer, one standard deviation.
    pub(crate) sigma_m: f64,
    pub(crate) photos: BTreeSet<String>,
}

/// What a session knows from the start when its map was read from marked photos.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct Marked {
    pub(crate) sizes: BTreeMap<String, SizeNote>,
    /// Lengths the owner taped before marking. The first is the longest one on the
    /// floor. It stands for all of them as one tape reading, because the map was
    /// built to agree with them.
    pub(crate) taped: Vec<Measurement>,
}

/// One tape reading set against the scan.
#[derive(Debug, Clone, Copy)]
struct Reading {
    /// Index into the answers. `None` for the length the map was built on.
    given: Option<usize>,
    scan_m: f64,
    said_m: f64,
    sigma_m: f64,
    /// Well enough known in the scan to count as a check.
    sharp: bool,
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
    /// Tape readings that agree with the scale and are sharp enough to tell.
    agreed: usize,
    /// The answers that agree, sharp or not.
    trusted: Vec<usize>,
    /// [`Reading::given`], and the size the rest points to.
    disputed: Vec<(Option<usize>, f64)>,
}

/// A length still to be taped to check one marked photo.
#[derive(Debug, Clone, Copy)]
struct Check<'a> {
    photo: &'a str,
    /// Along x (0) or y (1) of the floor. `None` when the photo shows only heights.
    axis: Option<usize>,
}

/// Whether a size lies on the floor and far enough along an axis to show that the
/// map is stretched that way. A diagonal does for both.
fn runs_along(m: &Measurement, axis: usize) -> bool {
    crate::math::unit(crate::math::sub(m.line[1], m.line[0])).is_some_and(|d| d[axis].abs() >= 0.5)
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
    /// Only for maps read from marked photos.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    marked: Option<Marked>,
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
            marked: None,
        }
    }

    /// A session on a map read from marked photos, see [`crate::marks`].
    ///
    /// Three things differ from a depth scan. Every size has its own error instead of
    /// one grid cell for all. The taped marks on the floor already are one tape
    /// reading, so each photo needs one more along each direction of its floor. And the
    /// cameras have no say of their own about the scale, since it was typed in: when
    /// the new reading clashes with the old, both are named.
    pub(crate) fn from_marked(layout: Layout, marked: Marked) -> Self {
        Self {
            marked: Some(marked),
            ..Self::new(layout, 1.0)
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
        if self.taped().iter().any(|m| m.id == id) {
            return Err(SessionError::AlreadyTaped(id.to_owned()));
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
                .filter_map(|(i, _)| self.given.get((*i)?))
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

    /// Lengths taped before the photos were marked. Empty for other scans.
    fn taped(&self) -> &[Measurement] {
        self.marked.as_ref().map_or(&[], |m| &m.taped)
    }

    /// Every size when the scan is stretched by `scale`, known to `scale_sigma`.
    fn stretched(&self, scale: f64, scale_sigma: f64) -> Vec<Measurement> {
        let mut out = measure(&rescale(&self.scan, scale), scale_sigma);
        if let Some(marked) = &self.marked {
            for m in &mut out {
                if let Some(note) = marked.sizes.get(&m.id) {
                    m.sigma_m = (scale_sigma * m.value_m).hypot(scale * note.sigma_m);
                }
            }
            out.retain(|m| marked.taped.iter().all(|t| t.id != m.id));
        }
        out
    }

    /// Tape readings, with the scan's own value beside each.
    fn readings(&self) -> Vec<Reading> {
        let sizes = self.stretched(1.0, 0.0);
        let base = self.taped().first().map(|m| Reading {
            given: None,
            scan_m: m.value_m,
            said_m: m.value_m,
            sigma_m: TAPE_SIGMA_M,
            sharp: true,
        });
        let answers = self
            .given
            .iter()
            .enumerate()
            .filter_map(|(given, g)| match g.answer {
                // A stored session may have been edited by hand, so check again.
                Answer::Measured(said_m) if said_m.is_finite() && said_m > 0.0 => {
                    let m = sizes.iter().find(|m| m.id == g.id)?;
                    (m.value_m > 0.0).then(|| Reading {
                        given: Some(given),
                        scan_m: m.value_m,
                        said_m,
                        sigma_m: TAPE_SIGMA_M.hypot(m.sigma_m * said_m / m.value_m),
                        sharp: self.sharp(m),
                    })
                }
                _ => None,
            });
        base.into_iter().chain(answers).collect()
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
                trusted: Vec::new(),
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
        // Two readings that differ by more than chance, but too little to dispute,
        // leave the scale in doubt by about as much as they differ.
        let worse = match members.len() {
            n @ 2.. if self.marked.is_some() => {
                let miss = |r: &Reading| ((r.said_m - scale * r.scan_m) / r.sigma_m).powi(2);
                let chi2: f64 = members.iter().map(|&i| miss(&readings[i])).sum();
                (chi2 / (n - 1) as f64).sqrt().max(1.0)
            }
            _ => 1.0,
        };
        let sigma = worse * sigma;
        let mut disputed: Vec<(Option<usize>, f64)> = (0..readings.len())
            .filter(|i| !members.contains(i))
            .map(|i| (readings[i].given, scale * readings[i].scan_m))
            .collect();
        // An equally large camp that the cameras find about as likely: we can't
        // tell which side is wrong, so both must be measured again. Marked photos
        // have their scale from a tape alone, so there the cameras can't help at all.
        let rival = camps.iter().find(|(m, d)| {
            m.len() == members.len()
                && (self.marked.is_some() || (d - distance).abs() < 4.0)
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
            agreed: members.iter().filter(|&&i| readings[i].sharp).count(),
            trusted: members.iter().filter_map(|&i| readings[i].given).collect(),
            disputed,
        }
    }

    /// Several "looks right" answers share one eye, so at most one is ever used.
    fn by_eye(&self, g: &Given) -> Option<(f64, f64, f64)> {
        if g.answer != Answer::LooksRight || g.shown_m <= 0.0 || !g.shown_m.is_finite() {
            return None;
        }
        let scan = self
            .stretched(1.0, 0.0)
            .into_iter()
            .find(|m| m.id == g.id)?
            .value_m;
        Some((scan, g.shown_m, EYE_SIGMA * g.shown_m))
    }

    fn sizes(&self, fit: &Fit) -> Vec<Measurement> {
        let mut sizes = self.stretched(fit.scale, fit.sigma / fit.scale);
        let raw = self.stretched(1.0, 0.0);
        for (m, scan) in sizes.iter_mut().zip(&raw) {
            let scan_value_m = scan.value_m;
            if !fit.trusted.is_empty() {
                m.status = MeasureStatus::Rescaled { scan_value_m };
            }
            let Some((i, g)) = self.given.iter().enumerate().find(|(_, g)| g.id == m.id) else {
                continue;
            };
            let disputed = fit.disputed.iter().any(|d| d.0 == Some(i));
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
        sizes.extend_from_slice(self.taped());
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
                let Some(i) = i else {
                    return self.taped().first().map(|m| redo_the_marks(m, *expected));
                };
                let g = self.given.get(*i).filter(|g| !g.insisted)?;
                let m = sizes.iter().find(|m| m.id == g.id)?;
                Some(Question {
                    measurement_id: g.id.clone(),
                    prompt: format!(
                        "Please measure this again. {}{}",
                        ask(m),
                        match self.note(&m.id) {
                            Some(_) => " If you get the same number, mark its photo again.",
                            None => "",
                        }
                    ),
                    why: format!(
                        "Your number does not fit the other sizes. They point to {expected:.2} metres."
                    ),
                    urgency: 1.0,
                })
            })
            .collect();
        let mut missing: Vec<Option<Check<'_>>> =
            self.unchecked(&fit).into_iter().map(Some).collect();
        if missing.is_empty() {
            missing = vec![None; NEED_TAPED.saturating_sub(fit.agreed)];
        }
        if !missing.is_empty() {
            out.extend(self.scale_questions(&sizes, &missing));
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

    /// Whether a size is known well enough to check anything.
    fn sharp(&self, m: &Measurement) -> bool {
        self.marked.is_none() || m.sigma_m <= MAX_CHECK_SIGMA * m.value_m
    }

    /// What the marks say about a size. `None` for other scans.
    fn note(&self, id: &str) -> Option<&SizeNote> {
        self.marked.as_ref()?.sizes.get(id)
    }

    /// What tape readings have not checked yet: for each marked photo, a length along
    /// each direction of the floor. A side of the rectangle that was typed wrong
    /// stretches its photo one way only, and a height or a length the other way hides
    /// that. Even a vague size serves here, because such slips are large.
    fn unchecked(&self, fit: &Fit) -> Vec<Check<'_>> {
        let Some(marked) = &self.marked else {
            return Vec::new();
        };
        let sizes = self.stretched(1.0, 0.0);
        let along = |photo: &str, ids: &dyn Fn(&str) -> bool| {
            let mut seen = [false; 2];
            for m in sizes.iter().filter(|m| ids(&m.id)) {
                if self.note(&m.id).is_some_and(|n| n.photos.contains(photo)) {
                    (0..2).for_each(|axis| seen[axis] |= runs_along(m, axis));
                }
            }
            seen
        };
        let checked =
            |id: &str| (fit.trusted.iter()).any(|&i| self.given.get(i).is_some_and(|g| g.id == id));
        let photos: BTreeSet<&str> = (marked.sizes.values())
            .flat_map(|n| n.photos.iter().map(String::as_str))
            .collect();
        let mut open = Vec::new();
        for photo in photos {
            let (can, done) = (along(photo, &|_| true), along(photo, &checked));
            let any = marked
                .sizes
                .iter()
                .any(|(id, n)| n.photos.contains(photo) && checked(id));
            if can == [false; 2] && !any {
                open.push(Check { photo, axis: None });
            }
            open.extend((0..2).filter(|&a| can[a] && !done[a]).map(|axis| Check {
                photo,
                axis: Some(axis),
            }));
        }
        open
    }

    /// One question for each entry of `wants`: a size read from that photo, or any
    /// size good enough to check the scale. The best are long for their error, which
    /// pins the scale, and run in clearly different directions, which exposes a
    /// stretched scan.
    fn scale_questions(&self, sizes: &[Measurement], wants: &[Option<Check<'_>>]) -> Vec<Question> {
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
            .filter(|m| self.taped().iter().all(|t| t.id != m.id))
            .collect();
        open.sort_by(|a, b| (b.value_m / b.sigma_m).total_cmp(&(a.value_m / a.sigma_m)));
        let meets = |m: &Measurement, c: &Check<'_>| {
            self.note(&m.id).is_some_and(|n| n.photos.contains(c.photo))
                && c.axis.is_none_or(|axis| runs_along(m, axis))
        };
        let mut out: Vec<Question> = Vec::new();
        let mut picked: Vec<&Measurement> = Vec::new();
        for want in wants {
            if want.is_some_and(|c| picked.iter().any(|m| meets(m, &c))) {
                continue;
            }
            let fits = |m: &&Measurement| match want {
                Some(check) => meets(m, check),
                None => self.sharp(m),
            };
            let fresh = |m: &&Measurement| {
                taken.iter().all(|t| {
                    crate::math::dot(*t, direction(m)).abs() < std::f64::consts::FRAC_1_SQRT_2
                })
            };
            let Some(i) = open
                .iter()
                .position(|m| fits(m) && fresh(m))
                .or_else(|| open.iter().position(fits))
            else {
                continue;
            };
            let m = open.remove(i);
            taken.push(direction(m));
            picked.push(m);
            out.push(Question {
                measurement_id: m.id.clone(),
                prompt: ask(m),
                why: match want {
                    Some(Check { photo, .. }) => format!("This checks photo {photo}."),
                    None => "This sets the scale of the whole map.".into(),
                },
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
        let need = NEED_TAPED.max(fit.agreed + self.unchecked(&fit).len());
        if fit.agreed < need {
            blockers.push(Blocker::NeedMoreLengths {
                have: fit.agreed,
                need,
            });
        }
        for (i, expected_m) in &fit.disputed {
            let Some(i) = i else {
                blockers.extend(self.taped().first().map(|m| Blocker::Disagreement {
                    measurement_id: m.id.clone(),
                    said_m: m.value_m,
                    expected_m: *expected_m,
                }));
                continue;
            };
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

/// The length the map was built on is in doubt. A new value can't be put into the
/// finished map, so the marks have to be made again.
fn redo_the_marks(m: &Measurement, expected_m: f64) -> Question {
    Question {
        measurement_id: m.id.clone(),
        prompt: format!(
            "Please measure your marks on the floor again. You gave {:.2} metres. If that was wrong, mark the photo again with the right lengths.",
            m.value_m
        ),
        why: format!("The other sizes point to {expected_m:.2} metres."),
        urgency: 1.0,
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
        MeasureKind::Reference => format!("How long is this: {}?", m.label),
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
