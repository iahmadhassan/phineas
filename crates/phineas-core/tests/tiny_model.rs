//! Checks the whole library against a tiny random Qwen2 model whose expected
//! outputs were made with Hugging Face by `tools/reference/make_tiny_model.py`.

#![allow(
    clippy::unwrap_used,
    reason = "a test should stop at the first surprise"
)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use candle_core::{DType, Device, Tensor};
use phineas_core::Error;
use phineas_core::model::{Device as ModelDevice, DeviceKind, Model, ModelFiles};
use phineas_core::recording::{
    ARRAYS_FILE, MANIFEST_FILE, OutputDir, PromptFile, Recording, ScanSettings, record,
};
use serde_json::Value;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/tiny-qwen2")
        .join(name)
}

fn model() -> Model {
    Model::load(&ModelFiles::from_dir(&fixture("")).unwrap()).unwrap()
}

/// One model on each device that this build supports.
fn models() -> Vec<Model> {
    let mut kinds = vec![DeviceKind::Cpu];
    if cfg!(feature = "cuda") {
        kinds.push(DeviceKind::Cuda);
    }
    let files = ModelFiles::from_dir(&fixture("")).unwrap();
    let load = |kind| Model::load_on(&files, ModelDevice::open(kind).unwrap()).unwrap();
    kinds.into_iter().map(load).collect()
}

fn prompts() -> PromptFile {
    PromptFile::read(&fixture("prompts.jsonl")).unwrap()
}

fn expected() -> HashMap<String, Tensor> {
    candle_core::safetensors::load(fixture("expected.safetensors"), &Device::Cpu).unwrap()
}

fn floats(tensor: &Tensor) -> Vec<f32> {
    tensor.flatten_all().unwrap().to_vec1().unwrap()
}

/// Largest and mean absolute difference.
fn differences(a: &[f32], b: &[f32]) -> (f64, f64) {
    assert_eq!(a.len(), b.len());
    let each = a.iter().zip(b).map(|(x, y)| f64::from((x - y).abs()));
    let (max, sum) = each.fold((0.0, 0.0), |(max, sum), d| (f64::max(max, d), sum + d));
    (max, sum / a.len() as f64)
}

fn json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn tokens_logits_and_neurons_match_hugging_face() {
    for model in models() {
        println!("on {}", model.device().kind().name());
        match_hugging_face(&model);
    }
}

fn match_hugging_face(model: &Model) {
    let expected = expected();
    let limits = &json(&fixture("expected.json"))["limits"];
    let mut pairs: HashMap<&str, (Vec<f32>, Vec<f32>)> = HashMap::new();
    for prompt in prompts().prompts {
        let want = |what: &str| &expected[&format!("{}.{what}", prompt.id)];
        let ids = model.tokenize(&prompt.text).unwrap();
        let want_ids = want("input_ids").to_dtype(DType::U32).unwrap();
        assert_eq!(ids, want_ids.to_vec1::<u32>().unwrap(), "{}", prompt.id);

        let mut neurons = Vec::new();
        let mut layers = Vec::new();
        let logits = model
            .run_with_logits(&ids, |layer| {
                layers.push(layer.layer);
                neurons.extend_from_slice(layer.values);
                Ok(())
            })
            .unwrap();
        assert_eq!(layers, [0, 1, 2]);
        for (key, got) in [("logits", logits), ("activations", neurons)] {
            let (all_got, all_want) = pairs.entry(key).or_default();
            all_got.extend(got);
            all_want.extend(floats(want(key)));
        }
    }
    for (key, (got, want)) in pairs {
        let (max, mean) = differences(&got, &want);
        println!(
            "{key}: max {max:.2e}, mean {mean:.2e}, limits {}",
            limits[key]
        );
        assert!(
            max <= limits[key]["max"].as_f64().unwrap(),
            "{key} max {max:e}"
        );
        assert!(
            mean <= limits[key]["mean"].as_f64().unwrap(),
            "{key} mean {mean:e}"
        );
    }
}

#[test]
fn recordings_match_values_worked_out_in_python() {
    let (model, expected) = (model(), expected());
    let limit = json(&fixture("expected.json"))["limits"]["activations"]["max"]
        .as_f64()
        .unwrap();
    for prompt in prompts().prompts {
        let recording = record(&model, &model.tokenize(&prompt.text).unwrap()).unwrap();
        let close = |got: &[f32], what: &str| {
            let (max, _) = differences(got, &floats(&expected[&format!("{}.{what}", prompt.id)]));
            assert!(max <= limit, "{} {what}: {max:e}", prompt.id);
        };
        close(&recording.first, "first");
        close(&recording.last, "last");
        match &recording.means {
            Some(means) => {
                close(&means.mean, "mean");
                close(&means.mean_abs, "mean_abs");
            }
            None => assert_eq!(prompt.id, "single-token"),
        }
        assert_eq!(recording.means.is_none(), recording.tokens == 1);
    }
}

fn scan(model: &Model, prompts: &PromptFile) -> Vec<Recording> {
    let ids = prompts
        .prompts
        .iter()
        .map(|p| model.tokenize(&p.text).unwrap());
    ids.map(|ids| record(model, &ids).unwrap()).collect()
}

/// The prompts with the single-token one first and again in the middle, so that
/// rows in the mean arrays do not line up with places in the prompt list.
fn prompts_with_gaps(dir: &Path) -> PromptFile {
    let text = std::fs::read_to_string(fixture("prompts.jsonl")).unwrap();
    let single = |id: &str| format!(r#"{{"id":"{id}","text":"H","label":"x"}}"#);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines.insert(2, single("gap-middle"));
    lines.insert(0, single("gap-first"));
    let path = dir.join("prompts.jsonl");
    std::fs::write(&path, lines.join("\n")).unwrap();
    PromptFile::read(&path).unwrap()
}

fn settings() -> ScanSettings {
    ScanSettings {
        tool_version: "test".to_owned(),
        threads: 2,
    }
}

#[test]
fn saved_files_hold_the_recordings_and_flag_undefined_means() {
    let (model, input, dir) = (
        model(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let prompts = prompts_with_gaps(input.path());
    let recordings = scan(&model, &prompts);
    let output = OutputDir::prepare(dir.path(), false).unwrap();
    let saved = output
        .save(&model, &prompts, &recordings, &settings())
        .unwrap();

    let arrays =
        candle_core::safetensors::load(dir.path().join(ARRAYS_FILE), &Device::Cpu).unwrap();
    assert_eq!(arrays.len(), 4);
    assert_eq!(arrays["first"].dims(), [7, 3, 40]);
    assert_eq!(arrays["last"].dims(), [7, 3, 40]);
    // A single-token prompt has no row at all, rather than zeros or NaN.
    assert_eq!(arrays["mean"].dims(), [4, 3, 40]);
    assert_eq!(arrays["mean_abs"].dims(), [4, 3, 40]);

    let manifest = json(&dir.path().join(MANIFEST_FILE));
    let mean_rows = manifest["prompts"].as_array().unwrap().iter();
    let mean_rows: Vec<_> = mean_rows.map(|p| p["mean_row"].as_u64()).collect();
    assert_eq!(
        mean_rows,
        [None, Some(0), Some(1), None, Some(2), Some(3), None]
    );
    let row = |name: &str, i: usize| floats(&arrays[name].get(i).unwrap());
    for (i, recording) in recordings.iter().enumerate() {
        let info = &manifest["prompts"][i];
        assert_eq!(info["id"], prompts.prompts[i].id);
        assert_eq!(info["label"], prompts.prompts[i].label);
        assert_eq!(info["tokens"], recording.tokens);
        assert_eq!(row("first", i), recording.first);
        assert_eq!(row("last", i), recording.last);
        match (&recording.means, info["mean_row"].as_u64()) {
            (Some(means), Some(mean_row)) => {
                assert_eq!(row("mean", mean_row as usize), means.mean);
                assert_eq!(row("mean_abs", mean_row as usize), means.mean_abs);
            }
            (None, None) => assert_eq!(recording.tokens, 1),
            other => panic!("means and `mean_row` disagree: {other:?}"),
        }
    }
    assert_eq!(manifest["model"]["layers"], 3);
    assert_eq!(manifest["model"]["neurons_per_layer"], 40);
    assert_eq!(manifest["model"]["id"], Value::Null);
    assert_eq!(manifest["model"]["weights_sha256"], model.weights_sha256());
    assert_eq!(manifest["prompts_sha256"], prompts.sha256);
    assert_eq!(manifest["settings"]["threads"], 2);
    assert_eq!(manifest["settings"]["device"], "cpu");
    assert_eq!(manifest["settings"].get("gpu"), None);
    let bytes = std::fs::metadata(dir.path().join(ARRAYS_FILE))
        .unwrap()
        .len();
    assert_eq!(saved.arrays_bytes, bytes);
    // No temporary files are left behind.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn the_full_mean_can_be_recovered() {
    let model = model();
    let ids = model.tokenize(&prompts().prompts[0].text).unwrap();
    let mut sums = Vec::new();
    model
        .run(&ids, |layer| {
            for i in 0..layer.neurons {
                let column = layer.values.iter().skip(i).step_by(layer.neurons);
                sums.push(column.map(|&v| f64::from(v)).sum::<f64>());
            }
            Ok(())
        })
        .unwrap();
    let recording = record(&model, &ids).unwrap();
    let count = recording.tokens as f64;
    for ((sum, first), mean) in sums
        .iter()
        .zip(&recording.first)
        .zip(&recording.means.unwrap().mean)
    {
        let full = (f64::from(*first) + (count - 1.0) * f64::from(*mean)) / count;
        assert!((full - sum / count).abs() < 1e-5);
    }
}

#[test]
fn a_file_with_only_single_token_prompts_can_be_saved() {
    let (model, dir) = (model(), tempfile::tempdir().unwrap());
    let path = dir.path().join("prompts.jsonl");
    std::fs::write(&path, r#"{"id":"a","text":"H","label":"x"}"#).unwrap();
    let prompts = PromptFile::read(&path).unwrap();
    let out = dir.path().join("out");
    let output = OutputDir::prepare(&out, false).unwrap();
    output
        .save(&model, &prompts, &scan(&model, &prompts), &settings())
        .unwrap();
    let arrays = candle_core::safetensors::load(out.join(ARRAYS_FILE), &Device::Cpu).unwrap();
    assert_eq!(arrays["mean"].dims(), [0, 3, 40]);
    assert_eq!(arrays["first"].dims(), [1, 3, 40]);
}

#[test]
fn existing_results_are_protected() {
    for name in [ARRAYS_FILE, MANIFEST_FILE] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(name), "old").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "keep").unwrap();
        let refused = OutputDir::prepare(dir.path(), false);
        assert!(matches!(refused, Err(Error::OutputExists { .. })));
        assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), b"old");

        let (model, prompts) = (model(), prompts());
        let output = OutputDir::prepare(dir.path(), true).unwrap();
        output
            .save(&model, &prompts, &scan(&model, &prompts), &settings())
            .unwrap();
        assert_ne!(std::fs::read(dir.path().join(name)).unwrap(), b"old");
        assert_eq!(
            std::fs::read(dir.path().join("notes.txt")).unwrap(),
            b"keep"
        );
    }
}

/// An output folder from someone else could hold links that point at the user's
/// own files. Saving must never write through them.
#[cfg(unix)]
#[test]
fn saving_does_not_write_through_links() {
    let (model, prompts) = (model(), prompts());
    let recordings = scan(&model, &prompts);
    let dir = tempfile::tempdir().unwrap();
    let (victim, out) = (dir.path().join("victim"), dir.path().join("out"));
    std::fs::create_dir(&out).unwrap();
    std::fs::write(&victim, "precious").unwrap();
    for name in [ARRAYS_FILE, MANIFEST_FILE] {
        for link in [name.to_owned(), format!("{name}.partial")] {
            std::os::unix::fs::symlink(&victim, out.join(link)).unwrap();
        }
    }
    let output = OutputDir::prepare(&out, true).unwrap();
    output
        .save(&model, &prompts, &recordings, &settings())
        .unwrap();
    assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
    for name in [ARRAYS_FILE, MANIFEST_FILE] {
        let saved = out.join(name).symlink_metadata().unwrap();
        assert!(saved.is_file(), "{name} is still a link");
    }
    // Both files get the usual permissions, so results can be shared.
    let mode = |name: &str| out.join(name).metadata().unwrap().permissions();
    assert_eq!(mode(ARRAYS_FILE), mode(MANIFEST_FILE));
}

#[test]
fn unusable_input_is_refused() {
    let model = model();
    for ids in [vec![], vec![321], vec![0; 129]] {
        let result = record(&model, &ids);
        assert!(matches!(result, Err(Error::InvalidInput { .. })), "{ids:?}");
    }
    assert!(record(&model, &[0; 128]).is_ok());
}

/// Copy the model to a new folder, changing one file.
fn changed(file: &str, change: impl Fn(Vec<u8>) -> Vec<u8>) -> Result<Model, Error> {
    let dir = tempfile::tempdir().unwrap();
    for name in ["config.json", "tokenizer.json", "model.safetensors"] {
        let mut bytes = std::fs::read(fixture(name)).unwrap();
        if name == file {
            bytes = change(bytes);
        }
        std::fs::write(dir.path().join(name), bytes).unwrap();
    }
    Model::load(&ModelFiles::from_dir(dir.path()).unwrap())
}

/// Replace some text in a file.
fn replace(from: &str, to: &str) -> impl Fn(Vec<u8>) -> Vec<u8> {
    move |bytes| {
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains(from), "{from}");
        text.replace(from, to).into_bytes()
    }
}

/// Hugging Face ignores truncation and padding stored in `tokenizer.json`.
#[test]
fn truncation_and_padding_in_the_tokenizer_file_are_ignored() {
    for (from, to) in [
        (
            "\"truncation\": null",
            r#""truncation": {"direction": "Right", "max_length": 5,
                "strategy": "LongestFirst", "stride": 0}"#,
        ),
        (
            "\"padding\": null",
            r#""padding": {"strategy": {"Fixed": 32}, "direction": "Right",
                "pad_to_multiple_of": null, "pad_id": 0, "pad_type_id": 0, "pad_token": "!"}"#,
        ),
    ] {
        let other = changed("tokenizer.json", replace(from, to)).unwrap();
        let expected = expected();
        for prompt in prompts().prompts {
            let want = &expected[&format!("{}.input_ids", prompt.id)];
            let want = want.to_dtype(DType::U32).unwrap().to_vec1::<u32>().unwrap();
            assert_eq!(other.tokenize(&prompt.text).unwrap(), want, "{to}");
        }
    }
}

/// The tiny and the real model share these two values, so comparing them with
/// Hugging Face cannot show that the values are read from the file.
#[test]
fn norm_epsilon_and_rope_base_come_from_the_config() {
    let logits = |model: &Model| {
        let ids = model.tokenize(&prompts().prompts[0].text).unwrap();
        model.run_with_logits(&ids, |_| Ok(())).unwrap()
    };
    let original = logits(&model());
    for (from, to) in [
        ("\"rms_norm_eps\": 1e-06", "\"rms_norm_eps\": 0.01"),
        ("\"rope_theta\": 1000000.0", "\"rope_theta\": 10000.0"),
    ] {
        let other = changed("config.json", replace(from, to)).unwrap();
        let (max, _) = differences(&original, &logits(&other));
        assert!(max > 0.01, "{to} changed the logits by only {max:e}");
    }
}

#[test]
fn damaged_models_give_typed_errors() {
    let truncated = changed("model.safetensors", |b| b[..b.len() / 2].to_vec());
    assert!(matches!(truncated, Err(Error::InvalidModel { .. })));
    let tokenizer = changed("tokenizer.json", |_| b"{}".to_vec());
    assert!(matches!(tokenizer, Err(Error::InvalidModel { .. })));

    // The weights hold three layers of 40 neurons.
    for (from, to, message) in [
        (
            "\"num_hidden_layers\": 3",
            "\"num_hidden_layers\": 4",
            "is missing",
        ),
        (
            "\"num_hidden_layers\": 3",
            "\"num_hidden_layers\": 2",
            "unexpected tensor",
        ),
        (
            "\"intermediate_size\": 40",
            "\"intermediate_size\": 41",
            "has shape",
        ),
    ] {
        match changed("config.json", replace(from, to)) {
            Err(Error::InvalidModel { reason, .. }) => {
                assert!(reason.contains(message), "{reason}")
            }
            other => panic!("{to}: {other:?}"),
        }
    }
    let other = changed("config.json", replace("\"qwen2\"", "\"llama\""));
    assert!(matches!(other, Err(Error::UnsupportedModel { .. })));
}
