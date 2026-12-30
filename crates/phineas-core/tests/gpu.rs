//! Checks that need an NVIDIA GPU. They run only in a build with the `cuda` feature, so
//! never in CI; see `docs/GPU.md`.

#![cfg(feature = "cuda")]
#![allow(
    clippy::unwrap_used,
    reason = "a test should stop at the first surprise"
)]

use std::path::Path;

use phineas_core::ablation::{Ablation, NeuronSet};
use phineas_core::model::{Device, DeviceKind, Input, Model, ModelFiles, Target};
use phineas_core::recording::{MANIFEST_FILE, OutputDir, PromptFile, ScanSettings, record};

const LAYERS: usize = 3;
const WIDTH: usize = 40;

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny-qwen2")
}

fn model(kind: DeviceKind) -> Model {
    let files = ModelFiles::from_dir(&fixture()).unwrap();
    Model::load_on(&files, Device::open(kind).unwrap()).unwrap()
}

/// Three questions packed together, so that positions repeat and rows are masked.
fn input() -> Input {
    let endings = [vec![7, 40, 12], vec![100], vec![3, 3, 250, 18, 90]];
    Input::packed(&[5, 9, 200, 31], &endings)
}

fn ablations() -> [Ablation; 2] {
    let set = NeuronSet::new(LAYERS, WIDTH, [0, 7, 39, 45, 81, 119]).unwrap();
    let means: Vec<f32> = (0..LAYERS * WIDTH).map(|i| (i as f32).sin()).collect();
    [Ablation::zero(&set), Ablation::mean(&set, &means).unwrap()]
}

/// Every neuron and then every logit.
fn run(model: &Model, ablation: Option<&Ablation>) -> Vec<f32> {
    let (input, mut values) = (input(), Vec::new());
    let hidden = model.run_input(&input, ablation, |layer| {
        values.extend_from_slice(layer.values);
        Ok(())
    });
    let rows: Vec<usize> = (0..input.ids().len()).collect();
    values.extend(model.logits(&hidden.unwrap(), &rows).unwrap());
    values
}

/// Every gradient.
fn gradients(model: &Model) -> Vec<f32> {
    let targets = [(4, 40), (5, 12), (9, 250)].map(|(row, token)| Target { row, token });
    let mut values = Vec::new();
    let done = model.neuron_gradients(&input(), &targets, |_, gradients| {
        values.extend_from_slice(gradients);
        Ok(())
    });
    done.unwrap();
    values
}

#[test]
fn the_gpu_gives_the_same_answers_as_the_cpu() {
    let (cpu, gpu) = (model(DeviceKind::Cpu), model(DeviceKind::Cuda));
    assert_eq!(gpu.device().kind(), DeviceKind::Cuda);
    let close = |what: &str, a: Vec<f32>, b: Vec<f32>| {
        assert_eq!(a.len(), b.len());
        let each = a.iter().zip(&b).map(|(a, b)| (a - b).abs());
        let largest = each.fold(0.0, f32::max);
        println!("{what}: {largest:e}");
        assert!(largest < 1e-4, "{what} differ by {largest}");
    };
    let [zero, mean] = ablations();
    close("unmodified", run(&cpu, None), run(&gpu, None));
    close(
        "zero ablation",
        run(&cpu, Some(&zero)),
        run(&gpu, Some(&zero)),
    );
    close(
        "mean ablation",
        run(&cpu, Some(&mean)),
        run(&gpu, Some(&mean)),
    );
    close("gradients", gradients(&cpu), gradients(&gpu));
}

/// Experiments share one model between threads.
#[test]
fn threads_that_share_the_gpu_do_not_disturb_each_other() {
    let mean = &ablations()[1];
    // A new model each time, so that threads use its weights straight after loading.
    for _ in 0..5 {
        let model = model(DeviceKind::Cuda);
        let results: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|i| {
                    let (model, ablation) = (&model, (i % 2 == 1).then_some(mean));
                    scope.spawn(move || (0..20).map(|_| run(model, ablation)).collect::<Vec<_>>())
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for (i, runs) in results.iter().enumerate() {
            let alone = run(&model, (i % 2 == 1).then_some(mean));
            assert!(runs.iter().all(|run| *run == alone), "thread {i}");
        }
    }
}

#[test]
fn a_saved_scan_names_the_gpu_and_its_driver() {
    let (model, dir) = (model(DeviceKind::Cuda), tempfile::tempdir().unwrap());
    let prompts = PromptFile::read(&fixture().join("prompts.jsonl")).unwrap();
    let texts = prompts.prompts.iter();
    let recordings: Vec<_> = texts
        .map(|p| record(&model, &model.tokenize(&p.text).unwrap()).unwrap())
        .collect();
    let settings = ScanSettings {
        tool_version: "test".to_owned(),
        threads: 1,
    };
    let output = OutputDir::prepare(dir.path(), false).unwrap();
    output
        .save(&model, &prompts, &recordings, &settings)
        .unwrap();
    let saved = std::fs::read(dir.path().join(MANIFEST_FILE)).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    let settings = &saved["settings"];
    assert_eq!(settings["device"], "cuda");
    let gpu = model.device().gpu().unwrap();
    assert_eq!(settings["gpu"]["name"], gpu.name);
    assert_eq!(settings["gpu"]["driver"], gpu.driver);
    assert!(!gpu.name.is_empty());
    assert!(
        gpu.driver.starts_with(|c: char| c.is_ascii_digit()),
        "{gpu:?}"
    );
}
