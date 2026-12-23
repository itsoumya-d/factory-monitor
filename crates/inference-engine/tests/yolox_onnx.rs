//! The real model on real pictures, against boxes from an independent Python
//! run. Needs `scripts/fetch_models.sh`, `ffmpeg` and `ORT_DYLIB_PATH`, so it
//! is built only with the `onnx` feature, and then a missing piece is a
//! failure, not a skip.
#![cfg(feature = "onnx")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use chrono::{DateTime, Utc};
use common_types::{
    CameraId, DetectError, DetectorThresholds, EdgeStamp, FrameView, PixelFormat, VisionDetector,
};
use inference_engine::YoloxDetector;
use serde::Deserialize;

const SIZE: (u32, u32) = (768, 576);

#[derive(Deserialize)]
struct Fixture {
    conf: f32,
    iou: f32,
    frames: Vec<Expected>,
}

#[derive(Deserialize)]
struct Expected {
    frame: u32,
    boxes: Vec<Box_>,
}

#[derive(Deserialize)]
struct Box_ {
    class: u16,
    score: f32,
    #[serde(rename = "box")]
    xyxy: [f32; 4],
}

/// `MODELS_DIR`, or `models/` at the top of the repository.
fn model_file(name: &str) -> PathBuf {
    let dir = std::env::var_os("MODELS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models"),
        PathBuf::from,
    );
    let path = dir.join(name);
    assert!(
        path.is_file(),
        "{} is missing. Run scripts/fetch_models.sh --with-test-video first.",
        path.display()
    );
    path
}

fn video_frame(n: u32) -> FrameView {
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-i"])
        .arg(model_file("vtest.avi"))
        .args(["-vf", &format!("select=eq(n\\,{n})"), "-frames:v", "1"])
        .args(["-pix_fmt", "bgr24", "-f", "rawvideo", "pipe:1"])
        .output()
        .expect("ffmpeg is needed for this test");
    assert_eq!(out.stdout.len(), (SIZE.0 * SIZE.1 * 3) as usize);
    frame(SIZE, PixelFormat::Bgr8, out.stdout)
}

fn frame((width, height): (u32, u32), format: PixelFormat, data: Vec<u8>) -> FrameView {
    FrameView {
        camera_id: CameraId::try_new("test").unwrap(),
        ts: EdgeStamp::new(DateTime::<Utc>::UNIX_EPOCH, 0, 0, true),
        width,
        height,
        format,
        data,
    }
}

fn thresholds(f: &Fixture) -> DetectorThresholds {
    DetectorThresholds {
        conf_threshold: f.conf,
        iou_threshold: f.iou,
        track_buffer_frames: 45,
    }
}

fn fixture() -> Fixture {
    serde_json::from_str(include_str!("fixtures/yolox_s_vtest.json")).unwrap()
}

#[tokio::test]
async fn boxes_match_an_independent_python_run() {
    let expected = fixture();
    let mut detector = YoloxDetector::load(&model_file("yolox_s.onnx")).unwrap();
    assert_eq!(detector.version().as_str(), "yolox_s");
    let first = video_frame(0);
    assert!(matches!(
        detector.detect(&first, thresholds(&expected)).await,
        Err(DetectError::NotWarmed)
    ));
    detector.warm().await.unwrap();
    for want in &expected.frames {
        let picture = video_frame(want.frame);
        let got = detector
            .detect(&picture, thresholds(&expected))
            .await
            .unwrap();
        assert!(got.elapsed_ms > 0.0);
        assert_eq!(
            got.detections.len(),
            want.boxes.len(),
            "frame {}",
            want.frame
        );
        for w in &want.boxes {
            let off = got
                .detections
                .iter()
                .filter(|d| d.class_id == w.class && (d.score - w.score).abs() < 0.03)
                .map(|d| {
                    let sides = d.bbox_xyxy.iter().zip(&w.xyxy);
                    sides.map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
                })
                .fold(f32::MAX, f32::min);
            assert!(
                off < 1.5,
                "frame {}: {:?} is {off} px off",
                want.frame,
                w.xyxy
            );
        }
    }

    // The same picture with a fourth byte per pixel gives the same boxes.
    let with_alpha = first
        .data
        .chunks_exact(3)
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    let bgrx = frame(SIZE, PixelFormat::Bgrx8, with_alpha);
    let t = thresholds(&expected);
    assert_eq!(
        detector.detect(&bgrx, t).await.unwrap().detections,
        detector.detect(&first, t).await.unwrap().detections
    );

    let empty = frame((0, 0), PixelFormat::Bgr8, vec![]);
    assert!(detector.detect(&empty, t).await.is_err());
}

fn refusal(model: &Path, library: &Path) -> String {
    match YoloxDetector::load_with_library(model, library) {
        Err(DetectError::Backend(why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn missing_and_wrong_files_are_plain_errors() {
    let model = model_file("yolox_s.onnx");
    let library = PathBuf::from(std::env::var_os("ORT_DYLIB_PATH").expect("ORT_DYLIB_PATH"));
    let nowhere = Path::new("/nowhere/file");
    assert!(refusal(nowhere, &library).contains("does not exist"));
    assert!(refusal(&model, nowhere).contains("can't be opened"));
    let words = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    assert!(refusal(&words, &library).contains("can't be used"));
    // A valid ONNX file whose shapes are not YOLOX's.
    let other = std::env::temp_dir().join(format!("copy-{}.onnx", std::process::id()));
    std::fs::write(&other, copying_model()).unwrap();
    let why = refusal(&other, &library);
    std::fs::remove_file(&other).unwrap();
    assert!(why.contains("not a YOLOX model"), "{why}");
}

/// A valid ONNX file that hands its 1x3x640x640 input back, spelt out in
/// protobuf so that no binary has to be kept in the repository.
fn copying_model() -> Vec<u8> {
    fn number(field: u8, v: u16) -> Vec<u8> {
        vec![field << 3, (v & 0x7f) as u8 | 0x80, (v >> 7) as u8]
    }
    fn bytes(field: u8, v: &[u8]) -> Vec<u8> {
        let mut out = vec![field << 3 | 2];
        out.extend([(v.len() & 0x7f) as u8 | 0x80, (v.len() >> 7) as u8]);
        out.extend(v);
        out
    }
    let shape: Vec<u8> = [1, 3, 640, 640]
        .iter()
        .flat_map(|&d| bytes(1, &number(1, d)))
        .collect();
    let float_tensor = [number(1, 1), bytes(2, &shape)].concat();
    let value = |name: &[u8]| [bytes(1, name), bytes(2, &bytes(1, &float_tensor))].concat();
    let node = [bytes(1, b"x"), bytes(2, b"y"), bytes(4, b"Identity")].concat();
    let graph = [
        bytes(1, &node),
        bytes(2, b"g"),
        bytes(11, &value(b"x")),
        bytes(12, &value(b"y")),
    ]
    .concat();
    let opset = bytes(8, &number(2, 13));
    [number(1, 8), bytes(7, &graph), opset].concat()
}
