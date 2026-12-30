//! Choosing where the model runs.

use std::str::FromStr;

use serde::Serialize;

use crate::{Error, Result};

/// A kind of device that a model can run on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeviceKind {
    /// The processor.
    #[default]
    Cpu,
    /// An NVIDIA GPU. This needs a build with the `cuda` feature.
    Cuda,
}

impl DeviceKind {
    /// The name on the command line and in saved results.
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Cuda => "cuda",
        }
    }
}

impl FromStr for DeviceKind {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self> {
        [Self::Cpu, Self::Cuda]
            .into_iter()
            .find(|kind| kind.name() == name)
            .ok_or_else(|| Error::InvalidInput {
                reason: format!("unknown device `{name}`, use `cpu` or `cuda`"),
            })
    }
}

/// A GPU, as recorded with every result that was made on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gpu {
    /// Name of the card.
    pub name: String,
    /// Version of the NVIDIA driver.
    pub driver: String,
}

/// A device that is ready to run a model.
#[derive(Debug, Clone)]
pub struct Device {
    kind: DeviceKind,
    gpu: Option<Gpu>,
    pub(crate) tensors: candle_core::Device,
}

impl Device {
    /// The processor.
    pub fn cpu() -> Self {
        Self {
            kind: DeviceKind::Cpu,
            gpu: None,
            tensors: candle_core::Device::Cpu,
        }
    }

    /// Get a device ready. This never falls back to another one.
    ///
    /// With several GPUs, the first one that CUDA lists is used.
    ///
    /// # Errors
    ///
    /// For a GPU, returns [`Error::NoGpuSupport`] if the library was built without the
    /// `cuda` feature, [`Error::NoGpu`] if there is none that can be used, and
    /// [`Error::GpuMemory`] if its memory is full.
    pub fn open(kind: DeviceKind) -> Result<Self> {
        match kind {
            DeviceKind::Cpu => Ok(Self::cpu()),
            DeviceKind::Cuda => open_gpu(),
        }
    }

    /// What kind of device this is.
    pub fn kind(&self) -> DeviceKind {
        self.kind
    }

    /// The GPU, or `None` for the processor.
    pub fn gpu(&self) -> Option<&Gpu> {
        self.gpu.as_ref()
    }
}

#[cfg(not(feature = "cuda"))]
fn open_gpu() -> Result<Device> {
    Err(Error::NoGpuSupport)
}

#[cfg(feature = "cuda")]
fn open_gpu() -> Result<Device> {
    // One queue of work, shared by all threads. By default each thread has its own, and
    // then one could use weights that another is still copying to the GPU.
    let tensors = candle_core::Device::new_cuda_with_stream(0).map_err(|e| match e.into() {
        Error::Tensor(e) => Error::NoGpu {
            reason: e.to_string(),
        },
        other => other,
    })?;
    let stream = tensors.as_cuda_device()?.cuda_stream();
    let name = stream.context().name().map_err(candle_core::Error::wrap)?;
    Ok(Device {
        kind: DeviceKind::Cuda,
        gpu: Some(Gpu {
            name,
            driver: driver_version()?,
        }),
        tensors,
    })
}

/// Every GPU in a computer uses the same driver, so the first line is enough.
#[cfg(feature = "cuda")]
fn driver_version() -> Result<String> {
    let output = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=driver_version", "--format=csv,noheader"])
        .output();
    let text = output.ok().filter(|o| o.status.success()).map(|o| o.stdout);
    let text = String::from_utf8_lossy(&text.unwrap_or_default()).into_owned();
    match text.lines().next().map(str::trim) {
        Some(version) if !version.is_empty() => Ok(version.to_owned()),
        _ => Err(Error::NoGpu {
            reason: "`nvidia-smi` did not give the driver version, which results must record"
                .to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_read_back_and_others_are_refused() {
        for kind in [DeviceKind::Cpu, DeviceKind::Cuda] {
            assert_eq!(kind.name().parse::<DeviceKind>().unwrap(), kind);
        }
        for name in ["", "gpu", "CUDA", "cuda:1"] {
            let error = name.parse::<DeviceKind>().unwrap_err().to_string();
            assert!(error.contains("use `cpu` or `cuda`"), "{error}");
        }
        assert_eq!(DeviceKind::default(), DeviceKind::Cpu);
    }

    #[cfg(not(feature = "cuda"))]
    #[test]
    fn a_build_without_gpu_support_says_so() {
        let error = Device::open(DeviceKind::Cuda).unwrap_err();
        assert!(matches!(error, Error::NoGpuSupport));
        let text = error.to_string();
        assert!(text.contains("no GPU support"), "{text}");
        assert!(text.contains("--features cuda"), "{text}");
    }
}
