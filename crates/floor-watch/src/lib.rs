//! Floor watch: one fixed camera in, people-minutes per area, alerts and a
//! daily report out.
//!
//! ```text
//! camera -> person detector -> tracker -> feet on the floor -> areas -> hours -> report
//!                                    \-> shelf before / after a person ----> alerts
//! ```
//!
//! [`FloorWatch`] does the counting and knows nothing about cameras or models.
//! [`Pipeline`] joins it to a video source and a detector. The `floor-watch`
//! program (feature `run`) uses `ffmpeg` and YOLOX.
//!
//! # Measured
//!
//! With YOLOX-S at the default score of 0.45, on `vtest.avi` (OpenCV's sample
//! of a fixed yard camera, 768x576, people mostly 55 to 125 pixels tall). That
//! is one easy outdoor scene, not a factory. People were counted by eye in 16
//! evenly spaced pictures.
//!
//! | People in the picture | Found | Missed | False |
//! |---|---|---|---|
//! | as filmed | 90 of 103 (87 %) | 13 | 0 |
//! | shrunk to 1/2 (about 40 px tall) | 87 (84 %) | 16 | 1 |
//! | shrunk to 1/3 (about 27 px) | 56 (54 %) | 47 | 1 |
//! | shrunk to 1/4 (about 20 px) | 19 (18 %) | 84 | 0 |
//!
//! - All 13 missed people were mostly hidden by a sign, a car or another
//!   person, or cut off by the picture's edge. Nobody in plain sight was missed.
//! - The count was exact in 6 of the 16 pictures and low in the other 10.
//! - People-minutes for the 80 seconds: 8.1, against about 8.5 by eye.
//! - A score of 0.35 finds 64 % at 1/3 size, for two false boxes in 16 pictures
//!   at full size.
//! - Speed on four CPU cores: 64 ms a picture when the machine was free, more
//!   than twice that when it was busy.
//! - Shelves: 260 made-up shelf outlines all over the untouched video raised no
//!   alert. Objects drawn into the video and then removed were noticed at every
//!   spot that could be checked (39) when they filled 6 % of the outline, at 34 of
//!   them at 4 %, and at none at 2 %. Dimming the picture to 60 % or 40 %
//!   raised nothing. Brightening it by 40 %, which overexposes it, raised 9
//!   false alerts at 64 spots.
//!
//! # What it can't do
//!
//! - **It can't know intent.** It never says "theft". It says that a shelf
//!   looks different, or that a person was in an area, and asks someone to look.
//! - **It sees only what the detector sees**, see above. A dummy or a coat on a
//!   hook can count as a person.
//! - **It counts people-minutes, not workers.** The same person coming back is
//!   not recognised, on purpose.
//! - **Feet must be visible** for a place on the floor to be right. When a
//!   machine hides the feet, the person is placed too far away.
//! - **Shelf alerts need fairly steady light.** A change of the whole room's
//!   light is taken out. A patch of sun or a shadow that moves onto the shelf is
//!   not. Things that are small or have the colour of what is behind them go
//!   unnoticed, and a shelf that always has people in front of it is never
//!   checked; the report says for how long each shelf could be.
//! - **Nothing is kept across a restart.** The day then starts again from zero,
//!   and the report says which part of it was not watched.
//!
//! # Privacy
//!
//! No faces, no names, no pictures. Tracks are numbers that live in memory for
//! seconds and never leave this crate; every output is per area and hour. If
//! only one person ever works in an area, its numbers are still about that
//! person, so staff should be told about the camera.

mod config;
mod ledger;
mod people;
mod pipeline;
mod report;
mod shelf;
mod watch;

pub use config::{
    Area, ConfigError, FloorMark, FloorMarks, Outline, Shelf, WatchConfig, WorkingHours,
};
pub use pipeline::{Pipeline, Step};
pub use report::{
    Alert, AlertKind, AreaReport, BusiestHour, DailyReport, DetectorNote, HourRow, ShelfReport,
    Span,
};
pub use watch::{FloorWatch, Observed, WatchError};
