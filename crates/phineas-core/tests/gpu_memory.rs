//! Fills the GPU's memory, so this is a program of its own: cargo runs one test program
//! at a time. It runs only in a build with the `cuda` feature.

#![cfg(feature = "cuda")]
#![allow(
    clippy::unwrap_used,
    reason = "a test should stop at the first surprise"
)]

use std::path::Path;

use candle_core::{DType, Tensor};
use phineas_core::Error;
use phineas_core::model::{Device, DeviceKind, Model, ModelFiles};

#[test]
fn a_full_gpu_is_a_clear_error() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny-qwen2");
    let files = ModelFiles::from_dir(&dir).unwrap();
    let device = Device::open(DeviceKind::Cuda).unwrap();
    let filler = candle_core::Device::new_cuda(0).unwrap();
    let mut held = Vec::new();
    // Ever smaller pieces, until not even one of 64 KB fits.
    let mut size = 1 << 30;
    while size >= 1 << 16 {
        match Tensor::zeros(size, DType::U8, &filler) {
            Ok(piece) => held.push(piece),
            Err(_) => size /= 2,
        }
    }
    let error = Model::load_on(&files, device.clone()).unwrap_err();
    assert!(matches!(error, Error::GpuMemory), "{error}");
    // With the memory free again, the same device works.
    drop(held);
    filler.synchronize().unwrap();
    Model::load_on(&files, device).unwrap();
}
