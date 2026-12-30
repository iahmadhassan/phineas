//! Shared by the developer commands that compare Rust with Hugging Face.

pub mod device;

use std::collections::HashMap;
use std::error::Error;
use std::path::Path;

use candle_core::{DType, Device, Tensor};
use phineas_core::model::{Device as ModelDevice, DeviceKind};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const REFERENCE: &str = "results/reference/qwen2.5-0.5b.json";
/// The approved file. It holds the limits, so a changed file is refused.
pub const REFERENCE_SHA256: &str =
    "17d432cf210c28bc5ec481085dfb22e3237ad738b18969a5e7c5223a2b2f58ea";

pub type AnyResult<T> = Result<T, Box<dyn Error>>;

/// Open the device named on the command line, and say where its results go. The CPU
/// and the GPU have a file each, so neither replaces the other.
pub fn device_and_output(name: &str) -> AnyResult<(ModelDevice, String)> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let kind = device::take_option(&mut args)?;
    if !args.is_empty() {
        return Err("the only option is --device cpu|cuda".into());
    }
    let suffix = match kind {
        DeviceKind::Cpu => "",
        DeviceKind::Cuda => "-cuda",
    };
    let output = format!("results/reference/{name}{suffix}.json");
    Ok((ModelDevice::open(kind)?, output))
}

/// The file with the frozen limits.
pub fn approved_reference() -> AnyResult<Value> {
    let reference = std::fs::read(REFERENCE)?;
    if sha256(&reference) != REFERENCE_SHA256 {
        return Err(format!("{REFERENCE} is not the approved file, which is frozen").into());
    }
    Ok(serde_json::from_slice(&reference)?)
}

/// Largest and mean absolute difference, built up over prompts.
#[derive(Default, Clone, Copy)]
pub struct Difference {
    pub max: f64,
    sum: f64,
    count: usize,
}

impl Difference {
    pub fn add(&mut self, ours: &[f32], theirs: &[f64]) {
        assert_eq!(ours.len(), theirs.len());
        for (&a, &b) in ours.iter().zip(theirs) {
            let difference = (f64::from(a) - b).abs();
            assert!(difference.is_finite());
            self.max = self.max.max(difference);
            self.sum += difference;
        }
        self.count += ours.len();
    }

    pub fn mean(&self) -> f64 {
        self.sum / self.count as f64
    }

    pub fn json(&self) -> Value {
        json!({"max": self.max, "mean": self.mean()})
    }

    /// The larger of the two shares of the limit. Above 1 is a failure.
    pub fn share(&self, limit: &Value) -> f64 {
        (self.max / number(&limit["max"])).max(self.mean() / number(&limit["mean"]))
    }
}

pub fn number(value: &Value) -> f64 {
    value.as_f64().expect("the reference file holds a number")
}

/// Read a reference file, after checking that it has not changed.
pub fn load(folder: &str, name: &str, hashes: &Value) -> AnyResult<HashMap<String, Tensor>> {
    let name = format!("{name}.safetensors");
    let bytes = std::fs::read(Path::new(folder).join(&name))?;
    if hashes[&name] != sha256(&bytes) {
        return Err(format!("{name} is not the file that was recorded with its hash").into());
    }
    Ok(candle_core::safetensors::load_buffer(&bytes, &Device::Cpu)?)
}

pub fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn wide(tensor: &Tensor) -> AnyResult<Vec<f64>> {
    Ok(tensor.to_dtype(DType::F64)?.flatten_all()?.to_vec1()?)
}

/// Index of the largest entry, or the first of them if several are equal.
pub fn top(row: impl Iterator<Item = f64>) -> usize {
    let (mut best, mut largest) = (0, f64::NEG_INFINITY);
    for (i, value) in row.enumerate() {
        if value > largest {
            (best, largest) = (i, value);
        }
    }
    best
}
