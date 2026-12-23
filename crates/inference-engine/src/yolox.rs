//! YOLOX output decoding: raw network numbers → boxes in camera pixels.
//!
//! Kept apart from the runtime (`yolox_ort`) so it is tested without a model.
//! Layout and formulas follow Megvii's own `yolox/utils/demo_utils.py` and
//! `boxes.py` (Apache-2.0).

use common_types::bounds::DetectorThresholds;
use common_types::traits::Detection;

use crate::error::InferenceError;
use crate::preproc::LetterboxPlan;
use crate::tracker::iou_xyxy;

/// COCO class id of a person.
pub const PERSON: u16 = 0;
/// Classes in the released COCO checkpoints.
pub const COCO_CLASSES: usize = 80;
const STRIDES: [u32; 3] = [8, 16, 32];

/// Boxes predicted for one input size: one per cell of the three grids.
pub fn anchor_count(input: (u32, u32)) -> usize {
    STRIDES
        .iter()
        .map(|s| (input.0 / s) as usize * (input.1 / s) as usize)
        .sum()
}

/// Turns the network output (`anchors x (5 + classes)`, row-major) into
/// detections in source pixels, best score first.
///
/// Each box keeps its best class; overlapping boxes are merged within a class
/// only, so a person in front of a car survives. Rows with a score or a box
/// that is not a number are dropped. If no row at all has a usable score the
/// network is broken, and that is an error: an empty list would read as
/// "nobody there".
pub fn decode(
    raw: &[f32],
    classes: usize,
    plan: &LetterboxPlan,
    source: (u32, u32),
    thresholds: DetectorThresholds,
) -> Result<Vec<Detection>, InferenceError> {
    let row_len = 5 + classes;
    let expected = anchor_count(plan.target) * row_len;
    if classes == 0 || raw.len() != expected {
        return Err(InferenceError::Detector(format!(
            "the model returned {} numbers, but {expected} were expected",
            raw.len()
        )));
    }
    let (conf, iou) = (thresholds.conf_threshold, thresholds.iou_threshold);
    if !conf.is_finite() || !iou.is_finite() {
        return Err(InferenceError::Detector(
            "the detection thresholds are not numbers".to_string(),
        ));
    }

    let limits = [source.0 as f32, source.1 as f32];
    let mut found: Vec<Detection> = Vec::new();
    let mut any_number = false;
    let mut rows = raw.chunks_exact(row_len);
    for stride in STRIDES {
        let (nx, ny) = (plan.target.0 / stride, plan.target.1 / stride);
        let s = stride as f32;
        for cell in 0..nx * ny {
            let Some(row) = rows.next() else { break };
            let (class, class_score) = best_class(&row[5..]);
            let score = row[4] * class_score;
            any_number |= score.is_finite();
            // Written so that a NaN score fails the test.
            if !(score.is_finite() && score >= conf) {
                continue;
            }
            let cx = (row[0] + (cell % nx) as f32) * s;
            let cy = (row[1] + (cell / nx) as f32) * s;
            let (w, h) = (row[2].exp() * s, row[3].exp() * s);
            let b = plan.unmap_xyxy([cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0]);
            if b.iter().any(|v| !v.is_finite()) {
                continue;
            }
            let bbox_xyxy = [
                b[0].clamp(0.0, limits[0]),
                b[1].clamp(0.0, limits[1]),
                b[2].clamp(0.0, limits[0]),
                b[3].clamp(0.0, limits[1]),
            ];
            if bbox_xyxy[2] > bbox_xyxy[0] && bbox_xyxy[3] > bbox_xyxy[1] {
                found.push(Detection {
                    bbox_xyxy,
                    score,
                    class_id: class,
                });
            }
        }
    }
    if !any_number {
        return Err(InferenceError::Detector(
            "the model returned no usable scores".to_string(),
        ));
    }
    Ok(merge_overlaps(found, iou))
}

fn best_class(scores: &[f32]) -> (u16, f32) {
    let mut best = (0u16, f32::NAN);
    for (i, &v) in scores.iter().enumerate() {
        if best.1.is_nan() || v > best.1 {
            best = (i as u16, v);
        }
    }
    best
}

/// Greedy non-maximum suppression within each class.
fn merge_overlaps(mut found: Vec<Detection>, iou: f32) -> Vec<Detection> {
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for d in found {
        let duplicate = kept
            .iter()
            .any(|k| k.class_id == d.class_id && iou_xyxy(&k.bbox_xyxy, &d.bbox_xyxy) > iou);
        if !duplicate {
            kept.push(d);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const INPUT: (u32, u32) = (64, 64);
    const ROW: usize = 7;

    fn th(conf: f32) -> DetectorThresholds {
        DetectorThresholds {
            conf_threshold: conf,
            iou_threshold: 0.45,
            track_buffer_frames: 45,
        }
    }

    fn plan(source: (u32, u32)) -> LetterboxPlan {
        let p = LetterboxPlan::compute(source, INPUT).unwrap();
        LetterboxPlan { x0: 0, y0: 0, ..p }
    }

    /// 64x64 input: 8x8 cells of 8 px, 4x4 of 16 px, 2x2 of 32 px.
    fn empty() -> Vec<f32> {
        vec![0.0; 84 * ROW]
    }

    fn put(raw: &mut [f32], anchor: usize, row: [f32; ROW]) {
        raw[anchor * ROW..(anchor + 1) * ROW].copy_from_slice(&row);
    }

    #[test]
    fn every_stride_decodes_to_the_hand_computed_box() {
        assert_eq!(anchor_count(INPUT), 84);
        assert_eq!(anchor_count((640, 640)), 8400);
        let mut raw = empty();
        // Stride 8, cell (3, 2): centre (3.5*8, 2.5*8) = (28, 20), 16x8 px.
        put(
            &mut raw,
            2 * 8 + 3,
            [0.5, 0.5, 2f32.ln(), 0.0, 1.0, 0.9, 0.0],
        );
        // Stride 16, cell (1, 3): centre (16, 56), 16x16 px, second class.
        put(
            &mut raw,
            64 + 3 * 4 + 1,
            [0.0, 0.5, 0.0, 0.0, 0.8, 0.1, 1.0],
        );
        // Stride 32, cell (1, 0): centre (48, 16), 32x32 px.
        put(&mut raw, 80 + 1, [0.5, 0.5, 0.0, 0.0, 1.0, 0.6, 0.0]);
        // Source twice as large as the input, so boxes double.
        let out = decode(&raw, 2, &plan((128, 128)), (128, 128), th(0.5)).unwrap();
        assert_eq!(out.len(), 3);
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
        assert!(near(out[0].bbox_xyxy, [40.0, 32.0, 72.0, 48.0]), "{out:?}");
        assert!((out[0].score - 0.9).abs() < 1e-6);
        assert_eq!(out[1].class_id, 1);
        assert!((out[1].score - 0.8).abs() < 1e-6, "objectness times class");
        assert!(near(out[1].bbox_xyxy, [16.0, 96.0, 48.0, 128.0]), "{out:?}");
        assert!(near(out[2].bbox_xyxy, [64.0, 0.0, 128.0, 64.0]), "{out:?}");
    }

    #[test]
    fn overlaps_merge_within_a_class_only() {
        let mut raw = empty();
        put(&mut raw, 80, [0.5, 0.5, 0.0, 0.0, 1.0, 0.9, 0.0]);
        // Same box from two neighbouring stride-16 cells.
        let w = 2f32.ln();
        put(&mut raw, 64, [1.0, 1.0, w, w, 1.0, 0.7, 0.0]);
        put(&mut raw, 65, [0.0, 1.0, w, w, 1.0, 0.0, 0.8]);
        let out = decode(&raw, 2, &plan(INPUT), INPUT, th(0.5)).unwrap();
        let got: Vec<(u16, f32)> = out.iter().map(|d| (d.class_id, d.score)).collect();
        assert_eq!(got, vec![(0, 0.9), (1, 0.8)]);
    }

    #[test]
    fn nan_rows_are_dropped_and_an_all_nan_output_is_an_error() {
        let mut raw = empty();
        put(&mut raw, 80, [0.5, 0.5, 0.0, 0.0, 1.0, 0.9, 0.0]);
        put(&mut raw, 81, [0.5, 0.5, 0.0, 0.0, f32::NAN, 0.9, 0.0]);
        put(&mut raw, 82, [0.5, 0.5, f32::INFINITY, 0.0, 1.0, 0.9, 0.0]);
        put(&mut raw, 83, [0.5, 0.5, 0.0, 0.0, 1.0, f32::NAN, 0.7]);
        let out = decode(&raw, 2, &plan(INPUT), INPUT, th(0.5)).unwrap();
        assert_eq!(out.len(), 2, "one good row, one with a good second class");
        assert_eq!(out[1].class_id, 1);

        let broken = vec![f32::NAN; 84 * ROW];
        assert!(decode(&broken, 2, &plan(INPUT), INPUT, th(0.5)).is_err());
        assert!(
            decode(&raw, 2, &plan(INPUT), INPUT, th(f32::NAN)).is_err(),
            "a broken threshold must not read as an empty floor"
        );
    }

    #[test]
    fn wrong_output_size_is_an_error() {
        let raw = vec![0.0; 84 * ROW - 1];
        assert!(decode(&raw, 2, &plan(INPUT), INPUT, th(0.5)).is_err());
        assert!(decode(&[], 0, &plan(INPUT), INPUT, th(0.5)).is_err());
    }

    #[test]
    fn boxes_are_cut_at_the_frame_edge() {
        let mut raw = empty();
        put(&mut raw, 80, [0.0, 0.0, 0.0, 0.0, 1.0, 0.9, 0.0]);
        let out = decode(&raw, 2, &plan(INPUT), INPUT, th(0.5)).unwrap();
        assert_eq!(out[0].bbox_xyxy, [0.0, 0.0, 16.0, 16.0]);
    }
}
