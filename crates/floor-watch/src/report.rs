//! The daily report, as data and as text that can be read aloud.

use std::fmt::Write as _;

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::shelf::Change;

type Local = DateTime<FixedOffset>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyReport {
    pub camera: String,
    pub date: NaiveDate,
    /// The report covers the day up to here.
    pub until: Local,
    pub watched_minutes: f64,
    pub not_watched: Vec<Span>,
    /// Everyone in the picture, in an area or not.
    pub whole_view: AreaReport,
    pub areas: Vec<AreaReport>,
    pub shelves: Vec<ShelfReport>,
    pub alerts: Vec<Alert>,
    pub detector: DetectorNote,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub from: Local,
    pub to: Local,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AreaReport {
    pub id: String,
    pub label: String,
    /// One person for ten minutes, or two for five, make ten.
    pub people_minutes: f64,
    pub busiest_hour: Option<BusiestHour>,
    /// Only hours that were watched at least in part.
    pub hours: Vec<HourRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BusiestHour {
    pub hour: u32,
    pub people_minutes: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HourRow {
    /// Local hour, 0 to 23.
    pub hour: u32,
    pub watched_minutes: f64,
    pub people_minutes: f64,
    /// While it was watched.
    pub average_people: f64,
    /// Most people at once, held for at least a second.
    pub most_people: u32,
    /// Stays of two seconds or more that began in this hour. The same person
    /// coming back counts again, and so does someone the tracker lost behind
    /// another person, so this runs high where people cross.
    pub visits: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShelfReport {
    pub id: String,
    pub label: String,
    /// How long the shelf could be seen with nobody in front of it.
    pub clear_minutes: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    PersonInNoGoArea,
    PersonOutsideWorkingHours,
    ShelfLooksDifferent,
}

/// Something a person should look at. It says what was seen, never why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    pub kind: AlertKind,
    /// Label of the area or shelf, or "whole view".
    pub place: String,
    pub from: Local,
    /// Last moment it was seen.
    pub until: Local,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectorNote {
    pub name: String,
    /// Known limits, in plain sentences.
    pub limits: Vec<String>,
}

pub(crate) fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn clock(t: Local) -> String {
    t.format("%H:%M:%S").to_string()
}

impl Alert {
    pub(crate) fn person(kind: AlertKind, place: &str, from: Local, until: Local) -> Self {
        let when = if clock(from) == clock(until) {
            format!("At {}", clock(from))
        } else {
            format!("From {} to {}", clock(from), clock(until))
        };
        let what = match kind {
            AlertKind::PersonOutsideWorkingHours => {
                "a person was seen outside working hours".to_string()
            }
            _ => format!("a person was seen in \"{place}\", a no-go area"),
        };
        Self {
            kind,
            place: place.to_string(),
            from,
            until,
            message: format!("{when} {what}. Please check who it was and if that is fine."),
        }
    }

    pub(crate) fn shelf(place: &str, change: &Change, until: Local) -> Self {
        let local = |t: DateTime<Utc>| t.with_timezone(until.offset());
        let (since, last_same) = (local(change.since), local(change.last_same));
        let near = match (change.person_near, change.gap) {
            (true, false) => "A person was near it in between.",
            (true, true) => {
                "A person was near it in between, and the camera missed part of that time."
            }
            (false, false) => "No person was seen near it.",
            (false, true) => "The camera missed part of the time in between.",
        };
        let end = if change.everywhere {
            "Everything around it changed too, so the camera may have been moved or covered. \
             Please check the camera first."
        } else {
            "The camera can't tell what was taken, moved or put there, or why. Please go and look."
        };
        Self {
            kind: AlertKind::ShelfLooksDifferent,
            place: place.to_string(),
            from: since,
            until,
            message: format!(
                "\"{place}\" has looked different since {}. At {} it still looked as before. {near} {end}",
                clock(since),
                clock(last_same),
            ),
        }
    }
}

fn length(minutes: f64) -> String {
    let whole = minutes.round() as i64;
    let unit = |n: i64, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    match (whole / 60, whole % 60) {
        (0, 0) => unit((minutes * 60.0).round() as i64, "second"),
        (0, m) => unit(m, "minute"),
        (h, 0) => unit(h, "hour"),
        (h, m) => format!("{} {}", unit(h, "hour"), unit(m, "minute")),
    }
}

fn hour_name(h: u32) -> String {
    format!("{h:02}:00 to {:02}:00", h + 1)
}

fn people_minutes(v: f64) -> String {
    let v = (v * 10.0).round() / 10.0;
    format!("{v} people-minute{}", if v == 1.0 { "" } else { "s" })
}

impl DailyReport {
    pub fn to_text(&self) -> String {
        let mut t = String::new();
        // Writing to a String can't fail.
        let _ = self.write(&mut t);
        t
    }

    fn to_the_minute(&self, t: Local) -> String {
        let near = t + Duration::seconds(30);
        if near.date_naive() > self.date {
            "midnight".to_string()
        } else {
            near.format("%H:%M").to_string()
        }
    }

    fn write(&self, t: &mut String) -> std::fmt::Result {
        writeln!(
            t,
            "Floor report for camera \"{}\", {}",
            self.camera,
            self.date.format("%A %-d %B %Y")
        )?;
        writeln!(t)?;
        writeln!(
            t,
            "The camera watched for {}.",
            length(self.watched_minutes)
        )?;
        // Short breaks are summed up, or a bad connection would fill the page.
        let minutes = |s: &Span| (s.to - s.from).num_milliseconds() as f64 / 60_000.0;
        let (long, short): (Vec<&Span>, Vec<&Span>) =
            self.not_watched.iter().partition(|s| minutes(s) >= 5.0);
        for s in long {
            writeln!(
                t,
                "Not watched: {} to {}. We don't know who was there.",
                self.to_the_minute(s.from),
                self.to_the_minute(s.to)
            )?;
        }
        if !short.is_empty() {
            let sum: f64 = short.iter().map(|s| minutes(s)).sum();
            writeln!(
                t,
                "Not watched: {} short break{}, {} in all.",
                short.len(),
                if short.len() == 1 { "" } else { "s" },
                length(sum)
            )?;
        }

        writeln!(t, "\nPeople")?;
        writeln!(
            t,
            "One person for ten minutes, or two people for five, make ten people-minutes."
        )?;
        for a in std::iter::once(&self.whole_view).chain(&self.areas) {
            write!(t, "{}: ", a.label)?;
            match &a.busiest_hour {
                Some(b) => writeln!(
                    t,
                    "{}. Busiest from {}, with {}.",
                    people_minutes(a.people_minutes),
                    hour_name(b.hour),
                    people_minutes(b.people_minutes)
                )?,
                None if self.watched_minutes > 0.0 => {
                    writeln!(t, "nobody was seen while the camera watched.")?;
                }
                None => writeln!(t, "not known, the camera did not watch.")?,
            }
        }
        if self.whole_view.hours.len() > 1 {
            writeln!(t, "\nHour by hour, whole view")?;
            for h in &self.whole_view.hours {
                writeln!(
                    t,
                    "{}: {}, at most {} at once.{}",
                    hour_name(h.hour),
                    people_minutes(h.people_minutes),
                    h.most_people,
                    if h.watched_minutes < 55.0 {
                        format!(" Watched for {} only.", length(h.watched_minutes))
                    } else {
                        String::new()
                    }
                )?;
            }
        }

        writeln!(t, "\nPlease look at these")?;
        if self.alerts.is_empty() {
            writeln!(t, "Nothing was flagged while the camera watched.")?;
        }
        for a in &self.alerts {
            writeln!(t, "- {}", a.message)?;
        }
        for s in &self.shelves {
            writeln!(
                t,
                "\"{}\" could be checked for {}.",
                s.label,
                length(s.clear_minutes)
            )?;
        }

        writeln!(t, "\nHow far to trust this")?;
        writeln!(t, "People were found by {}.", self.detector.name)?;
        for l in &self.detector.limits {
            writeln!(t, "{l}")?;
        }
        writeln!(
            t,
            "This report counts people. It doesn't know who they are, and no pictures were kept."
        )
    }
}

/// Start of a local day.
pub(crate) fn midnight(date: NaiveDate, offset: FixedOffset) -> Local {
    let utc =
        date.and_time(chrono::NaiveTime::MIN) - Duration::seconds(offset.local_minus_utc().into());
    DateTime::from_naive_utc_and_offset(utc, offset)
}
