//! Developer command: compare the real model with the Hugging Face reference.
//!
//! First make the reference data as described in `tools/reference/README.md`.
//! Then, from the repository root:
//!
//! ```text
//! cargo run --release -p phineas-core --example compare_reference
//! ```
//!
//! `--device cuda` checks the GPU instead, in a build with `--features cuda`.
//!
//! The run passes only if token ids are identical and every limit holds against
//! Hugging Face's eager f32 run. The comparison with f64 is information only. The
//! limits are explained in `docs/METHODS.md`. They are frozen.

mod reference_support;

use std::path::Path;
use std::process::ExitCode;

use candle_core::DType;
use phineas_core::model::{HubModel, Model, ModelFiles};
use phineas_core::recording::PromptFile;
use reference_support::{
    AnyResult, Difference, REFERENCE_SHA256, approved_reference, device, device_and_output, load,
    number, sha256, top, wide,
};
use serde_json::json;

const RAW: &str = "results/raw/reference";
const PROMPTS: &str = "tools/reference/prompts.jsonl";

fn main() -> AnyResult<ExitCode> {
    let (device, output) = device_and_output("rust-comparison")?;
    // If this run stops early, an older PASS must not be left behind.
    match std::fs::remove_file(&output) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let reference = approved_reference()?;
    let (metadata, limits) = (&reference["metadata"], &reference["proposed_limits"]);
    let hashes = &metadata["output_files_sha256"];
    let prompts = PromptFile::read(Path::new(PROMPTS))?;
    if metadata["prompts_sha256"] != prompts.sha256 {
        return Err("the prompts are not the ones the limits were measured on".into());
    }
    let hub = HubModel::qwen2_5_0_5b();
    if metadata["revision"] != hub.revision() {
        return Err("the reference is for a different commit of the model".into());
    }
    let model = Model::load_on(&ModelFiles::from_hub(&hub, None)?, device)?;
    if metadata["model_files_sha256"]["model.safetensors"] != model.weights_sha256() {
        return Err("the weights are not the ones the reference was made with".into());
    }

    let layers = model.config().layers;
    let width = model.config().neurons_per_layer;
    let vocabulary = model.config().vocab_size;
    let (mut logits_f32, mut logits_f64) = (Difference::default(), Difference::default());
    let mut all_f32 = vec![Difference::default(); layers];
    let mut later_f32 = all_f32.clone();
    let mut all_f64 = all_f32.clone();
    let mut later_f64 = all_f32.clone();
    let tie_gap = 2.0 * number(&limits["logits"]["max"]);
    let (mut positions, mut ids_match) = (0, true);
    let (mut ties, mut wrong_tops) = (Vec::new(), Vec::new());

    for prompt in &prompts.prompts {
        let eager = load(RAW, &format!("eager-f32/{}", prompt.id), hashes)?;
        let exact = load(RAW, &format!("sdpa-f64/{}", prompt.id), hashes)?;
        let expected_ids = eager["input_ids"].to_dtype(DType::U32)?.to_vec1::<u32>()?;
        let ids = model.tokenize(&prompt.text)?;
        if ids != expected_ids {
            println!("token ids differ for `{}`", prompt.id);
            ids_match = false;
        }

        let mut ours = Vec::with_capacity(layers);
        let logits = model.run_with_logits(&expected_ids, |layer| {
            ours.push(layer.values.to_vec());
            Ok(())
        })?;
        for (layer, ours) in ours.iter().enumerate() {
            for (reference, all, later) in [
                (&eager, &mut all_f32, &mut later_f32),
                (&exact, &mut all_f64, &mut later_f64),
            ] {
                let theirs = wide(&reference["activations"].get(layer)?)?;
                all[layer].add(ours, &theirs);
                later[layer].add(&ours[width..], &theirs[width..]);
            }
        }
        let eager_logits = wide(&eager["logits"])?;
        logits_f32.add(&logits, &eager_logits);
        logits_f64.add(&logits, &wide(&exact["logits"])?);
        for (i, (ours, theirs)) in logits
            .chunks_exact(vocabulary)
            .zip(eager_logits.chunks_exact(vocabulary))
            .enumerate()
        {
            positions += 1;
            let our_top = top(ours.iter().map(|&v| f64::from(v)));
            let their_top = top(theirs.iter().copied());
            if our_top != their_top {
                // The reference gap between the two tokens that swapped.
                let gap = theirs[their_top] - theirs[our_top];
                let entry = json!({"prompt": prompt.id, "position": i, "reference_gap": gap});
                if gap <= tie_gap {
                    ties.push(entry);
                } else {
                    wrong_tops.push(entry);
                }
            }
        }
    }

    println!("Rust against Hugging Face eager f32 (this decides pass or fail)");
    println!(
        "            all positions           without position 0      share of   Rust vs f64    HF vs f64"
    );
    println!(
        "layer       max        mean         max        mean         limit      mean           mean"
    );
    let hf = &reference["differences"]["eager-f32 vs sdpa-f64"];
    let mut rows = Vec::new();
    let mut worst = logits_f32.share(&limits["logits"]);
    println!(
        "logits      {:.2e}   {:.2e}     {:21}   {worst:.3}      {:.2e}       {:.2e}",
        logits_f32.max,
        logits_f32.mean(),
        "",
        logits_f64.mean(),
        number(&hf["logits"]["mean"]),
    );
    for i in 0..layers {
        let share = all_f32[i]
            .share(&limits["layers"][i])
            .max(later_f32[i].share(&limits["layers_without_position_0"][i]));
        worst = worst.max(share);
        println!(
            "{i:<9}   {:.2e}   {:.2e}     {:.2e}   {:.2e}     {share:.3}      {:.2e}       {:.2e}{}",
            all_f32[i].max,
            all_f32[i].mean(),
            later_f32[i].max,
            later_f32[i].mean(),
            all_f64[i].mean(),
            number(&hf["layers"][i]["mean"]),
            if share > 1.0 { "   OVER THE LIMIT" } else { "" },
        );
        rows.push(json!({
            "all_positions": all_f32[i].json(),
            "without_position_0": later_f32[i].json(),
            "share_of_limit": share,
            "limit": {
                "all_positions": limits["layers"][i],
                "without_position_0": limits["layers_without_position_0"][i],
            },
            "information_only_vs_f64": {
                "all_positions": all_f64[i].json(),
                "without_position_0": later_f64[i].json(),
            },
        }));
    }
    let passed = ids_match && worst <= 1.0 && wrong_tops.is_empty();
    let agree = positions - ties.len() - wrong_tops.len();
    println!("token ids identical: {ids_match}");
    println!(
        "top token: {agree} of {positions} agree, {} ties, {} wrong",
        ties.len(),
        wrong_tops.len()
    );
    println!("largest share of any limit: {worst:.3}");
    println!("{}", if passed { "PASS" } else { "FAIL" });

    let mut summary = json!({
        "passed": passed,
        "compared_with": "eager-f32",
        "reference_sha256": REFERENCE_SHA256,
        "cargo_lock_sha256": sha256(&std::fs::read("Cargo.lock")?),
        "model": hub.id(),
        "revision": hub.revision(),
        "phineas_core_version": env!("CARGO_PKG_VERSION"),
        "rayon_num_threads": std::env::var("RAYON_NUM_THREADS").ok(),
        "token_ids_identical": ids_match,
        "largest_share_of_any_limit": worst,
        "top_token": {
            "positions": positions, "agree": agree, "ties": ties, "wrong": wrong_tops,
            "tie_gap": tie_gap,
        },
        "logits": {
            "difference": logits_f32.json(),
            "limit": limits["logits"],
            "information_only_vs_f64": logits_f64.json(),
        },
        "layers": rows,
    });
    device::record(&mut summary, model.device());
    std::fs::write(&output, serde_json::to_string_pretty(&summary)? + "\n")?;
    println!("wrote {output}");
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
