//! The 117 neurons that the addition experiment tested, and what it found.

use serde_json::Value;

/// Written by `tools/addition/export_view.py`.
const CHOSEN: &str = include_str!("chosen_117.json");
/// Layers of that model, and MLP neurons in each.
const SHAPE: (usize, usize) = (24, 4864);

/// The chosen 117, if this is the model that they were found in.
///
/// The same weights under another name or commit do not count: the experiment says
/// nothing about those.
pub fn for_model(
    id: Option<&str>,
    revision: Option<&str>,
    weights: &str,
    shape: (usize, usize),
) -> Option<Value> {
    let chosen: Value = serde_json::from_str(CHOSEN).ok()?;
    let same = id.is_some_and(|id| chosen["model"] == id)
        && revision.is_some_and(|revision| chosen["revision"] == revision)
        && chosen["weights_sha256"] == weights
        && shape == SHAPE;
    same.then_some(chosen)
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    fn result(name: &str) -> Value {
        let path = format!(
            "{}/../../results/addition/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn chosen() -> Value {
        serde_json::from_str(CHOSEN).unwrap()
    }

    #[test]
    fn the_list_is_the_one_that_was_tested() {
        let chosen = chosen();
        let map = result("map.json");
        let setting = &result("held-out.json")["mean_ablation"]["setting"];
        let recorded = map["sets"].as_array().unwrap();
        let recorded = recorded.iter().find(|s| s["setting"] == *setting).unwrap();

        let mut per_layer = vec![0; 24];
        let mut flat = Vec::new();
        for neuron in chosen["neurons"].as_array().unwrap() {
            let (layer, index) = (neuron[0].as_u64().unwrap(), neuron[1].as_u64().unwrap());
            per_layer[usize::try_from(layer).unwrap()] += 1;
            flat.push((layer * 4864 + index).to_string());
        }
        assert_eq!(flat.len(), 117);
        assert_eq!(recorded["per_layer"], serde_json::json!(per_layer));
        let fingerprint: String = Sha256::digest(flat.join(","))
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(recorded["neurons_sha256"], fingerprint);
    }

    #[test]
    fn the_numbers_are_the_saved_held_out_ones() {
        let chosen = chosen();
        let saved = result("held-out.json");
        for key in ["model", "revision", "weights_sha256"] {
            assert_eq!(chosen[key], saved["header"][key]);
        }
        let main = &saved["mean_ablation"]["tasks"];
        let other = &saved["secondary"]["other_group"]["tasks"];
        let shown = &chosen["held_out"];
        assert_eq!(shown["sums_net_drop"], main["sums"]["net_drop"]);
        for row in shown["tasks"].as_array().unwrap() {
            let task = row["task"].as_str().unwrap();
            assert_eq!(row["before"], main[task]["baseline_accuracy"]);
            assert_eq!(row["chosen_off"], main[task]["accuracy"]);
            assert_eq!(row["other_group_off"], other[task]["accuracy"]);

            let before = row["before"].as_f64().unwrap();
            let random: Vec<f64> = ["layer_matched", "size_matched"]
                .iter()
                .flat_map(|kind| main[task]["relative_drop"][kind]["values"].as_array())
                .flatten()
                .map(|drop| before * (1.0 - drop.as_f64().unwrap()))
                .collect();
            assert_eq!(shown["random_groups"], random.len());
            let lowest = random.iter().copied().fold(f64::INFINITY, f64::min);
            let mean = random.iter().sum::<f64>() / 200.0;
            assert!((row["random_lowest"].as_f64().unwrap() - lowest).abs() < 1e-12);
            assert!((row["random_mean"].as_f64().unwrap() - mean).abs() < 1e-12);
        }
    }

    #[test]
    fn only_the_same_model_and_commit_gets_them() {
        let chosen = chosen();
        let text = |key: &str| chosen[key].as_str().unwrap().to_owned();
        let (id, revision, weights) = (text("model"), text("revision"), text("weights_sha256"));
        assert!(for_model(Some(&id), Some(&revision), &weights, SHAPE).is_some());
        assert!(for_model(Some("Qwen/Qwen2.5-1.5B"), Some(&revision), &weights, SHAPE).is_none());
        assert!(for_model(Some(&id), Some(&"0".repeat(40)), &weights, SHAPE).is_none());
        assert!(for_model(Some(&id), Some(&revision), &"0".repeat(64), SHAPE).is_none());
        assert!(for_model(Some(&id), Some(&revision), &weights, (24, 4863)).is_none());
        assert!(for_model(None, None, &weights, SHAPE).is_none());
    }
}
