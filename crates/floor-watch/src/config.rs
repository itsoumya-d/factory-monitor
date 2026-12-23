//! What to watch: read from a JSON file, checked before anything runs.

use std::collections::BTreeSet;

use chrono::{FixedOffset, NaiveTime};
use common_types::CameraId;
use inference_engine::MaskPolygon;
use serde::{Deserialize, Serialize};
use site_scan::camera::{Distortion, Intrinsics};
use site_scan::metrology::FloorCalibration;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("The areas file can't be read: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}

fn invalid<T>(why: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError::Invalid(why.into()))
}

/// Unknown keys are refused everywhere, so that a misspelt `no_go` can't
/// silently switch an alert off.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchConfig {
    pub camera: String,
    /// Size of the pictures the outlines were drawn on, `[width, height]`.
    pub picture: [u32; 2],
    /// Pictures looked at per second.
    #[serde(default = "five")]
    pub pictures_per_second: f32,
    /// Local time minus UTC. A fixed offset: it does not follow summer time.
    pub utc_offset_minutes: i32,
    /// Lowest detector score that counts as a person.
    #[serde(default = "default_score")]
    pub min_score: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_hours: Option<WorkingHours>,
    /// Ties the picture to the floor. Needed only for areas given in metres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor: Option<FloorMarks>,
    #[serde(default)]
    pub areas: Vec<Area>,
    #[serde(default)]
    pub shelves: Vec<Shelf>,
    /// How long a shelf must look different before someone is told.
    #[serde(default = "ten")]
    pub shelf_settle_seconds: f32,
}

fn five() -> f32 {
    5.0
}
fn ten() -> f32 {
    10.0
}
fn default_score() -> f32 {
    common_types::CONF_DEFAULT
}

/// People seen outside these local times raise an alert. An end before the
/// start means a shift over midnight.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkingHours {
    pub start: NaiveTime,
    pub end: NaiveTime,
}

impl WorkingHours {
    pub fn contains(&self, t: NaiveTime) -> bool {
        if self.start < self.end {
            t >= self.start && t < self.end
        } else {
            t >= self.start || t < self.end
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Area {
    pub id: String,
    pub label: String,
    pub outline: Outline,
    /// Raise an alert whenever someone is in it.
    #[serde(default)]
    pub no_go: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outline {
    /// Corners in the picture.
    Pixels(Vec<[f32; 2]>),
    /// Corners on the floor, in the metres of `floor.marks`.
    Metres(Vec<[f32; 2]>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shelf {
    pub id: String,
    pub label: String,
    /// Corners of what is watched, in the picture.
    pub pixels: Vec<[f32; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloorMarks {
    /// Horizontal viewing angle of the camera, from its data sheet.
    pub lens_angle_deg: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens: Option<Distortion>,
    /// At least four, spread over the floor.
    pub marks: Vec<FloorMark>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloorMark {
    pub pixel: [f64; 2],
    pub metres: [f64; 2],
}

/// Turns the bottom of a person's box into a place on the floor.
#[derive(Debug, Clone)]
pub(crate) struct Floor {
    calibration: FloorCalibration,
    intrinsics: Intrinsics,
    lens: Option<Distortion>,
}

impl Floor {
    fn new(m: &FloorMarks, picture: [u32; 2]) -> Result<Self, ConfigError> {
        if !(m.lens_angle_deg > 1.0 && m.lens_angle_deg < 170.0) {
            return invalid("The lens angle must be between 1 and 170 degrees.");
        }
        let intrinsics = Intrinsics::from_hfov(
            picture[0] as usize,
            picture[1] as usize,
            m.lens_angle_deg.to_radians(),
        );
        let straight = |px| match &m.lens {
            Some(lens) => intrinsics.undistort_point(px, lens),
            None => px,
        };
        let marks: Vec<_> = m
            .marks
            .iter()
            .map(|k| (straight(k.pixel), k.metres))
            .collect();
        let calibration = FloorCalibration::from_floor_points(&marks, &intrinsics)
            .map_err(|e| ConfigError::Invalid(e.to_string()))?;
        Ok(Self {
            calibration,
            intrinsics,
            lens: m.lens,
        })
    }

    pub(crate) fn place(&self, feet_px: [f32; 2]) -> Option<[f32; 2]> {
        // Boxes measure from the picture's corner, the camera model from the
        // middle of its first pixel.
        let mut px = feet_px.map(|v| f64::from(v) - 0.5);
        if let Some(lens) = &self.lens {
            px = self.intrinsics.undistort_point(px, lens);
        }
        self.calibration
            .floor_point(px)
            .map(|p| p.map(|v| v as f32))
    }
}

/// An area ready for use.
#[derive(Debug, Clone)]
pub(crate) struct Zone {
    pub polygon: MaskPolygon,
    pub on_floor: bool,
}

/// Parts of the config that take work to prepare.
#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub camera: CameraId,
    pub offset: FixedOffset,
    pub floor: Option<Floor>,
    pub zones: Vec<Zone>,
}

impl WatchConfig {
    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        let config: Self = serde_json::from_str(text)?;
        config.prepare()?;
        Ok(config)
    }

    pub(crate) fn prepare(&self) -> Result<Prepared, ConfigError> {
        let [w, h] = self.picture;
        if !(64..=4096).contains(&w) || !(36..=4096).contains(&h) {
            return invalid("The picture size must be between 64x36 and 4096x4096.");
        }
        if !(self.pictures_per_second > 0.0 && self.pictures_per_second <= 60.0) {
            return invalid("Pictures per second must be above 0 and at most 60.");
        }
        if !common_types::CONF_SAFE_RANGE.contains(&self.min_score) {
            return invalid("The lowest score must be between 0.25 and 0.85.");
        }
        if !(1.0..=3600.0).contains(&self.shelf_settle_seconds) {
            return invalid("The shelf settling time must be between 1 and 3600 seconds.");
        }
        if self.working_hours.is_some_and(|w| w.start == w.end) {
            return invalid("Working hours must not start and end at the same time.");
        }
        let offset = self
            .utc_offset_minutes
            .checked_mul(60)
            .and_then(FixedOffset::east_opt)
            .ok_or_else(|| {
                ConfigError::Invalid("The offset from UTC must be less than a day.".to_string())
            })?;
        let camera = CameraId::try_new(self.camera.trim())
            .map_err(|_| ConfigError::Invalid("The camera needs a name.".to_string()))?;

        let mut ids = BTreeSet::new();
        let names = self.areas.iter().map(|a| (&a.id, &a.label));
        for (id, label) in names.chain(self.shelves.iter().map(|s| (&s.id, &s.label))) {
            if id.trim().is_empty() || label.trim().is_empty() {
                return invalid("Every area and shelf needs an id and a label.");
            }
            if !ids.insert(id) {
                return invalid(format!("The id \"{id}\" is used twice."));
            }
            // Repo rule: labels must not describe how people feel.
            compliance_guard::article5::scan_prompt(label).map_err(|e| {
                ConfigError::Invalid(format!("The label \"{label}\" is refused: {e}"))
            })?;
        }

        let floor = match &self.floor {
            Some(marks) => Some(Floor::new(marks, self.picture)?),
            None => None,
        };
        let mut zones = Vec::with_capacity(self.areas.len());
        for a in &self.areas {
            let (points, on_floor) = match &a.outline {
                Outline::Pixels(p) => {
                    self.inside_picture(&a.label, p)?;
                    (p, false)
                }
                Outline::Metres(_) if floor.is_none() => {
                    return invalid(format!(
                        "\"{}\" is drawn in metres, so the file needs floor marks.",
                        a.label
                    ));
                }
                Outline::Metres(p) => (p, true),
            };
            zones.push(Zone {
                polygon: polygon(&a.label, points)?,
                on_floor,
            });
        }
        for s in &self.shelves {
            self.inside_picture(&s.label, &s.pixels)?;
            polygon(&s.label, &s.pixels)?;
        }
        Ok(Prepared {
            camera,
            offset,
            floor,
            zones,
        })
    }

    fn inside_picture(&self, label: &str, points: &[[f32; 2]]) -> Result<(), ConfigError> {
        let [w, h] = self.picture.map(|v| v as f32);
        let ok = |p: &[f32; 2]| (0.0..=w).contains(&p[0]) && (0.0..=h).contains(&p[1]);
        if points.iter().all(ok) {
            Ok(())
        } else {
            invalid(format!("\"{label}\" has a corner outside the picture."))
        }
    }
}

fn polygon(label: &str, points: &[[f32; 2]]) -> Result<MaskPolygon, ConfigError> {
    let twice_area: f32 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum();
    // Also refuses corners that are not numbers.
    if points.len() < 3 || !(twice_area.abs() > 1e-3 && twice_area.is_finite()) {
        return invalid(format!(
            "\"{label}\" needs at least three corners that enclose something."
        ));
    }
    MaskPolygon::try_new(points.to_vec()).map_err(|e| ConfigError::Invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    const GOOD: &str = r#"{
        "camera": "yard", "picture": [768, 576], "utc_offset_minutes": 330,
        "working_hours": {"start": "08:00:00", "end": "18:00:00"},
        "areas": [{"id": "a", "label": "Path", "no_go": true,
                   "outline": {"pixels": [[0,0],[100,0],[100,100]]}}],
        "shelves": [{"id": "s", "label": "Rack", "pixels": [[200,200],[300,200],[300,300]]}]
    }"#;

    fn why(from: &str, to: &str) -> String {
        assert!(GOOD.contains(from));
        WatchConfig::from_json(&GOOD.replace(from, to))
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn a_good_file_reads_with_defaults() {
        let c = WatchConfig::from_json(GOOD).unwrap();
        assert_eq!(c.pictures_per_second, 5.0);
        assert_eq!(c.min_score, 0.45);
        let again = WatchConfig::from_json(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(again, c);
        WatchConfig::from_json(include_str!("../examples/yard.json")).unwrap();
    }

    #[test]
    fn mistakes_are_refused_in_plain_words() {
        assert!(why("no_go", "nogo").contains("nogo"), "misspelt key");
        assert!(why("[100,100]]}", "[900,100]]}").contains("outside the picture"));
        assert!(why("[100,0],[100,100]", "[1,1],[2,2]").contains("enclose"));
        assert!(why("pixels\": [[0,0]", "metres\": [[0,0]").contains("floor marks"));
        assert!(why("\"id\": \"s\"", "\"id\": \"a\"").contains("used twice"));
        assert!(why("18:00:00", "08:00:00").contains("same time"));
        assert!(why("Path", "Happy corner").contains("refused"));
        assert!(why("330", "99999999").contains("less than a day"));
    }

    #[test]
    fn a_shift_over_midnight_is_open_on_both_sides() {
        let t = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap();
        let night = WorkingHours {
            start: t(22),
            end: t(6),
        };
        assert!(night.contains(t(23)) && night.contains(t(2)));
        assert!(!night.contains(t(6)) && !night.contains(t(12)));
        let day = WorkingHours {
            start: t(8),
            end: t(18),
        };
        assert!(day.contains(t(8)) && !day.contains(t(18)) && !day.contains(t(3)));
    }
}
