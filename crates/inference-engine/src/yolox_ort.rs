//! [`YoloxDetector`]: a real [`VisionDetector`] running a YOLOX ONNX file
//! through ONNX Runtime on the CPU.
//!
//! The runtime library is opened when the detector is loaded, from the path
//! in `ORT_DYLIB_PATH` (for example `libonnxruntime.so.1.xx` from the PyPI
//! `onnxruntime` package). Building needs neither the library nor a model.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use async_trait::async_trait;
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::{Tensor, ValueType};

use common_types::bounds::DetectorThresholds;
use common_types::frame::FrameView;
use common_types::ids::ModelVersion;
use common_types::traits::{DetectError, DetectOutput, VisionDetector};

use crate::preproc::{ModelFamily, NormalizedTensor, preprocess};
use crate::yolox::{COCO_CLASSES, anchor_count, decode};

/// Name of the variable that says where ONNX Runtime is.
pub const LIBRARY_VAR: &str = "ORT_DYLIB_PATH";

/// Finds the 80 COCO classes; class 0 is a person.
///
/// [`VisionDetector::detect`] computes on the calling thread for as long as
/// the network takes (about 0.1 s on four CPU cores). Give a camera its own
/// task on a multi-threaded runtime.
#[derive(Debug)]
pub struct YoloxDetector {
    session: Session,
    input_name: String,
    input: (u32, u32),
    version: ModelVersion,
    warm: bool,
}

fn failed(what: impl std::fmt::Display) -> DetectError {
    DetectError::Backend(what.to_string())
}

/// Opens ONNX Runtime once per process.
///
/// `ort` 2.0.0-rc.14 marks a library as loaded even when loading it failed, and
/// then reads a handle that isn't there. So after a failure `ort` is never
/// called again, and the first error is handed out instead.
fn open_library(library: &Path) -> Result<&'static Environment, DetectError> {
    static OPENED: OnceLock<Result<Environment, String>> = OnceLock::new();
    // Made absolute because `ort` looks for relative paths beside the program
    // first, not in the current folder. A missing file never reaches `ort`.
    let path = std::fs::canonicalize(library).map_err(|e| {
        failed(format!(
            "The ONNX Runtime library {} can't be opened: {e}",
            library.display()
        ))
    })?;
    let open = || {
        let builder = ort::init_from(&path).map_err(|e| e.to_string())?;
        let opened = builder.with_telemetry(false).build();
        opened.map_err(|e| e.to_string())
    };
    OPENED.get_or_init(open).as_ref().map_err(|e| {
        failed(format!(
            "ONNX Runtime could not be started, fix {LIBRARY_VAR} and start the program again: {e}"
        ))
    })
}

impl YoloxDetector {
    /// Loads a model with the library named by `ORT_DYLIB_PATH`.
    pub fn load(model: &Path) -> Result<Self, DetectError> {
        let library = std::env::var_os(LIBRARY_VAR)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                failed(format!(
                    "ONNX Runtime was not found. Set {LIBRARY_VAR} to its library file."
                ))
            })?;
        Self::load_with_library(model, &library)
    }

    /// Loads a model with a given ONNX Runtime library. The first library
    /// tried in a process, good or bad, is the only one.
    pub fn load_with_library(model: &Path, library: &Path) -> Result<Self, DetectError> {
        if !model.is_file() {
            return Err(failed(format!(
                "The model file {} does not exist. Run scripts/fetch_models.sh.",
                model.display()
            )));
        }
        let session = Session::builder(open_library(library)?)
            .map_err(failed)?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(failed)?
            .commit_from_file(model)
            .map_err(|e| {
                failed(format!(
                    "The model file {} can't be used: {e}",
                    model.display()
                ))
            })?;

        let wrong_shape = || {
            failed(format!(
                "{} is not a YOLOX model for the 80 COCO classes with a fixed input size.",
                model.display()
            ))
        };
        let [input] = session.inputs() else {
            return Err(wrong_shape());
        };
        let [output] = session.outputs() else {
            return Err(wrong_shape());
        };
        let size = match shape(input.dtype()) {
            Some([1, 3, h, w]) if h % 32 == 0 && w % 32 == 0 => {
                (u32::try_from(*w).ok(), u32::try_from(*h).ok())
            }
            _ => return Err(wrong_shape()),
        };
        let (Some(w @ 32..=4096), Some(h @ 32..=4096)) = size else {
            return Err(wrong_shape());
        };
        match shape(output.dtype()) {
            Some([1, rows, cols])
                if usize::try_from(*rows) == Ok(anchor_count((w, h)))
                    && usize::try_from(*cols) == Ok(5 + COCO_CLASSES) => {}
            _ => return Err(wrong_shape()),
        }

        let stem = model.file_stem().unwrap_or_default().to_string_lossy();
        Ok(Self {
            input_name: input.name().to_string(),
            input: (w, h),
            version: ModelVersion::try_new(stem).map_err(failed)?,
            warm: false,
            session,
        })
    }

    fn run(&mut self, tensor: Vec<f32>) -> Result<Vec<f32>, DetectError> {
        let shape = [1usize, 3, self.input.1 as usize, self.input.0 as usize];
        let input = Tensor::from_array((shape, tensor)).map_err(failed)?;
        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => input])
            .map_err(failed)?;
        let first = outputs
            .values()
            .next()
            .ok_or_else(|| failed("the model returned nothing"))?;
        let (_, data) = first.try_extract_tensor::<f32>().map_err(failed)?;
        Ok(data.to_vec())
    }
}

fn shape(dtype: &ValueType) -> Option<&[i64]> {
    match dtype {
        ValueType::Tensor { shape, .. } => Some(shape),
        _ => None,
    }
}

#[async_trait]
impl VisionDetector for YoloxDetector {
    fn version(&self) -> ModelVersion {
        self.version.clone()
    }

    async fn detect(
        &mut self,
        frame: &FrameView,
        thresholds: DetectorThresholds,
    ) -> Result<DetectOutput, DetectError> {
        if !self.warm {
            return Err(DetectError::NotWarmed);
        }
        let started = Instant::now();
        let NormalizedTensor { data, plan } =
            preprocess(frame, ModelFamily::Yolox, self.input).map_err(failed)?;
        let raw = self.run(data)?;
        let source = (frame.width, frame.height);
        let detections = decode(&raw, COCO_CLASSES, &plan, source, thresholds).map_err(failed)?;
        Ok(DetectOutput {
            detections,
            elapsed_ms: started.elapsed().as_secs_f32() * 1000.0,
        })
    }

    /// Runs one grey picture, so that the first real frame isn't the slow one
    /// and a model that can't run is found out here.
    async fn warm(&mut self) -> Result<(), DetectError> {
        let pixels = 3 * self.input.0 as usize * self.input.1 as usize;
        self.run(vec![114.0; pixels])?;
        self.warm = true;
        Ok(())
    }
}
