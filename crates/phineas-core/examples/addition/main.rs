//! Developer command: the two-digit addition experiment in `docs/METHODS.md`.
//!
//! `tools/addition/README.md` gives the order of the steps. Run it from the repository
//! root:
//!
//! ```text
//! cargo run --release -p phineas-core --example addition -- <step>
//! ```

mod conditions;
mod data;
#[path = "../reference_support/device.rs"]
mod device;
mod inspect;
mod measures;
mod report;
mod runs;
mod secondary;

use std::error::Error;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use phineas_core::model::{Device, DeviceKind, HubModel, Model, ModelFiles};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type AnyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const SEED: u64 = 20_261_226;
/// Large files, not in git.
const RAW: &str = "results/raw/addition";
/// Small summaries, in git.
const SUMMARIES: &str = "results/addition";
const METHODS: &str = "docs/METHODS.md";

const USAGE: &str = "steps:
  baseline            accuracy without ablation, on the validation set
  map                 ablation means and neuron scores, on the find set
  estimate            time one condition on the find set and estimate the long runs
  validate            every setting on the validation set (resumes if stopped)
  choose              analyse the validation run and pick one setting
  inspect             what the model says instead, on the validation set
  secondary           fix the two checks that were added before the held-out run
  rehearse [formats]  the held-out code on validation prompts, with 2 draws
  held-out [formats]  the held-out run: once. If it is cut off, it goes on from there
  score [rehearsal]   analyse the finished held-out run
option:
  --device cpu|cuda   where to run the model, for the whole experiment [default: cpu]";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let device = match device::take_option(&mut args) {
        Ok(device) => device,
        Err(error) => {
            eprintln!("error: {error}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["baseline"] => runs::baseline(device),
        ["map"] => runs::map(device),
        ["estimate"] => runs::estimate(device),
        ["validate"] => runs::validate(device),
        ["choose"] => report::choose(),
        ["inspect"] => inspect::inspect(device),
        ["secondary"] => secondary::secondary(device),
        ["rehearse"] => runs::held_out(runs::Mode::Rehearsal, false, device),
        ["rehearse", "formats"] => runs::held_out(runs::Mode::Rehearsal, true, device),
        ["held-out"] => runs::held_out(runs::Mode::Real, false, device),
        ["held-out", "formats"] => runs::held_out(runs::Mode::Real, true, device),
        ["score"] => report::score(runs::Mode::Real),
        ["score", "rehearsal"] => report::score(runs::Mode::Rehearsal),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn load_model(device: DeviceKind) -> AnyResult<Model> {
    let device = Device::open(device)?;
    let hub = HubModel::qwen2_5_0_5b();
    Ok(Model::load_on(&ModelFiles::from_hub(&hub, None)?, device)?)
}

/// `result` with the device that the model runs on.
fn with_device(mut result: Value, model: &Model) -> Value {
    device::record(&mut result, model.device());
    result
}

/// The device in a saved result, in words. Results from before it was recorded were
/// all made on the CPU.
fn device_of(saved: &Value) -> String {
    let device = saved["device"].as_str().unwrap_or("cpu");
    match (&saved["gpu"]["name"], &saved["gpu"]["driver"]) {
        (Value::String(name), Value::String(driver)) => {
            format!("{device} ({name}, driver {driver})")
        }
        _ => device.to_owned(),
    }
}

/// Refuse to mix devices. Rounding differs between them, and so could an answer.
fn same_device(what: &str, saved: &Value, now: &Value) -> AnyResult<()> {
    let (saved, now) = (device_of(saved), device_of(now));
    if saved == now {
        return Ok(());
    }
    Err(format!(
        "{what} came from {saved}, and this run is on {now}. One experiment must stay on one \
         device, so use the same one"
    )
    .into())
}

/// Refuse a device that is not the one the saved steps of this experiment used.
fn same_experiment(model: &Model) -> AnyResult<()> {
    let now = with_device(json!({}), model);
    for name in ["baseline.json", "map.json"] {
        let path = Path::new(SUMMARIES).join(name);
        if path.exists() {
            let saved: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
            same_device(&path.display().to_string(), &saved, &now)?;
        }
    }
    Ok(())
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 of the experiment's definition in METHODS.md, pass marks included, so that
/// every result records the rules it was made under.
fn rules_sha256() -> AnyResult<String> {
    let text = std::fs::read_to_string(METHODS)?;
    let start = text.find("## First experiment: two-digit addition");
    let end = text.find("\n## Correctness");
    match (start, end) {
        (Some(start), Some(end)) if start < end => Ok(sha256(&text.as_bytes()[start..end])),
        _ => Err(format!("{METHODS} does not define the experiment").into()),
    }
}

/// Write a file so that it is either complete or absent, also after a power cut.
fn write_whole(path: &Path, contents: &[u8]) -> AnyResult<()> {
    let folder = path.parent().ok_or("a file needs a folder")?;
    std::fs::create_dir_all(folder)?;
    let partial = path.with_extension("partial");
    let mut file = File::create(&partial)?;
    file.write_all(contents)?;
    file.sync_all()?;
    std::fs::rename(&partial, path)?;
    // Not every system can open a folder.
    if let Ok(folder) = File::open(folder) {
        folder.sync_all()?;
    }
    Ok(())
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> AnyResult<()> {
    let mut text = serde_json::to_vec_pretty(value)?;
    text.push(b'\n');
    write_whole(path, &text)?;
    println!("wrote {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_are_never_mixed() {
        let cpu = json!({"device": "cpu"});
        let gpu = |name, driver| json!({"device": "cuda", "gpu": {"name": name, "driver": driver}});
        same_device("x", &cpu, &cpu).unwrap();
        same_device("x", &gpu("A", "1"), &gpu("A", "1")).unwrap();
        for (saved, now) in [
            (cpu.clone(), gpu("A", "1")),
            (gpu("A", "1"), cpu),
            (gpu("A", "1"), gpu("B", "1")),
            (gpu("A", "1"), gpu("A", "2")),
        ] {
            let error = same_device("x", &saved, &now).unwrap_err().to_string();
            assert!(error.contains(&device_of(&saved)), "{error}");
            assert!(error.contains("must stay on one device"), "{error}");
        }
    }

    /// The published results were made before the device was recorded.
    #[test]
    fn older_results_still_load_and_are_from_the_cpu() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../results/addition");
        for (name, header) in [
            ("baseline.json", false),
            ("map.json", false),
            ("secondary.json", false),
            ("validation.json", true),
            ("held-out.json", true),
            ("held-out-started.json", true),
        ] {
            let saved = std::fs::read(folder.join(name)).unwrap();
            let saved: Value = serde_json::from_slice(&saved).unwrap();
            let saved = if header { &saved["header"] } else { &saved };
            assert!(saved.is_object() && saved.get("device").is_none(), "{name}");
            same_device(name, saved, &json!({"device": "cpu"})).unwrap();
        }
    }

    #[test]
    fn the_device_option_is_taken_out_of_the_arguments() {
        let take = |args: &[&str]| {
            let mut args: Vec<String> = args.iter().map(|&a| a.to_owned()).collect();
            device::take_option(&mut args).map(|kind| (kind, args.join(" ")))
        };
        let rest = |text: &str| text.to_owned();
        assert_eq!(take(&["map"]).unwrap(), (DeviceKind::Cpu, rest("map")));
        for args in [
            ["--device", "cuda", "rehearse", "formats"],
            ["rehearse", "--device", "cuda", "formats"],
            ["rehearse", "formats", "--device", "cuda"],
        ] {
            assert_eq!(
                take(&args).unwrap(),
                (DeviceKind::Cuda, rest("rehearse formats"))
            );
        }
        assert!(take(&["map", "--device"]).is_err());
        assert!(take(&["map", "--device", "gpu"]).is_err());
    }
}
