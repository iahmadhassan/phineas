//! The one place that decides where the model runs.

use candle_core::Device;

/// The device used for every model. Only the CPU is supported so far; a GPU
/// option belongs here.
pub(crate) fn select() -> Device {
    Device::Cpu
}

/// Name of the device, as stored with results.
pub(crate) fn name(device: &Device) -> &'static str {
    match device {
        Device::Cpu => "cpu",
        Device::Cuda(_) => "cuda",
        Device::Metal(_) => "metal",
    }
}
