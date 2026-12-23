//! [`FloorWatch`]: takes one frame and its detections at a time and keeps the
//! books.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Utc};
use common_types::{CameraId, Detection, FrameView, PixelFormat};
use inference_engine::{ByteTracker, InferenceError, MaskPolygon, TrackParams, TrackedBox, yolox};

use crate::config::{ConfigError, Prepared, WatchConfig};
use crate::ledger::{Hour, Ledger, Time};
use crate::people::{BRIDGE_S, People, Sighting};
use crate::report::{
    Alert, AlertKind, AreaReport, BusiestHour, DailyReport, DetectorNote, HourRow, ShelfReport,
    Span, midnight, round,
};
use crate::shelf::ShelfWatch;

/// Pictures further apart than this leave a hole in the report.
const LONGEST_BREAK_S: i64 = 5;
/// A person must be there this long before anyone is told.
const ALERT_AFTER_MS: i64 = 1000;
/// After this long without a sighting an alert is over. The next one is new.
const ALERT_ENDS_S: i64 = 60;

#[derive(Debug, thiserror::Error)]
pub enum WatchError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("The picture is {got:?} pixels, but the areas were drawn on {want:?}.")]
    PictureSize { got: [u32; 2], want: [u32; 2] },
    #[error("The picture is damaged or in a format that can't be used.")]
    BadPicture,
    #[error("Tracking failed: {0}")]
    Tracking(#[from] InferenceError),
    #[error("The person detector keeps failing: {0}")]
    Detector(String),
}

/// What came out of one frame.
#[derive(Debug, Default)]
pub struct Observed {
    /// Raised by this frame. Each is reported once here; its final times are
    /// in the daily report.
    pub alerts: Vec<Alert>,
    /// The day that ended just before this frame.
    pub finished_day: Option<DailyReport>,
}

/// Someone being where or when nobody should be.
struct Episode {
    from: Time,
    last: Time,
    told: bool,
}

/// An alert as it is kept: people alerts still grow, shelf alerts are done.
struct Entry {
    kind: AlertKind,
    place: String,
    from: Time,
    until: Time,
    done: Option<Alert>,
}

struct ShelfState {
    watch: ShelfWatch,
    clear_s: BTreeMap<NaiveDate, f64>,
}

pub struct FloorWatch {
    config: WatchConfig,
    ready: Prepared,
    detector: DetectorNote,
    tracker: ByteTracker,
    people: People,
    ledger: Ledger,
    shelves: Vec<ShelfState>,
    /// Per area, plus one for the working hours.
    episodes: Vec<Option<Episode>>,
    alerts: Vec<Entry>,
    last_frame: Option<Time>,
    day: Option<NaiveDate>,
}

impl FloorWatch {
    pub fn new(config: WatchConfig, detector: DetectorNote) -> Result<Self, WatchError> {
        let ready = config.prepare()?;
        let mut shelves = Vec::with_capacity(config.shelves.len());
        for s in &config.shelves {
            let polygon = MaskPolygon::try_new(s.pixels.clone())?;
            let watch = ShelfWatch::new(
                &s.pixels,
                &polygon,
                config.picture,
                config.shelf_settle_seconds,
            )
            .ok_or_else(|| {
                ConfigError::Invalid(format!(
                    "\"{}\" is too small in the picture to be watched.",
                    s.label
                ))
            })?;
            shelves.push(ShelfState {
                watch,
                clear_s: BTreeMap::new(),
            });
        }
        let areas = config.areas.len();
        Ok(Self {
            tracker: new_tracker(config.pictures_per_second),
            people: People::default(),
            ledger: Ledger::new(ready.offset, areas + 1),
            shelves,
            episodes: (0..=areas).map(|_| None).collect(),
            alerts: Vec::new(),
            last_frame: None,
            day: None,
            config,
            ready,
            detector,
        })
    }

    pub fn camera(&self) -> &CameraId {
        &self.ready.camera
    }

    pub fn config(&self) -> &WatchConfig {
        &self.config
    }

    /// Looks at one frame. `detections` are all boxes the detector found in
    /// it; everything that isn't a person is ignored.
    pub fn observe(
        &mut self,
        frame: &FrameView,
        detections: &[Detection],
    ) -> Result<Observed, WatchError> {
        let got = [frame.width, frame.height];
        if got != self.config.picture {
            return Err(WatchError::PictureSize {
                got,
                want: self.config.picture,
            });
        }
        if frame.format == PixelFormat::Nv12 || !frame.validate() {
            return Err(WatchError::BadPicture);
        }
        let now = frame.ts.utc;
        let finished_day = self.close_day(now);
        let mut out = Observed {
            alerts: Vec::new(),
            finished_day,
        };

        let longest = Duration::seconds(LONGEST_BREAK_S);
        let previous = match self.last_frame {
            // The clock was set back a little, or the frame came twice.
            Some(t) if now <= t && t - now <= longest => return Ok(out),
            Some(t) if now > t && now - t <= longest => t,
            earlier => {
                if earlier.is_some() {
                    self.after_break();
                }
                now
            }
        };
        self.last_frame = Some(now);

        let people: Vec<Detection> = detections
            .iter()
            .filter(|d| d.class_id == yolox::PERSON && usable(d))
            .copied()
            .collect();
        let tracks = self.tracker.update(&people)?;
        let seen: Vec<Sighting<'_>> = tracks
            .iter()
            .filter(|t| t.missed_frames == 0)
            .map(|t| Sighting {
                areas: self.areas_of(t),
                track: t,
            })
            .collect();

        let mut present = vec![0u32; self.config.areas.len() + 1];
        for s in seen.iter().filter(|s| s.track.confirmed()) {
            s.areas.iter().for_each(|&a| present[a] += 1);
        }
        self.ledger.watched(previous, now, &present);
        self.people.book(&mut self.ledger, &seen, previous, now);
        self.people_alerts(&present, now, &mut out.alerts);
        self.shelf_alerts(frame, &tracks, previous, now, &mut out.alerts);
        Ok(out)
    }

    /// Call this when time passes without frames. Returns the report of a day
    /// that has ended.
    pub fn close_day(&mut self, now: Time) -> Option<DailyReport> {
        let today = self.local(now).date_naive();
        let day = *self.day.get_or_insert(today);
        if today <= day {
            return None;
        }
        self.day = Some(today);
        let report = self.report(day, now);
        let start = midnight(today, self.ready.offset).to_utc();
        self.ledger.forget_before(today, start);
        // Someone who is still there keeps their alert into the new day.
        let running = start - Duration::seconds(ALERT_ENDS_S);
        self.alerts.retain(|a| a.until >= running);
        for s in &mut self.shelves {
            s.clear_s.retain(|d, _| *d >= today);
        }
        Some(report)
    }

    /// The last day anything was seen on, up to the last frame.
    pub fn report_so_far(&self) -> Option<DailyReport> {
        Some(self.report(self.day?, self.last_frame?))
    }

    /// The report for one local day, up to `until` or the end of that day.
    pub fn report(&self, date: NaiveDate, until: DateTime<Utc>) -> DailyReport {
        let offset = self.ready.offset;
        let start = midnight(date, offset);
        let end = self.local(until).clamp(start, start + Duration::days(1));
        let hours: Vec<(u32, &Hour)> = self.ledger.hours_of(date).collect();
        let area = |i: usize, id: &str, label: &str| area_report(&hours, i, id, label);
        let mut alerts: Vec<Alert> = self
            .alerts
            .iter()
            // One that runs over midnight belongs to both days.
            .filter(|e| {
                self.local(e.from).date_naive() <= date && self.local(e.until).date_naive() >= date
            })
            .map(|e| self.alert(e))
            .collect();
        alerts.sort_by_key(|a| a.from);
        DailyReport {
            camera: self.ready.camera.to_string(),
            date,
            until: end,
            watched_minutes: round(hours.iter().map(|(_, h)| h.watched_s).sum::<f64>() / 60.0),
            not_watched: self
                .ledger
                .not_watched(start.to_utc(), end.to_utc())
                .into_iter()
                .filter(|(a, b)| *b - *a > Duration::seconds(LONGEST_BREAK_S))
                .map(|(a, b)| Span {
                    from: self.local(a),
                    to: self.local(b),
                })
                .collect(),
            whole_view: area(self.config.areas.len(), "whole_view", "Whole view"),
            areas: self
                .config
                .areas
                .iter()
                .enumerate()
                .map(|(i, a)| area(i, &a.id, &a.label))
                .collect(),
            shelves: self
                .config
                .shelves
                .iter()
                .zip(&self.shelves)
                .map(|(c, s)| ShelfReport {
                    id: c.id.clone(),
                    label: c.label.clone(),
                    clear_minutes: round(s.clear_s.get(&date).copied().unwrap_or(0.0) / 60.0),
                })
                .collect(),
            alerts,
            detector: self.detector.clone(),
        }
    }

    fn local(&self, t: Time) -> DateTime<FixedOffset> {
        t.with_timezone(&self.ready.offset)
    }

    fn alert(&self, e: &Entry) -> Alert {
        e.done.clone().unwrap_or_else(|| {
            Alert::person(e.kind, &e.place, self.local(e.from), self.local(e.until))
        })
    }

    fn after_break(&mut self) {
        self.tracker = new_tracker(self.config.pictures_per_second);
        self.people.forget();
        for s in &mut self.shelves {
            s.watch.after_gap();
        }
    }

    /// Areas the feet are in; the last index is the whole view.
    fn areas_of(&self, t: &TrackedBox) -> Vec<usize> {
        let [x1, _, x2, y2] = t.bbox_xyxy;
        let feet = [(x1 + x2) / 2.0, y2.min(self.config.picture[1] as f32)];
        let on_floor = self.ready.floor.as_ref().and_then(|f| f.place(feet));
        let inside = |z: &crate::config::Zone| {
            if z.on_floor {
                on_floor.is_some_and(|p| z.polygon.contains(p))
            } else {
                z.polygon.contains(feet)
            }
        };
        let zones = self.ready.zones.iter().enumerate();
        zones
            .filter(|(_, z)| inside(z))
            .map(|(i, _)| i)
            .chain([self.ready.zones.len()])
            .collect()
    }

    fn people_alerts(&mut self, present: &[u32], now: Time, out: &mut Vec<Alert>) {
        let closed = self
            .config
            .working_hours
            .is_some_and(|w| !w.contains(self.local(now).time()));
        for (i, &n) in present.iter().enumerate() {
            let area = self.config.areas.get(i);
            let (kind, place) = match area {
                Some(a) if a.no_go => (AlertKind::PersonInNoGoArea, a.label.clone()),
                None if closed => (
                    AlertKind::PersonOutsideWorkingHours,
                    "Whole view".to_string(),
                ),
                _ => continue,
            };
            if n == 0 {
                continue;
            }
            let slot = &mut self.episodes[i];
            let over = |e: &Episode| {
                let quiet = if e.told { ALERT_ENDS_S } else { BRIDGE_S };
                now - e.last > Duration::seconds(quiet)
            };
            if slot.as_ref().is_some_and(over) {
                *slot = None;
            }
            let e = slot.get_or_insert(Episode {
                from: now,
                last: now,
                told: false,
            });
            e.last = now;
            if e.told {
                let entry = self
                    .alerts
                    .iter_mut()
                    .rev()
                    .find(|x| x.kind == kind && x.place == place);
                if let Some(entry) = entry {
                    entry.until = now;
                }
            } else if now - e.from >= Duration::milliseconds(ALERT_AFTER_MS) {
                e.told = true;
                let entry = Entry {
                    kind,
                    place,
                    from: e.from,
                    until: now,
                    done: None,
                };
                out.push(self.alert(&entry));
                self.alerts.push(entry);
            }
        }
    }

    fn shelf_alerts(
        &mut self,
        frame: &FrameView,
        tracks: &[TrackedBox],
        previous: Time,
        now: Time,
        out: &mut Vec<Alert>,
    ) {
        let elapsed = (now - previous).num_milliseconds() as f32 / 1000.0;
        // Also people the detector has just lost: they may still stand there.
        let boxes: Vec<&[f32; 4]> = tracks
            .iter()
            .filter(|t| self.people.is_here(t.track_id))
            .map(|t| &t.bbox_xyxy)
            .collect();
        let offset = self.ready.offset;
        let today = now.with_timezone(&offset).date_naive();
        for (shelf, state) in self.config.shelves.iter().zip(&mut self.shelves) {
            let near = boxes.iter().any(|b| state.watch.is_near(b));
            let (clear, change) = state.watch.observe(frame, now, elapsed, near);
            if clear {
                *state.clear_s.entry(today).or_default() += f64::from(elapsed);
            }
            let Some(c) = change else { continue };
            let alert = Alert::shelf(&shelf.label, &c, now.with_timezone(&offset));
            self.alerts.push(Entry {
                kind: alert.kind,
                place: shelf.label.clone(),
                from: c.since,
                until: now,
                done: Some(alert.clone()),
            });
            out.push(alert);
        }
    }
}

fn usable(d: &Detection) -> bool {
    let b = &d.bbox_xyxy;
    d.score.is_finite() && b.iter().all(|v| v.is_finite()) && b[2] > b[0] && b[3] > b[1]
}

fn new_tracker(fps: f32) -> ByteTracker {
    ByteTracker::new(TrackParams {
        // People move far between frames at a few pictures a second, so little
        // overlap must be enough.
        iou_first: 0.25,
        iou_second: 0.15,
        iou_rescue: 0.15,
        confirm_frames: 2,
        buffer_frames: (BRIDGE_S as f32 * fps).ceil().max(1.0) as u32,
        score_alpha: 0.6,
    })
}

fn area_report(hours: &[(u32, &Hour)], i: usize, id: &str, label: &str) -> AreaReport {
    let rows: Vec<HourRow> = hours
        .iter()
        .filter_map(|(hour, h)| {
            let c = h.cells.get(i)?;
            Some(HourRow {
                hour: *hour,
                watched_minutes: round(h.watched_s / 60.0),
                people_minutes: round(c.person_s / 60.0),
                average_people: round(c.person_s / h.watched_s.max(0.001)),
                most_people: c.peak(),
                visits: c.visits,
            })
        })
        .collect();
    // Summed before rounding, so many short hours don't add up wrongly.
    let total: f64 = hours
        .iter()
        .filter_map(|(_, h)| h.cells.get(i))
        .map(|c| c.person_s)
        .sum();
    AreaReport {
        id: id.to_string(),
        label: label.to_string(),
        people_minutes: round(total / 60.0),
        busiest_hour: rows
            .iter()
            .filter(|r| r.people_minutes > 0.0)
            .max_by(|a, b| a.people_minutes.total_cmp(&b.people_minutes))
            .map(|r| BusiestHour {
                hour: r.hour,
                people_minutes: r.people_minutes,
            }),
        hours: rows,
    }
}
