//! The loop around camera and detector, with both of them scripted.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::VecDeque;

use async_trait::async_trait;
use chrono::{DateTime, Duration, TimeZone, Utc};
use common_types::{
    CameraId, DetectError, DetectOutput, Detection, DetectorThresholds, EdgeStamp, FrameView,
    ModelVersion, PixelFormat, VisionDetector,
};
use floor_watch::{DetectorNote, FloorWatch, Pipeline, Step, WatchConfig, WatchError};
use inference_engine::ScriptedVisionDetector;
use ingestion_cctv::{CctvError, SourceAdapter};

fn floor() -> FloorWatch {
    let c = r#"{"camera": "hall", "picture": [64, 36], "utc_offset_minutes": 0,
        "areas": [{"id": "a", "label": "Bay",
                   "outline": {"pixels": [[0,0],[64,0],[64,36],[0,36]]}}]}"#;
    let note = DetectorNote {
        name: "a script".into(),
        limits: vec![],
    };
    FloorWatch::new(WatchConfig::from_json(c).unwrap(), note).unwrap()
}

fn start() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 10, 0, 0).unwrap()
}

/// `Some(second)` is a frame at that second, `None` a failure.
struct Camera(VecDeque<Option<f64>>);

#[async_trait]
impl SourceAdapter for Camera {
    async fn next_frame(&mut self) -> Option<Result<FrameView, CctvError>> {
        Some(match self.0.pop_front()? {
            Some(s) => Ok(FrameView {
                camera_id: CameraId::try_new("hall").unwrap(),
                ts: EdgeStamp::new(
                    start() + Duration::milliseconds((s * 1000.0) as i64),
                    0,
                    0,
                    true,
                ),
                width: 64,
                height: 36,
                format: PixelFormat::Bgr8,
                data: vec![100; 64 * 36 * 3],
            }),
            None => Err(CctvError::CameraStalled {
                camera: "hall".into(),
                seconds: 10,
            }),
        })
    }
}

fn frames(from: f64, n: usize) -> impl Iterator<Item = Option<f64>> {
    (0..n).map(move |i| Some(from + i as f64 * 0.5))
}

const SOMEONE: Detection = Detection {
    bbox_xyxy: [20.0, 5.0, 30.0, 30.0],
    score: 0.9,
    class_id: 0,
};

fn script(n: usize) -> ScriptedVisionDetector {
    ScriptedVisionDetector::new(
        ModelVersion::try_new("script").unwrap(),
        vec![vec![SOMEONE]; n],
    )
}

#[tokio::test(start_paused = true)]
async fn a_lost_camera_is_retried_and_shows_as_not_watched() {
    let script_ = frames(0.0, 61)
        .chain([None, None, None])
        .chain(frames(90.0, 61));
    let camera = Camera(script_.collect());
    let mut p = Pipeline::start(camera, script(122), floor(), true)
        .await
        .unwrap();
    let (mut watched, mut troubles) = (0, 0);
    let began = tokio::time::Instant::now();
    loop {
        match p.step().await.unwrap() {
            Step::Watched { .. } => watched += 1,
            Step::Trouble { what, .. } => {
                troubles += 1;
                assert_eq!(what, "camera 'hall' sent no picture for 10 seconds");
            }
            Step::Ended => break,
        }
    }
    assert_eq!((watched, troubles), (122, 3));
    assert_eq!(
        began.elapsed().as_secs(),
        1 + 2 + 4,
        "waits longer each time"
    );
    let r = p.floor().report_so_far().unwrap();
    assert!((r.watched_minutes - 1.0).abs() < 0.01, "{r:?}");
    assert!((r.areas[0].people_minutes - 1.0).abs() < 0.02, "{r:?}");
    assert_eq!(r.not_watched.len(), 2);
}

struct Broken {
    good: u32,
}

#[async_trait]
impl VisionDetector for Broken {
    fn version(&self) -> ModelVersion {
        ModelVersion::try_new("broken").unwrap()
    }
    async fn detect(
        &mut self,
        _: &FrameView,
        _: DetectorThresholds,
    ) -> Result<DetectOutput, DetectError> {
        if self.good == 0 {
            return Err(DetectError::Backend("no usable scores".into()));
        }
        self.good -= 1;
        Ok(DetectOutput::default())
    }
    async fn warm(&mut self) -> Result<(), DetectError> {
        Ok(())
    }
}

#[tokio::test]
async fn a_broken_detector_stops_the_watch_instead_of_seeing_nobody() {
    let camera = Camera(frames(0.0, 200).collect());
    let mut p = Pipeline::start(camera, Broken { good: 10 }, floor(), false)
        .await
        .unwrap();
    let err = loop {
        match p.step().await {
            Ok(Step::Ended) => panic!("went on without a detector"),
            Ok(_) => {}
            Err(e) => break e,
        }
    };
    assert!(matches!(err, WatchError::Detector(_)), "{err}");
    let r = p.floor().report_so_far().unwrap();
    assert!(
        r.watched_minutes < 0.1,
        "failed frames are not watched time"
    );
}
