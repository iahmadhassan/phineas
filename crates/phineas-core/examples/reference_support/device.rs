//! Shared by the developer commands: the `--device` option, and recording the device
//! with a result.

use phineas_core::Error;
use phineas_core::model::{Device, DeviceKind};
use serde_json::{Value, json};

/// Take `--device NAME` out of the arguments. Without it, the CPU is used.
pub fn take_option(args: &mut Vec<String>) -> phineas_core::Result<DeviceKind> {
    let Some(at) = args.iter().position(|a| a == "--device") else {
        return Ok(DeviceKind::default());
    };
    args.remove(at);
    if at == args.len() {
        return Err(Error::InvalidInput {
            reason: "`--device` needs a name, `cpu` or `cuda`".to_owned(),
        });
    }
    args.remove(at).parse()
}

/// Add the device to a result, and the GPU if there is one.
pub fn record(result: &mut Value, device: &Device) {
    result["device"] = device.kind().name().into();
    if let Some(gpu) = device.gpu() {
        result["gpu"] = json!(gpu);
    }
}
