//! The two checks added after validation and before the held-out run: random sets that
//! are as strong as the chosen set where sums are answered, and another group of
//! neurons that are very active there. They are never part of the pass marks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use candle_core::{Device, Tensor};
use phineas_core::ablation::NeuronSet;
use phineas_core::model::{DeviceKind, Model};
use phineas_core::scoring::answer_strength;
use serde_json::{Value, json};

use super::conditions::{Extra, NeuronMap, Phase, Setting, Which, fingerprint};
use super::data::Prompts;
use super::runs::{HELD_OUT_DRAWS, WORKERS, load_map, map_sha256, need_threads};
use super::{
    AnyResult, RAW, SUMMARIES, load_model, same_device, same_experiment, sha256, with_device,
    write_json,
};

fn strength_file() -> PathBuf {
    Path::new(RAW).join("strength.safetensors")
}

pub fn summary_file() -> PathBuf {
    Path::new(SUMMARIES).join("secondary.json")
}

fn chosen_setting() -> AnyResult<Setting> {
    let setting = super::report::chosen_setting()?;
    Ok(setting.ok_or("no setting was chosen on the validation set")?)
}

/// Measure strength on the find set, and fix both checks before the held-out run.
pub fn secondary(device: DeviceKind) -> AnyResult<()> {
    need_threads(WORKERS)?;
    if super::runs::Mode::Real.started_file().exists() {
        return Err("the held-out run has started, so these checks are fixed".into());
    }
    let setting = chosen_setting()?;
    let model = load_model(device)?;
    same_experiment(&model)?;
    let mut map = load_map(&model)?;
    let prompts = Prompts::load(&model, "find", false)?;
    let sums = &prompts.tasks[0];
    let strength = answer_strength(&model, &sums.packs, &map.mean, |_| ())?;
    let other_group = map.other_group(setting, &strength)?;

    let array = Tensor::from_slice(&strength, strength.len(), &Device::Cpu)?;
    let arrays = HashMap::from([("strength_on_sums", array)]);
    candle_core::safetensors::save(&arrays, strength_file())?;
    map.extra = Some(Extra {
        strength,
        other_group,
    });
    write_json(
        &summary_file(),
        &with_device(describe(&map, setting)?, &model),
    )
}

/// Everything that fixes the two checks.
fn describe(map: &NeuronMap, setting: Setting) -> AnyResult<Value> {
    let extra = map.extra.as_ref().ok_or("strength was not measured")?;
    let total = |set: &NeuronSet| extra.total(set);
    let chosen = map.chosen(setting)?;
    let width = map.neurons_per_layer;
    let neurons = extra.other_group.indices();
    let neurons: Vec<_> = neurons.map(|i| (i / width, i % width)).collect();
    let sets = (0..HELD_OUT_DRAWS)
        .map(|draw| {
            let set = map.set(setting, Which::EqualStrength(draw), Phase::HeldOut)?;
            Ok(json!({
                "neurons": set.len(),
                "strength_ratio": total(&set) / total(&chosen),
                "neurons_sha256": fingerprint(&set),
            }))
        })
        .collect::<AnyResult<Vec<_>>>()?;
    Ok(json!({
        "status": "secondary, added after validation, before held-out",
        "split": "find",
        "setting": setting,
        "map_sha256": map_sha256()?,
        "strength_sha256": sha256(&std::fs::read(strength_file())?),
        "chosen_strength": total(&chosen),
        "other_group": {
            "strength_ratio": total(&extra.other_group) / total(&chosen),
            "neurons_sha256": fingerprint(&extra.other_group),
            "layer_and_neuron": neurons,
        },
        "equal_strength": {
            "seed": map.seeds(setting, Phase::HeldOut)?.equal_strength,
            "held_out_sets": sets,
        },
    }))
}

/// Add both checks to `map`, if they are exactly the ones that were fixed.
pub fn load(map: &mut NeuronMap, setting: Setting, model: &Model) -> AnyResult<()> {
    let mut recorded: Value = serde_json::from_slice(&std::fs::read(summary_file())?)?;
    let now = with_device(json!({}), model);
    same_device("secondary.json", &recorded, &now)?;
    // Older files do not have these, and they do not define the checks.
    if let Some(recorded) = recorded.as_object_mut() {
        recorded.remove("device");
        recorded.remove("gpu");
    }
    let arrays = candle_core::safetensors::load(strength_file(), &Device::Cpu)?;
    let strength = arrays.get("strength_on_sums").ok_or("no strengths")?;
    let strength = strength.to_vec1::<f64>()?;
    let other_group = map.other_group(setting, &strength)?;
    map.extra = Some(Extra {
        strength,
        other_group,
    });
    // This repeats every draw of the held-out run and both hashes.
    if describe(map, setting)? != recorded {
        return Err("the secondary checks are not the ones in secondary.json".into());
    }
    Ok(())
}
