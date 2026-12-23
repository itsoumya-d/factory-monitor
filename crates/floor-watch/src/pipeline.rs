//! Camera, detector and [`FloorWatch`] in one loop.

use common_types::{DetectorThresholds, VisionDetector};
use ingestion_cctv::{SourceAdapter, backoff_delay};

use chrono::Utc;

use crate::report::{Alert, DailyReport};
use crate::watch::{FloorWatch, WatchError};

/// Failures in a row after which the detector counts as broken.
const MAX_DETECTOR_FAILURES: u32 = 20;
/// Tracking has its own limits, so this field of the thresholds is unused here.
const TRACK_BUFFER_UNUSED: u16 = common_types::TRACK_BUFFER_DEFAULT;

#[derive(Debug)]
pub enum Step {
    /// One frame was looked at.
    Watched {
        alerts: Vec<Alert>,
        finished_day: Option<DailyReport>,
    },
    /// The camera or the detector failed. The next step tries again; the time
    /// in between is reported as not watched.
    Trouble {
        what: String,
        finished_day: Option<DailyReport>,
    },
    /// The recording is over.
    Ended,
}

pub struct Pipeline<S, D> {
    source: S,
    detector: D,
    floor: FloorWatch,
    /// Live cameras follow the clock on the wall, recordings their own.
    live: bool,
    camera_failures: u32,
    detector_failures: u32,
}

impl<S: SourceAdapter, D: VisionDetector> Pipeline<S, D> {
    pub async fn start(
        source: S,
        mut detector: D,
        floor: FloorWatch,
        live: bool,
    ) -> Result<Self, WatchError> {
        detector
            .warm()
            .await
            .map_err(|e| WatchError::Detector(e.to_string()))?;
        Ok(Self {
            source,
            detector,
            floor,
            live,
            camera_failures: 0,
            detector_failures: 0,
        })
    }

    pub fn floor(&self) -> &FloorWatch {
        &self.floor
    }

    /// Takes the next frame. Safe to abandon while it waits for the camera.
    pub async fn step(&mut self) -> Result<Step, WatchError> {
        if self.camera_failures > 0 {
            tokio::time::sleep(backoff_delay(self.camera_failures)).await;
        }
        let frame = match self.source.next_frame().await {
            None => return Ok(Step::Ended),
            Some(Err(e)) => {
                // A recording that breaks off has nothing to wait for.
                self.camera_failures = if self.live {
                    self.camera_failures.saturating_add(1)
                } else {
                    0
                };
                return Ok(self.trouble(e.to_string()));
            }
            Some(Ok(frame)) => frame,
        };
        self.camera_failures = 0;
        let iou = common_types::IOU_DEFAULT;
        let thresholds = DetectorThresholds {
            conf_threshold: self.floor.config().min_score,
            iou_threshold: iou,
            track_buffer_frames: TRACK_BUFFER_UNUSED,
        };
        let found = match self.detector.detect(&frame, thresholds).await {
            Ok(found) => found,
            Err(e) => {
                self.detector_failures += 1;
                if self.detector_failures >= MAX_DETECTOR_FAILURES {
                    return Err(WatchError::Detector(e.to_string()));
                }
                return Ok(self.trouble(e.to_string()));
            }
        };
        self.detector_failures = 0;
        let seen = self.floor.observe(&frame, &found.detections)?;
        Ok(Step::Watched {
            alerts: seen.alerts,
            finished_day: seen.finished_day,
        })
    }

    fn trouble(&mut self, what: String) -> Step {
        let finished_day = if self.live {
            self.floor.close_day(Utc::now())
        } else {
            None
        };
        Step::Trouble { what, finished_day }
    }
}
