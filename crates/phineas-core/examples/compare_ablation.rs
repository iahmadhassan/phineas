//! Developer command: check ablation, packing and gradients on the real model.
//!
//! First make the reference data as described in `tools/reference/README.md` and the
//! prompts as described in `tools/addition/README.md`. Then, from the repository root:
//!
//! ```text
//! cargo run --release -p phineas-core --example compare_ablation
//! ```
//!
//! `--device cuda` checks the GPU instead, in a build with `--features cuda`.
//!
//! It passes only if all of these hold:
//!
//! - **Ablation:** with the same neurons switched off, Rust matches Hugging Face within
//!   the frozen limits, and does not match the two cases that are wrong on purpose.
//! - **Packing:** questions give the same answers packed and one at a time, with logits
//!   and neurons within the same limits, with and without ablation.
//! - **Gradients:** they match Hugging Face within a limit set by the same rule.

mod reference_support;

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;

use candle_core::{DType, Tensor};
use phineas_core::ablation::{Ablation, NeuronSet};
use phineas_core::model::{HubModel, Input, Model, ModelFiles, VERIFIED_PROMPT_TOKENS};
use phineas_core::questions::{Pack, Question, QuestionFile, mark, pack};
use reference_support::{
    AnyResult, Difference, REFERENCE_SHA256, approved_reference, device, device_and_output, load,
    number, sha256, top, wide,
};
use serde_json::{Value, json};

const SUMMARY: &str = "results/reference/ablation.json";
const RAW: &str = "results/raw/reference-ablation";
const QUESTIONS: &str = "results/addition/prompts/find";

fn main() -> AnyResult<ExitCode> {
    let (device, output) = device_and_output("rust-ablation-comparison")?;
    // If this run stops early, an older PASS must not be left behind.
    match std::fs::remove_file(&output) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let limits = approved_reference()?["proposed_limits"].take();
    let summary: Value = serde_json::from_slice(&std::fs::read(SUMMARY)?)?;
    let hub = HubModel::qwen2_5_0_5b();
    if summary["revision"] != hub.revision() {
        return Err("the reference is for a different commit of the model".into());
    }
    let model = Model::load_on(&ModelFiles::from_hub(&hub, None)?, device)?;
    let edits = load(RAW, "cases", &summary["output_files_sha256"])?;

    let (ablation_passed, ablation) = check_ablation(&model, &limits, &summary, &edits)?;
    let (gradients_passed, gradients) = check_gradients(&model, &summary)?;
    let (packing_passed, packing) = check_packing(&model, &limits, &edits)?;
    let passed = ablation_passed && gradients_passed && packing_passed;
    println!("{}", if passed { "PASS" } else { "FAIL" });

    let mut result = json!({
        "passed": passed,
        "reference_sha256": REFERENCE_SHA256,
        "ablation_reference_sha256": sha256(&std::fs::read(SUMMARY)?),
        "cargo_lock_sha256": sha256(&std::fs::read("Cargo.lock")?),
        "model": hub.id(),
        "revision": hub.revision(),
        "phineas_core_version": env!("CARGO_PKG_VERSION"),
        "rayon_num_threads": std::env::var("RAYON_NUM_THREADS").ok(),
        "ablation": ablation,
        "gradients": gradients,
        "packing": packing,
    });
    device::record(&mut result, model.device());
    std::fs::write(&output, serde_json::to_string_pretty(&result)? + "\n")?;
    println!("wrote {output}");
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Differences for the logits and for each layer, with and without position 0.
struct Comparison {
    logits: Difference,
    all: Vec<Difference>,
    later: Vec<Difference>,
}

impl Comparison {
    fn new(layers: usize) -> Self {
        Self {
            logits: Difference::default(),
            all: vec![Difference::default(); layers],
            later: vec![Difference::default(); layers],
        }
    }

    /// The largest share of any limit, for the logits and for the layers. Above 1 is
    /// a failure.
    fn shares(&self, limits: &Value) -> (f64, f64) {
        let layers = (0..self.all.len()).map(|i| {
            let all = self.all[i].share(&limits["layers"][i]);
            all.max(self.later[i].share(&limits["layers_without_position_0"][i]))
        });
        (
            self.logits.share(&limits["logits"]),
            layers.fold(0.0, f64::max),
        )
    }
}

/// The ablation that a case describes.
fn ablation(model: &Model, edits: &HashMap<String, Tensor>, case: &str) -> AnyResult<Ablation> {
    let (layers, width) = (model.config().layers, model.config().neurons_per_layer);
    let neurons = edits[&format!("{case}.neurons")].to_dtype(DType::U32)?;
    let neurons: Vec<u32> = neurons.to_vec1()?;
    let values: Vec<f32> = edits[&format!("{case}.values")].to_vec1()?;
    let set = NeuronSet::new(layers, width, neurons.iter().map(|&n| n as usize))?;
    if case.ends_with("-zero") {
        assert!(values.iter().all(|&v| v == 0.0));
        return Ok(Ablation::zero(&set));
    }
    let mut means = vec![f32::NAN; layers * width];
    for (&neuron, &value) in neurons.iter().zip(&values) {
        means[neuron as usize] = value;
    }
    Ok(Ablation::mean(&set, &means)?)
}

fn check_ablation(
    model: &Model,
    limits: &Value,
    summary: &Value,
    edits: &HashMap<String, Tensor>,
) -> AnyResult<(bool, Value)> {
    let (layers, width) = (model.config().layers, model.config().neurons_per_layer);
    let vocabulary = model.config().vocab_size;
    let tie_gap = 2.0 * number(&limits["logits"]["max"]);
    let (mut passed, mut rows) = (true, Vec::new());
    println!("Ablation: Rust against Hugging Face eager f32, as a share of the frozen limits");
    println!("case                              logits    layers    tokens that differ (ties)");
    for (case, info) in summary["cases"].as_object().ok_or("no cases")? {
        let ablation = ablation(model, edits, case)?;
        let mut comparison = Comparison::new(layers);
        let (mut positions, mut ties, mut wrong_tops) = (0, 0, 0);
        for prompt in summary["prompts"].as_array().ok_or("no prompts")? {
            let name = format!("{case}/{}", prompt.as_str().ok_or("bad prompt name")?);
            let reference = load(RAW, &name, &summary["output_files_sha256"])?;
            let ids: Vec<u32> = reference["input_ids"].to_dtype(DType::U32)?.to_vec1()?;
            let mut ours = Vec::with_capacity(layers);
            let hidden = model.run_input(&Input::single(&ids), Some(&ablation), |layer| {
                ours.push(layer.values.to_vec());
                Ok(())
            })?;
            for (i, ours) in ours.iter().enumerate() {
                let theirs = wide(&reference["activations"].get(i)?)?;
                comparison.all[i].add(ours, &theirs);
                comparison.later[i].add(&ours[width..], &theirs[width..]);
            }
            let logits = model.logits(&hidden, &(0..ids.len()).collect::<Vec<_>>())?;
            let theirs = wide(&reference["logits"])?;
            comparison.logits.add(&logits, &theirs);
            let pairs = logits.chunks_exact(vocabulary);
            for (ours, theirs) in pairs.zip(theirs.chunks_exact(vocabulary)) {
                let our_top = top(ours.iter().map(|&v| f64::from(v)));
                let their_top = top(theirs.iter().copied());
                positions += 1;
                if our_top != their_top {
                    let tie = theirs[their_top] - theirs[our_top] <= tie_gap;
                    *(if tie { &mut ties } else { &mut wrong_tops }) += 1;
                }
            }
        }
        let (logits, worst_layer) = comparison.shares(limits);
        let matches = logits.max(worst_layer) <= 1.0 && wrong_tops == 0;
        let as_expected = info["must_match"] == matches;
        passed &= as_expected;
        println!(
            "{case:32}  {logits:<8.3}  {worst_layer:<8.3}  {wrong_tops} of {positions} ({ties})  {}{}",
            if matches { "matches" } else { "does not match" },
            if as_expected { "" } else { "   UNEXPECTED" },
        );
        rows.push(json!({
            "case": case, "neurons": info["neurons"], "must_match": info["must_match"],
            "matches": matches, "logits_share_of_limit": logits,
            "worst_layer_share_of_limit": worst_layer, "logits": comparison.logits.json(),
            "top_token": {"positions": positions, "ties": ties, "wrong": wrong_tops},
        }));
    }
    Ok((passed, Value::from(rows)))
}

fn check_gradients(model: &Model, summary: &Value) -> AnyResult<(bool, Value)> {
    let limit = &summary["gradients"]["limit"];
    let reference = load(RAW, "gradients", &summary["output_files_sha256"])?;
    let width = model.config().neurons_per_layer;
    let mut difference = Difference::default();
    for entry in summary["gradients"]["questions"]
        .as_array()
        .ok_or("no questions")?
    {
        let mut entry = entry.clone();
        entry["group"] = entry["id"].clone();
        let question: Question = serde_json::from_value(entry)?;
        let theirs = &reference[&question.id];
        let runs = pack(model, std::slice::from_ref(&question), 0)?;
        model.neuron_gradients(runs[0].input(), &runs[0].targets(), |layer, gradients| {
            let theirs = wide(&theirs.get(layer.layer)?).map_err(candle_core::Error::msg)?;
            assert_eq!(theirs.len() % width, 0);
            difference.add(gradients, &theirs);
            Ok(())
        })?;
    }
    let share = difference.share(limit);
    println!("Gradients: largest share of the limit {share:.3}");
    let row = json!({"share_of_limit": share, "difference": difference.json(), "limit": limit});
    Ok((share <= 1.0, row))
}

/// Every logit and neuron value of one question's own tokens, and its mark.
struct Answered {
    logits: Vec<f32>,
    neurons: Vec<Vec<f32>>,
    correct: bool,
}

fn answer(model: &Model, pack: &Pack, ablation: Option<&Ablation>) -> AnyResult<Vec<Answered>> {
    let mut layers = Vec::new();
    let hidden = model.run_input(pack.input(), ablation, |layer| {
        layers.push(layer.values.to_vec());
        Ok(())
    })?;
    let width = model.config().neurons_per_layer;
    let marks = mark(model, pack, ablation)?;
    let questions = pack.input().endings().iter().zip(marks);
    questions
        .map(|(rows, mark)| {
            let own = rows.start * width..rows.end * width;
            Ok(Answered {
                logits: model.logits(&hidden, &rows.clone().collect::<Vec<_>>())?,
                neurons: layers.iter().map(|l| l[own.clone()].to_vec()).collect(),
                correct: mark.correct,
            })
        })
        .collect()
}

fn check_packing(
    model: &Model,
    limits: &Value,
    edits: &HashMap<String, Tensor>,
) -> AnyResult<(bool, Value)> {
    let mut questions = Vec::new();
    for name in ["sums", "copying", "language"] {
        let path = Path::new(QUESTIONS).join(format!("{name}.jsonl"));
        questions.extend(QuestionFile::read(&path)?.questions);
    }
    let alone = pack(model, &questions, 0)?;
    let packs = pack(model, &questions, VERIFIED_PROMPT_TOKENS)?;
    let widen = |values: &[f32]| values.iter().map(|&v| f64::from(v)).collect::<Vec<_>>();
    let (mut passed, mut rows) = (true, Vec::new());
    println!(
        "Packing: {} questions in {} runs against one at a time, as a share of the frozen limits",
        questions.len(),
        packs.len()
    );
    for case in [None, Some("large-mean"), Some("large-zero")] {
        let ablation = case.map(|c| ablation(model, edits, c)).transpose()?;
        let mut comparison = Comparison::new(model.config().layers);
        let (mut changed, mut correct) = (0, 0);
        for pack in &packs {
            for (member, packed) in
                pack.members()
                    .iter()
                    .zip(answer(model, pack, ablation.as_ref())?)
            {
                // `alone` is grouped by worked examples, so look the question up.
                let single = alone
                    .iter()
                    .find(|p| p.members()[0].index() == member.index())
                    .ok_or("a question is missing")?;
                let single = answer(model, single, ablation.as_ref())?.remove(0);
                comparison
                    .logits
                    .add(&packed.logits, &widen(&single.logits));
                for (i, (a, b)) in packed.neurons.iter().zip(&single.neurons).enumerate() {
                    // These rows never include position 0.
                    comparison.all[i].add(a, &widen(b));
                    comparison.later[i].add(a, &widen(b));
                }
                changed += usize::from(packed.correct != single.correct);
                correct += usize::from(single.correct);
            }
        }
        let (logits, worst_layer) = comparison.shares(limits);
        let matches = logits.max(worst_layer) <= 1.0 && changed == 0;
        passed &= matches;
        let name = case.unwrap_or("no ablation");
        println!(
            "{name:14}  logits {logits:.3}  layers {worst_layer:.3}  marks that differ {changed} \
             ({correct} of {} correct){}",
            questions.len(),
            if matches { "" } else { "   OVER THE LIMIT" },
        );
        rows.push(json!({
            "ablation": case, "matches": matches, "questions": questions.len(),
            "runs": packs.len(), "marks_that_differ": changed, "correct_one_at_a_time": correct,
            "logits": comparison.logits.json(), "logits_share_of_limit": logits,
            "worst_layer_share_of_limit": worst_layer,
        }));
    }
    Ok((passed, Value::from(rows)))
}
