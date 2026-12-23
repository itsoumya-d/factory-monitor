//! What the owner relies on: the minutes add up, gaps are never read as an
//! empty floor, alerts say what was seen and nothing more.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use chrono::{DateTime, Duration, TimeZone, Utc};
use common_types::{CameraId, Detection, EdgeStamp, FrameView, PixelFormat};
use floor_watch::{
    Alert, AlertKind, DailyReport, DetectorNote, FloorWatch, WatchConfig, WatchError,
};
use site_scan::camera::{Intrinsics, Pose};

const W: usize = 160;
const H: usize = 120;
/// Between pictures: 5 a second, or 2 in the shelf tests to save time.
const MS: i64 = 200;
const SHELF_MS: i64 = 500;

/// Two areas side by side in the lower half, a shelf in the upper left.
fn config() -> WatchConfig {
    WatchConfig::from_json(
        r#"{
        "camera": "hall", "picture": [160, 120], "utc_offset_minutes": 330,
        "areas": [
            {"id": "pack", "label": "Packing",
             "outline": {"pixels": [[0,60],[80,60],[80,120],[0,120]]}},
            {"id": "press", "label": "Press pit", "no_go": true,
             "outline": {"pixels": [[80,60],[160,60],[160,120],[80,120]]}}
        ],
        "shelves": [{"id": "rack", "label": "Tool rack",
             "pixels": [[10,5],[70,5],[70,45],[10,45]]}]
    }"#,
    )
    .unwrap()
}

/// 10:00 in India on 23 December 2026.
fn ten() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 4, 30, 0).unwrap()
}

/// Someone whose feet are at `x, y`.
fn person(x: f32, y: f32) -> Detection {
    Detection {
        bbox_xyxy: [x - 8.0, y - 40.0, x + 8.0, y],
        score: 0.9,
        class_id: 0,
    }
}

#[derive(Clone, Copy)]
struct Room {
    light: f32,
    haze: f32,
    /// Is the red box still on the shelf?
    boxed: bool,
    /// The camera was turned by this many pixels.
    turned: usize,
    /// Someone the detector doesn't see stands before the shelf, at this x.
    ghost: Option<usize>,
}

const ROOM: Room = Room {
    light: 1.0,
    haze: 0.0,
    boxed: true,
    turned: 0,
    ghost: None,
};

struct Sim {
    floor: FloorWatch,
    now: DateTime<Utc>,
    tick: u64,
    ms: i64,
    alerts: Vec<Alert>,
    days: Vec<DailyReport>,
}

impl Sim {
    fn new(config: WatchConfig) -> Self {
        let note = DetectorNote {
            name: "a script".into(),
            limits: vec![],
        };
        Self {
            ms: if config.shelves.is_empty() {
                MS
            } else {
                SHELF_MS
            },
            floor: FloorWatch::new(config, note).unwrap(),
            now: ten(),
            tick: 0,
            alerts: vec![],
            days: vec![],
        }
    }

    fn picture(&self, room: Room) -> FrameView {
        let plain = self.floor.config().shelves.is_empty();
        let mut data = vec![90; if plain { W * H * 3 } else { 0 }];
        for y in 0..if plain { 0 } else { H } {
            for x in room.turned..W + room.turned {
                // A wall with a pattern, bars of the rack, a red box, noise.
                let mut bgr =
                    [90.0, 100.0, 110.0].map(|v| v + ((x / 16 + y / 12) % 3) as f32 * 22.0);
                if (5..45).contains(&y) && (10..70).contains(&x) && y % 20 < 4 {
                    bgr = [40.0; 3];
                }
                if room.boxed && (26..36).contains(&y) && (40..52).contains(&x) {
                    bgr = [40.0, 30.0, 190.0];
                }
                if room
                    .ghost
                    .is_some_and(|g| (g..g + 18).contains(&x) && y < 70)
                {
                    bgr = [20.0, 25.0, 30.0];
                }
                let noise = ((x * 7919 + y * 104_729 + self.tick as usize * 31) % 13) as f32 - 6.0;
                data.extend(
                    bgr.map(|v| (v * room.light + room.haze + noise).clamp(0.0, 255.0) as u8),
                );
            }
        }
        FrameView {
            camera_id: CameraId::try_new("hall").unwrap(),
            ts: EdgeStamp::new(self.now, self.tick, 0, true),
            width: W as u32,
            height: H as u32,
            format: PixelFormat::Bgr8,
            data,
        }
    }

    fn show(&mut self, room: Room, people: &[Detection]) {
        let frame = self.picture(room);
        let seen = self.floor.observe(&frame, people).unwrap();
        self.alerts.extend(seen.alerts);
        self.days.extend(seen.finished_day);
        self.now += Duration::milliseconds(self.ms);
        self.tick += 1;
    }

    fn run(&mut self, seconds: i64, room: Room, people: &[Detection]) {
        for _ in 0..seconds * 1000 / self.ms {
            self.show(room, people);
        }
    }

    fn report(&self) -> DailyReport {
        self.floor.report_so_far().unwrap()
    }
}

fn no_shelf() -> WatchConfig {
    WatchConfig {
        shelves: vec![],
        ..config()
    }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02
}

#[test]
fn minutes_add_up_per_area() {
    let mut s = Sim::new(no_shelf());
    s.run(60, ROOM, &[person(20.0, 100.0), person(50.0, 100.0)]);
    s.run(30, ROOM, &[person(20.0, 100.0)]);
    s.run(30, ROOM, &[]);
    let r = s.report();
    assert!(near(r.watched_minutes, 2.0), "{r:?}");
    let pack = &r.areas[0];
    assert!(near(pack.people_minutes, 2.5), "{pack:?}");
    assert_eq!(pack.hours.len(), 1);
    let h = &pack.hours[0];
    assert_eq!((h.hour, h.most_people, h.visits), (10, 2, 2));
    assert!(near(h.average_people, 1.25), "{h:?}");
    assert_eq!(pack.busiest_hour.unwrap().hour, 10);
    assert!(near(r.areas[1].people_minutes, 0.0));
    assert!(r.areas[1].busiest_hour.is_none());
    assert!(near(r.whole_view.people_minutes, 2.5));
    assert!(s.alerts.is_empty());
}

#[test]
fn short_drop_outs_neither_split_a_visit_nor_lose_time() {
    let mut s = Sim::new(no_shelf());
    let who = [person(120.0, 100.0)];
    for i in 0..300 {
        // Every seventh frame is missed, and once a stretch of 2.4 s.
        let missed = i % 7 == 3 || (150..162).contains(&i);
        s.show(ROOM, if missed { &[] } else { &who });
    }
    let pit = &s.report().areas[1];
    assert!(near(pit.people_minutes, 1.0), "{pit:?}");
    assert_eq!(pit.hours[0].visits, 1);
    assert_eq!(s.alerts.len(), 1, "one stay, one alert");
}

#[test]
fn nobody_is_counted_after_leaving() {
    let mut s = Sim::new(no_shelf());
    s.run(12, ROOM, &[person(20.0, 100.0)]);
    s.run(12, ROOM, &[]);
    s.run(12, ROOM, &[person(20.0, 100.0)]);
    let pack = &s.report().areas[0];
    assert!(near(pack.people_minutes, 0.4), "{pack:?}");
    assert_eq!(pack.hours[0].visits, 2);
}

#[test]
fn a_camera_gap_is_not_an_empty_floor() {
    let mut s = Sim::new(no_shelf());
    let who = [person(20.0, 100.0)];
    s.run(60, ROOM, &who);
    let gone = s.now;
    s.now += Duration::minutes(20);
    let back = s.now;
    s.run(60, ROOM, &who);
    let r = s.report();
    assert!(near(r.watched_minutes, 2.0), "{r:?}");
    assert!(near(r.areas[0].people_minutes, 2.0), "nothing made up");
    assert!(near(r.areas[0].hours[0].average_people, 1.0));
    // Midnight to ten, then the gap.
    assert_eq!(r.not_watched.len(), 2);
    let gap = r.not_watched[1];
    assert!((gap.from.to_utc() - gone).num_milliseconds().abs() <= MS);
    assert_eq!(gap.to.to_utc(), back);
    let text = r.to_text();
    assert!(
        text.contains("Not watched: 10:01 to 10:21. We don't know who was there."),
        "{text}"
    );
}

#[test]
fn an_unwatched_area_is_never_called_empty() {
    let floor = Sim::new(no_shelf()).floor;
    let text = floor
        .report(ten().date_naive(), ten() + Duration::hours(1))
        .to_text();
    assert!(text.contains("the camera did not watch"), "{text}");
    assert!(!text.contains("nobody was seen"), "{text}");
}

#[test]
fn hours_and_days_split_on_the_local_clock() {
    let mut s = Sim::new(no_shelf());
    // 23:59 in India.
    s.now = ten() + Duration::hours(13) + Duration::minutes(59);
    s.run(120, ROOM, &[person(120.0, 100.0)]);
    assert_eq!(s.days.len(), 1);
    let old = &s.days[0];
    assert_eq!(old.date.to_string(), "2026-12-23");
    assert_eq!(old.until.to_rfc3339(), "2026-12-24T00:00:00+05:30");
    assert!(near(old.whole_view.people_minutes, 1.0), "{old:?}");
    assert_eq!(old.whole_view.hours[0].hour, 23);
    let new = s.report();
    assert_eq!(new.date.to_string(), "2026-12-24");
    assert!(near(new.whole_view.people_minutes, 1.0), "{new:?}");
    assert_eq!(new.whole_view.hours[0].hour, 0);
    assert_eq!((old.alerts.len(), new.alerts.len()), (1, 1), "in both days");
    assert!(new.alerts[0].message.starts_with("From 23:59:00 to 00:0"));
    assert!(new.not_watched.is_empty(), "{:?}", new.not_watched);
}

#[test]
fn a_no_go_alert_is_raised_once_and_keeps_its_times() {
    let mut s = Sim::new(no_shelf());
    s.show(ROOM, &[person(120.0, 100.0)]);
    s.run(10, ROOM, &[]);
    assert!(s.alerts.is_empty(), "one flicker is not a person");
    let from = s.now;
    s.run(20, ROOM, &[person(120.0, 100.0)]);
    s.run(30, ROOM, &[]);
    s.run(5, ROOM, &[person(120.0, 100.0)]);
    assert_eq!(s.alerts.len(), 1, "back within a minute is the same alert");
    assert_eq!(s.alerts[0].kind, AlertKind::PersonInNoGoArea);
    let end = s.now;
    s.run(90, ROOM, &[]);
    s.run(5, ROOM, &[person(120.0, 100.0)]);
    assert_eq!(s.alerts.len(), 2);

    let r = s.report();
    assert_eq!(r.alerts.len(), 2);
    let a = &r.alerts[0];
    assert!((a.from.to_utc() - from).num_milliseconds() <= MS);
    assert!((end - a.until.to_utc()).num_milliseconds() <= MS);
    assert!(a.message.contains("\"Press pit\""), "{}", a.message);
}

#[test]
fn people_outside_working_hours_are_flagged() {
    let mut c = no_shelf();
    c.working_hours = serde_json::from_str(r#"{"start": "08:00", "end": "10:01"}"#).unwrap();
    let mut s = Sim::new(c);
    s.run(50, ROOM, &[person(20.0, 100.0)]);
    assert!(s.alerts.is_empty());
    s.run(20, ROOM, &[person(20.0, 100.0)]);
    assert_eq!(s.alerts.len(), 1);
    let a = &s.alerts[0];
    assert_eq!(a.kind, AlertKind::PersonOutsideWorkingHours);
    assert!(
        a.message.starts_with("From 10:01:00 to 10:01:01"),
        "{}",
        a.message
    );
}

// ---- Shelf ------------------------------------------------------------------

/// Stands in front of the rack.
fn at_rack() -> [Detection; 1] {
    [Detection {
        bbox_xyxy: [35.0, 10.0, 55.0, 80.0],
        score: 0.9,
        class_id: 0,
    }]
}

fn shelf_alerts(s: &Sim) -> Vec<&Alert> {
    s.alerts
        .iter()
        .filter(|a| a.kind == AlertKind::ShelfLooksDifferent)
        .collect()
}

const EMPTY: Room = Room {
    boxed: false,
    ..ROOM
};

#[test]
fn something_taken_is_reported_without_blame() {
    let mut s = Sim::new(config());
    s.run(20, ROOM, &[]);
    s.run(8, ROOM, &at_rack());
    let left = s.now;
    s.run(8, EMPTY, &[]);
    assert!(shelf_alerts(&s).is_empty(), "not before it has settled");
    s.run(10, EMPTY, &[]);
    let found = shelf_alerts(&s);
    assert_eq!(found.len(), 1);
    let a = found[0];
    assert!((a.from.to_utc() - left).num_seconds() <= 4, "{a:?}");
    assert!(a.message.contains("A person was near it"), "{}", a.message);
    assert!(
        a.message
            .contains("can't tell what was taken, moved or put there, or why")
    );
    s.run(60, EMPTY, &[]);
    assert_eq!(shelf_alerts(&s).len(), 1, "told once");

    s.run(5, EMPTY, &at_rack());
    s.run(20, ROOM, &[]);
    assert_eq!(shelf_alerts(&s).len(), 2, "putting it back is a change too");
    let r = s.report();
    assert!(r.shelves[0].clear_minutes > 1.0);
    let said = r.to_text().to_lowercase() + &serde_json::to_string(&r).unwrap().to_lowercase();
    for word in ["theft", "thief", "steal", "stole", "suspect", "track"] {
        assert!(!said.contains(word), "{word}");
    }
}

#[test]
fn a_person_who_takes_nothing_raises_nothing() {
    let mut s = Sim::new(config());
    s.run(20, ROOM, &[]);
    for _ in 0..3 {
        s.run(8, ROOM, &at_rack());
        s.run(20, ROOM, &[]);
    }
    assert!(s.alerts.is_empty(), "{:?}", s.alerts);
}

#[test]
fn light_changes_raise_nothing() {
    let mut s = Sim::new(config());
    s.run(20, ROOM, &[]);
    let looks = [
        (0.55, 0.0),
        (1.25, 10.0),
        (1.0, 40.0),
        (0.02, 0.0), // lights out
        (1.0, 0.0),
    ];
    for (light, haze) in looks {
        // Once with nobody there, once while a person is in the way.
        let room = Room {
            light,
            haze,
            ..ROOM
        };
        s.run(25, room, &[]);
        s.run(5, room, &at_rack());
        s.run(20, ROOM, &[]);
    }
    // Dusk: a slow fade to a third over two minutes.
    for i in 0..240 {
        let light = 1.0 - 0.65 * i as f32 / 240.0;
        s.show(Room { light, ..ROOM }, &[]);
    }
    assert!(s.alerts.is_empty(), "{:?}", s.alerts);
}

#[test]
fn a_moved_camera_is_not_blamed_on_the_shelf() {
    let mut s = Sim::new(config());
    s.run(20, ROOM, &[]);
    s.run(40, Room { turned: 9, ..ROOM }, &[]);
    let found = shelf_alerts(&s);
    assert_eq!(found.len(), 1);
    let said = &found[0].message;
    assert!(said.contains("camera may have been moved"), "{said}");
    assert!(!said.contains("taken"), "{said}");
}

#[test]
fn something_taken_is_found_even_if_the_light_changed_too() {
    let mut s = Sim::new(config());
    s.run(20, ROOM, &[]);
    s.run(8, ROOM, &at_rack());
    s.run(
        20,
        Room {
            light: 0.6,
            haze: 8.0,
            ..EMPTY
        },
        &[],
    );
    assert_eq!(shelf_alerts(&s).len(), 1);
}

#[test]
fn a_change_nobody_was_seen_at_says_so() {
    let mut s = Sim::new(config());
    s.run(20, ROOM, &[]);
    s.run(20, EMPTY, &[]);
    assert_eq!(shelf_alerts(&s).len(), 1);
    assert!(s.alerts[0].message.contains("No person was seen near it"));

    // Over a camera break it can't say that.
    s.now += Duration::minutes(5);
    s.run(20, ROOM, &[]);
    let found = shelf_alerts(&s);
    assert_eq!(found.len(), 2, "the look from before the break is kept");
    assert!(
        found[1].message.contains("camera missed part"),
        "{}",
        found[1].message
    );
    assert!(!found[1].message.contains("No person"));
}

#[test]
fn someone_the_detector_misses_does_not_look_like_a_change_at_once() {
    let mut s = Sim::new(config());
    s.run(20, ROOM, &[]);
    for i in 0..12 {
        let ghost = Some(12 + 4 * (i % 5));
        s.run(2, Room { ghost, ..ROOM }, &[]);
    }
    s.run(20, ROOM, &[]);
    assert!(s.alerts.is_empty(), "{:?}", s.alerts);
}

// ---- Floor in metres, bad input ----------------------------------------------

#[test]
fn an_area_in_metres_follows_the_floor() {
    let k = Intrinsics::from_hfov(W, H, 70f64.to_radians());
    let pose = Pose::look_at([0.0, 0.0, 4.0], [0.0, 6.0, 0.0]).unwrap();
    let px = |x: f64, y: f64| k.project(pose.to_camera([x, y, 0.0])).unwrap();
    let marks: Vec<_> = [(-2.0, 4.0), (2.0, 4.0), (3.0, 9.0), (-3.0, 9.0), (0.0, 6.0)]
        .iter()
        .map(|&(x, y)| serde_json::json!({"pixel": px(x, y), "metres": [x, y]}))
        .collect();
    let c = serde_json::json!({
        "camera": "hall", "picture": [W, H], "utc_offset_minutes": 0,
        "floor": {"lens_angle_deg": 70.0, "marks": marks},
        "areas": [{"id": "a", "label": "Bay",
                   "outline": {"metres": [[-1.0, 5.0], [1.0, 5.0], [1.0, 7.0], [-1.0, 7.0]]}}]
    });
    let mut s = Sim::new(WatchConfig::from_json(&c.to_string()).unwrap());
    let stand = |x: f64, y: f64| {
        let p = px(x, y);
        person(p[0] as f32 + 0.5, p[1] as f32 + 0.5)
    };
    // Just inside opposite corners, and just outside two sides.
    s.run(30, ROOM, &[stand(-0.8, 5.2), stand(0.8, 6.8)]);
    s.run(30, ROOM, &[stand(-1.3, 6.0), stand(0.0, 7.5)]);
    let r = s.report();
    assert!(near(r.areas[0].people_minutes, 1.0), "{:?}", r.areas[0]);
    assert!(near(r.whole_view.people_minutes, 2.0));
}

#[test]
fn boxes_that_are_not_numbers_or_not_people_are_ignored() {
    let mut s = Sim::new(no_shelf());
    let mut nan_score = person(120.0, 100.0);
    nan_score.score = f32::NAN;
    let mut nan_box = person(120.0, 100.0);
    nan_box.bbox_xyxy[1] = f32::NAN;
    let mut van = person(120.0, 100.0);
    van.class_id = 7;
    s.run(10, ROOM, &[nan_score, nan_box, van]);
    assert!(near(s.report().whole_view.people_minutes, 0.0));
    assert!(s.alerts.is_empty());
}

#[test]
fn empty_damaged_and_wrong_sized_pictures_are_errors() {
    let mut s = Sim::new(config());
    let good = s.picture(ROOM);
    let mut empty = good.clone();
    (empty.width, empty.height) = (0, 0);
    empty.data.clear();
    assert!(matches!(
        s.floor.observe(&empty, &[]),
        Err(WatchError::PictureSize { got: [0, 0], .. })
    ));
    let mut cut = good.clone();
    cut.data.pop();
    assert!(matches!(
        s.floor.observe(&cut, &[]),
        Err(WatchError::BadPicture)
    ));
    assert!(s.floor.report_so_far().is_none(), "nothing was watched");
}

#[test]
fn a_clock_that_is_set_back_does_not_stop_the_count() {
    let mut s = Sim::new(no_shelf());
    let who = [person(20.0, 100.0)];
    s.run(30, ROOM, &who);
    s.now -= Duration::minutes(30);
    s.run(30, ROOM, &who);
    let r = s.report();
    assert!(near(r.watched_minutes, 1.0), "{r:?}");
    assert!(near(r.areas[0].people_minutes, 1.0), "{r:?}");
}

#[test]
fn the_report_survives_json_and_reads_well() {
    let mut s = Sim::new(config());
    s.run(70, ROOM, &[person(20.0, 100.0), person(120.0, 100.0)]);
    let r = s.report();
    let back: DailyReport = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back, r);
    let text = r.to_text();
    for line in [
        "Floor report for camera \"hall\", Wednesday 23 December 2026",
        "The camera watched for 1 minute.",
        "Packing: 1.2 people-minutes. Busiest from 10:00 to 11:00",
        "- From 10:00:00 to 10:01:09 a person was seen in \"Press pit\", a no-go area.",
        "It doesn't know who they are",
    ] {
        assert!(text.contains(line), "missing {line:?} in\n{text}");
    }
}
