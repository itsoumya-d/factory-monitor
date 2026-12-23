//! Time book-keeping: who-was-where seconds per area and local hour, and which
//! stretches the camera watched.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Timelike, Utc};

pub(crate) type Time = DateTime<Utc>;

/// A crowd size counts as the peak once it was held for this long in total,
/// so one doubled detection can't set it.
const PEAK_HOLD_S: f64 = 1.0;

/// Sums for one area in one hour.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Cell {
    pub person_s: f64,
    pub visits: u32,
    /// `at_least[n]` = seconds with more than `n` people present.
    at_least: Vec<f64>,
}

impl Cell {
    pub fn peak(&self) -> u32 {
        self.at_least
            .iter()
            .take_while(|&&s| s >= PEAK_HOLD_S)
            .count() as u32
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Hour {
    pub watched_s: f64,
    pub cells: Vec<Cell>,
}

pub(crate) struct Ledger {
    offset: FixedOffset,
    areas: usize,
    /// Keyed by local date and hour.
    hours: BTreeMap<(NaiveDate, u32), Hour>,
    /// Stretches without a break longer than the allowed one, oldest first.
    watched: Vec<(Time, Time)>,
}

fn seconds(d: Duration) -> f64 {
    d.num_milliseconds() as f64 / 1000.0
}

impl Ledger {
    pub fn new(offset: FixedOffset, areas: usize) -> Self {
        Self {
            offset,
            areas,
            hours: BTreeMap::new(),
            watched: Vec::new(),
        }
    }

    /// Calls `f` with every local hour the stretch touches and its seconds there.
    fn split(&mut self, from: Time, to: Time, mut f: impl FnMut(&mut Hour, f64)) {
        let mut at = from.with_timezone(&self.offset);
        let to = to.with_timezone(&self.offset);
        while at < to {
            let into = Duration::seconds(i64::from(at.minute() * 60 + at.second()))
                + Duration::nanoseconds(i64::from(at.nanosecond()));
            let end = (at - into + Duration::hours(1)).min(to);
            let hour = self
                .hours
                .entry((at.date_naive(), at.hour()))
                .or_insert_with(|| Hour {
                    watched_s: 0.0,
                    cells: vec![Cell::default(); self.areas],
                });
            f(hour, seconds(end - at));
            at = end;
        }
    }

    /// The camera watched from `from` to `to`, and `present[a]` people were in
    /// area `a` at the end of it.
    pub fn watched(&mut self, from: Time, to: Time, present: &[u32]) {
        match self.watched.last_mut() {
            Some(last) if last.1 == from => last.1 = to,
            _ => self.watched.push((from, to)),
        }
        self.split(from, to, |hour, s| {
            hour.watched_s += s;
            for (cell, &n) in hour.cells.iter_mut().zip(present) {
                let n = n as usize;
                if cell.at_least.len() < n {
                    cell.at_least.resize(n, 0.0);
                }
                cell.at_least[..n].iter_mut().for_each(|t| *t += s);
            }
        });
    }

    pub fn person(&mut self, area: usize, from: Time, to: Time) {
        self.split(from, to, |hour, s| {
            if let Some(c) = hour.cells.get_mut(area) {
                c.person_s += s;
            }
        });
    }

    pub fn visit(&mut self, area: usize, at: Time) {
        // A stretch of one millisecond finds or makes the hour it starts in.
        self.split(at, at + Duration::milliseconds(1), |hour, _| {
            if let Some(c) = hour.cells.get_mut(area) {
                c.visits += 1;
            }
        });
    }

    pub fn hours_of(&self, date: NaiveDate) -> impl Iterator<Item = (u32, &Hour)> {
        self.hours
            .range((date, 0)..=(date, 23))
            .map(|((_, h), hour)| (*h, hour))
    }

    /// Stretches of `from..to` that nobody watched.
    pub fn not_watched(&self, from: Time, to: Time) -> Vec<(Time, Time)> {
        // A clock that was set back can leave them out of order.
        let mut watched = self.watched.clone();
        watched.sort();
        let mut gaps = Vec::new();
        let mut at = from;
        for (a, b) in watched {
            if a > at && at < to {
                gaps.push((at, a.min(to)));
            }
            at = at.max(b);
        }
        if at < to {
            gaps.push((at, to));
        }
        gaps
    }

    /// Drops everything before a local date.
    pub fn forget_before(&mut self, date: NaiveDate, start: Time) {
        self.hours.retain(|(d, _), _| *d >= date);
        self.watched.retain(|(_, b)| *b >= start);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use chrono::TimeZone;

    fn ist() -> FixedOffset {
        FixedOffset::east_opt(330 * 60).unwrap()
    }

    /// 08:59:30 to 09:01:00 in India.
    fn over_nine() -> (Time, Time) {
        let t = Utc.with_ymd_and_hms(2026, 12, 23, 3, 29, 30).unwrap();
        (t, t + Duration::seconds(90))
    }

    #[test]
    fn time_is_split_at_the_local_hour() {
        let (from, to) = over_nine();
        let mut l = Ledger::new(ist(), 1);
        l.watched(from, to, &[2]);
        l.person(0, from, to);
        let date = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
        let rows: Vec<_> = l
            .hours_of(date)
            .map(|(h, r)| (h, r.watched_s, r.cells[0].person_s, r.cells[0].peak()))
            .collect();
        assert_eq!(rows, vec![(8, 30.0, 30.0, 2), (9, 60.0, 60.0, 2)]);
    }

    #[test]
    fn a_crowd_of_one_frame_is_not_the_peak() {
        let (t, _) = over_nine();
        let s = |x: i64| t + Duration::milliseconds(x);
        let mut l = Ledger::new(ist(), 1);
        l.watched(s(0), s(5000), &[1]);
        l.watched(s(5000), s(5200), &[3]);
        l.watched(s(5200), s(9000), &[2]);
        let date = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
        assert_eq!(l.hours_of(date).next().unwrap().1.cells[0].peak(), 2);
    }

    #[test]
    fn unwatched_time_is_what_is_left_over() {
        let (t, _) = over_nine();
        let m = |x: i64| t + Duration::minutes(x);
        let mut l = Ledger::new(ist(), 0);
        for (a, b) in [(10, 20), (30, 40)] {
            l.watched(m(a), m(b), &[]);
        }
        assert_eq!(
            l.not_watched(m(0), m(60)),
            vec![(m(0), m(10)), (m(20), m(30)), (m(40), m(60))]
        );
        assert_eq!(l.not_watched(m(12), m(35)), vec![(m(20), m(30))]);
        assert_eq!(l.not_watched(m(0), m(5)), vec![(m(0), m(5))]);
        assert!(l.not_watched(m(12), m(18)).is_empty());
    }
}
