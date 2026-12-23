//! Watches one shelf for things that were taken, moved or put there.
//!
//! The shelf as it looked before anyone came near is compared with how it looks
//! after they left. A bit of the surroundings is compared too: what changed
//! everywhere is light, what changed only on the shelf is a thing.

use chrono::Duration;
use common_types::{FrameView, PixelFormat};
use inference_engine::MaskPolygon;

use crate::ledger::Time;

/// After a person was near, wait this long before looking.
const CLEAR_AFTER_S: i64 = 2;
/// The remembered look follows slow changes of daylight at this pace.
const FOLLOW_S: f32 = 30.0;
/// Difference of a patch in brightness steps (0-255) that counts as changed.
const CHANGED: f32 = 18.0;
/// Changed part of the shelf that counts as a change.
const MIN_SHARE: f32 = 0.03;
const MIN_PATCHES: usize = 2;
/// When this much of the surroundings changed as well, it isn't the shelf: the
/// camera was moved or something hangs before the lens.
const SURROUNDINGS: f32 = 0.35;
/// Changes of contrast that light alone can make.
const GAIN: std::ops::RangeInclusive<f32> = 0.3..=3.3;
/// Average brightness below which there is nothing to see.
const DARK: f32 = 12.0;
/// Above this the camera clips, and brightness no longer follows the light.
const GLARE: f32 = 215.0;
const MIN_PATCH_PX: f32 = 4.0;
const PATCHES_ACROSS: f32 = 12.0;

/// Average blue, green and red of each patch.
type LookAt = Vec<[f32; 3]>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Verdict {
    Same,
    Different {
        everywhere: bool,
    },
    /// Too dark to say.
    Unclear,
}

/// What was found once a change has settled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Change {
    pub last_same: Time,
    pub since: Time,
    pub person_near: bool,
    pub gap: bool,
    /// The surroundings changed as well.
    pub everywhere: bool,
}

pub(crate) struct ShelfWatch {
    /// Top-left corner of each patch, and whether it is on the shelf.
    patches: Vec<([usize; 2], bool)>,
    patch_px: usize,
    on_shelf: usize,
    /// The shelf's own rectangle.
    frame: [f32; 4],
    settle: Duration,
    before: Option<LookAt>,
    last_same: Option<Time>,
    last_near: Option<Time>,
    person_near: bool,
    gap: bool,
    candidate: Option<(Time, LookAt)>,
}

impl ShelfWatch {
    /// `None` when the outline is too small to tell anything.
    pub fn new(
        outline: &[[f32; 2]],
        polygon: &MaskPolygon,
        picture: [u32; 2],
        settle_s: f32,
    ) -> Option<Self> {
        let mut frame = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in outline {
            frame = [
                frame[0].min(p[0]),
                frame[1].min(p[1]),
                frame[2].max(p[0]),
                frame[3].max(p[1]),
            ];
        }
        let (w, h) = (frame[2] - frame[0], frame[3] - frame[1]);
        let patch = (w.min(h) / PATCHES_ACROSS).max(MIN_PATCH_PX).floor();
        // Half a shelf of surroundings on each side.
        let x_end = (frame[2] + w / 2.0).min(picture[0] as f32);
        let y_end = (frame[3] + h / 2.0).min(picture[1] as f32);
        let mut patches = Vec::new();
        let mut y = (frame[1] - h / 2.0).max(0.0).floor();
        while y + patch <= y_end {
            let mut x = (frame[0] - w / 2.0).max(0.0).floor();
            while x + patch <= x_end {
                let inside = polygon.contains([x + patch / 2.0, y + patch / 2.0]);
                patches.push(([x as usize, y as usize], inside));
                x += patch;
            }
            y += patch;
        }
        let on_shelf = patches.iter().filter(|p| p.1).count();
        (on_shelf >= 2 * MIN_PATCHES).then(|| Self {
            patches,
            patch_px: patch as usize,
            on_shelf,
            frame,
            settle: Duration::milliseconds((settle_s * 1000.0) as i64),
            before: None,
            last_same: None,
            last_near: None,
            person_near: false,
            gap: false,
            candidate: None,
        })
    }

    /// Whether a person's box touches the shelf or stands right beside it.
    pub fn is_near(&self, b: &[f32; 4]) -> bool {
        let reach = (0.25 * (b[3] - b[1])).max(8.0);
        let f = &self.frame;
        b[0] - reach < f[2] && b[2] + reach > f[0] && b[1] - reach < f[3] && b[3] + reach > f[1]
    }

    /// The camera was away. The old look is kept, so a change in between is
    /// still found.
    pub fn after_gap(&mut self) {
        self.gap = true;
        self.candidate = None;
        // The clock may have been set back, which would make this the future.
        self.last_near = None;
    }

    /// `elapsed_s` is the time since the last frame. Returns whether the shelf
    /// could be seen and matched, and a change when one has settled.
    pub fn observe(
        &mut self,
        view: &FrameView,
        now: Time,
        elapsed_s: f32,
        near: bool,
    ) -> (bool, Option<Change>) {
        if near {
            self.last_near = Some(now);
            self.person_near = true;
            self.candidate = None;
            return (false, None);
        }
        if self
            .last_near
            .is_some_and(|t| now - t < Duration::seconds(CLEAR_AFTER_S))
        {
            return (false, None);
        }
        let look = self.look(view);
        let (Some(before), Some(last_same)) = (&mut self.before, self.last_same) else {
            if brightness(&look) >= DARK {
                self.before = Some(look);
                self.last_same = Some(now);
                self.person_near = false;
                self.gap = false;
            }
            return (false, None);
        };
        match verdict(&self.patches, self.on_shelf, before, &look) {
            Verdict::Same => {
                let k = (elapsed_s / FOLLOW_S).clamp(0.0, 1.0);
                for (b, n) in before.iter_mut().flatten().zip(look.iter().flatten()) {
                    *b += k * (n - *b);
                }
                self.last_same = Some(now);
                self.person_near = false;
                self.gap = false;
                self.candidate = None;
                (true, None)
            }
            Verdict::Unclear => {
                self.candidate = None;
                (false, None)
            }
            Verdict::Different { everywhere } => {
                let steady = self.candidate.as_ref().filter(|(_, c)| {
                    verdict(&self.patches, self.on_shelf, c, &look) == Verdict::Same
                });
                let Some(&(since, _)) = steady else {
                    self.candidate = Some((now, look));
                    return (false, None);
                };
                if now - since < self.settle {
                    return (false, None);
                }
                let change = Change {
                    last_same,
                    since,
                    person_near: self.person_near,
                    gap: self.gap,
                    everywhere,
                };
                *before = look;
                self.last_same = Some(now);
                self.person_near = false;
                self.gap = false;
                self.candidate = None;
                (true, Some(change))
            }
        }
    }

    fn look(&self, view: &FrameView) -> LookAt {
        let step = usize::from(view.format.bytes_per_pixel());
        let channel = |c: usize| {
            if view.format == PixelFormat::Gray8 {
                0
            } else {
                c
            }
        };
        let row = view.width as usize * step;
        let n = (self.patch_px * self.patch_px) as f32;
        self.patches
            .iter()
            .map(|([x, y], _)| {
                let mut sum = [0u32; 3];
                for line in view.data.chunks_exact(row).skip(*y).take(self.patch_px) {
                    for px in line.chunks_exact(step).skip(*x).take(self.patch_px) {
                        for (c, s) in sum.iter_mut().enumerate() {
                            *s += u32::from(px[channel(c)]);
                        }
                    }
                }
                sum.map(|s| s as f32 / n)
            })
            .collect()
    }
}

fn brightness(look: &LookAt) -> f32 {
    look.iter().flatten().sum::<f32>() / (3 * look.len().max(1)) as f32
}

fn verdict(
    patches: &[([usize; 2], bool)],
    on_shelf: usize,
    before: &LookAt,
    now: &LookAt,
) -> Verdict {
    if brightness(now) < DARK {
        return Verdict::Unclear;
    }
    let mut worst = vec![0f32; before.len()];
    for c in 0..3 {
        let pairs: Vec<(f32, f32)> = before.iter().zip(now).map(|(b, n)| (b[c], n[c])).collect();
        for (w, m) in worst.iter_mut().zip(without_light(&pairs)) {
            *w = w.max(m);
        }
    }
    let changed = |shelf: bool| {
        let all = patches.iter().zip(&worst);
        all.filter(|((_, inside), w)| *inside == shelf && **w > CHANGED)
            .count()
    };
    let around = patches.len() - on_shelf;
    let on = changed(true);
    if on >= MIN_PATCHES && on as f32 >= MIN_SHARE * on_shelf as f32 {
        Verdict::Different {
            everywhere: changed(false) as f32 > SURROUNDINGS * around as f32,
        }
    } else {
        Verdict::Same
    }
}

/// What is left of each patch's difference once a change of light is taken out.
///
/// Light is a gain and an offset shared by all patches. The line is fitted
/// again and again to the 60 % that fit best, so a changed thing doesn't bend
/// it. Two starts are tried, because each fails on its own: "only the
/// brightness moved" misses a gain on a mostly plain wall, and a fit through
/// everything explains a dark thing vanishing from a plain wall as "all
/// contrast is gone".
fn without_light(pairs: &[(f32, f32)]) -> Vec<f32> {
    let mut steps: Vec<f32> = pairs.iter().map(|p| p.1 - p.0).collect();
    steps.sort_by(f32::total_cmp);
    let brighter = (1.0, steps.get(steps.len() / 2).copied().unwrap_or(0.0));
    let misses = |(gain, offset): (f32, f32)| -> Vec<f32> {
        let miss = |p: &(f32, f32)| {
            let expected = gain * p.0 + offset;
            if expected > GLARE && p.1 > GLARE {
                return 0.0;
            }
            // Measured in the brighter look, so dimming doesn't hide a change.
            (p.1 - expected).abs() / gain.min(1.0)
        };
        pairs.iter().map(miss).collect()
    };
    let fits = |m: &[f32]| m.iter().filter(|&&v| v <= CHANGED).count();
    let mut best = misses(brighter);
    if fits(&best) == pairs.len() {
        return best;
    }
    for start in [brighter, line(pairs)] {
        let mut fit = start;
        for _ in 0..8 {
            let miss = |p: &(f32, f32)| (p.1 - fit.0 * p.0 - fit.1).abs();
            let mut kept = pairs.to_vec();
            kept.sort_by(|a, b| miss(a).total_cmp(&miss(b)));
            kept.truncate((pairs.len() * 3).div_ceil(5));
            fit = line(&kept);
        }
        if GAIN.contains(&fit.0) {
            let m = misses(fit);
            if fits(&m) > fits(&best) {
                best = m;
            }
        }
    }
    best
}

fn line(pairs: &[(f32, f32)]) -> (f32, f32) {
    let n = pairs.len().max(1) as f32;
    let (mx, my) = pairs
        .iter()
        .fold((0.0, 0.0), |s, p| (s.0 + p.0 / n, s.1 + p.1 / n));
    let (mut xx, mut xy) = (0.0, 0.0);
    for p in pairs {
        xx += (p.0 - mx) * (p.0 - mx) / n;
        xy += (p.0 - mx) * (p.1 - my) / n;
    }
    // A plain surface has no contrast to take a gain from.
    let gain = if xx < 9.0 { 1.0 } else { xy / xx };
    (gain, my - gain * mx)
}
