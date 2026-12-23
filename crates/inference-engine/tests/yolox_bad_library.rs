//! A wrong ONNX Runtime library. In a file of its own, because a process gets
//! one try at loading it.
#![cfg(feature = "onnx")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use inference_engine::YoloxDetector;

#[test]
fn a_wrong_library_is_an_error_every_time_and_never_a_crash() {
    let words = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let right = PathBuf::from(std::env::var_os("ORT_DYLIB_PATH").expect("ORT_DYLIB_PATH"));
    // Any file will do as the model: the library is opened first.
    for library in [&words, &words, &right] {
        let err = YoloxDetector::load_with_library(&words, library).unwrap_err();
        assert!(err.to_string().contains("start the program again"), "{err}");
    }
}
