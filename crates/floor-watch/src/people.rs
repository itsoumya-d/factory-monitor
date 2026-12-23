//! From tracks to visits. Track numbers stop here.

use std::collections::HashMap;

use chrono::Duration;
use common_types::TrackId;
use inference_engine::TrackedBox;

use crate::ledger::{Ledger, Time};

/// A person the detector loses for up to this long was there all the time.
pub(crate) const BRIDGE_S: i64 = 3;
/// Shorter stays are people brushing past the outline, not visits.
const VISIT_S: i64 = 2;

#[derive(Clone, Copy)]
struct Stay {
    from: Time,
    last: Time,
    counted: bool,
}

struct Known {
    last: Time,
    /// The first sighting, held back until a second one confirms the person.
    waiting: Option<(Time, Time, Vec<usize>)>,
    stays: HashMap<usize, Stay>,
}

/// People seen in one frame.
pub(crate) struct Sighting<'a> {
    pub track: &'a TrackedBox,
    /// Indices of the areas the feet are in.
    pub areas: Vec<usize>,
}

#[derive(Default)]
pub(crate) struct People {
    known: HashMap<TrackId, Known>,
}

impl People {
    /// Books the time since the last frame for everyone seen in this one.
    ///
    /// A sighting stands for the time since the previous frame, or, after the
    /// detector missed someone for a moment, for the time since they were last
    /// seen. Someone who doesn't come back gets nothing for that time.
    pub fn book(&mut self, ledger: &mut Ledger, seen: &[Sighting<'_>], previous: Time, now: Time) {
        let bridge = Duration::seconds(BRIDGE_S);
        for s in seen {
            let known = self.known.entry(s.track.track_id).or_insert(Known {
                last: previous,
                waiting: None,
                stays: HashMap::new(),
            });
            let from = if now - known.last <= bridge {
                known.last
            } else {
                previous
            };
            known.last = now;
            if !s.track.confirmed() {
                known.waiting = Some((from, now, s.areas.clone()));
                continue;
            }
            if let Some((a, b, areas)) = known.waiting.take()
                && now - b <= bridge
            {
                enter(ledger, &mut known.stays, &areas, a, b);
            }
            enter(ledger, &mut known.stays, &s.areas, from, now);
        }
        self.known.retain(|_, k| now - k.last <= bridge);
    }

    /// Seen in the last frame or missed only for a moment.
    pub fn is_here(&self, track: TrackId) -> bool {
        self.known.contains_key(&track)
    }

    /// After a break in the picture nobody is known any more.
    pub fn forget(&mut self) {
        self.known.clear();
    }
}

fn enter(
    ledger: &mut Ledger,
    stays: &mut HashMap<usize, Stay>,
    areas: &[usize],
    from: Time,
    now: Time,
) {
    for &a in areas {
        ledger.person(a, from, now);
        let fresh = Stay {
            from,
            last: now,
            counted: false,
        };
        let stay = stays.entry(a).or_insert(fresh);
        if now - stay.last > Duration::seconds(BRIDGE_S) {
            *stay = fresh;
        }
        stay.last = now;
        if !stay.counted && now - stay.from >= Duration::seconds(VISIT_S) {
            stay.counted = true;
            ledger.visit(a, stay.from);
        }
    }
}
