//! `phineas scan`: run prompts through the model and save its neurons.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use indicatif::{HumanBytes, HumanCount, ProgressBar, ProgressStyle};
use phineas_core::Error;
use phineas_core::model::{
    Device, DeviceKind, DownloadProgress, HubModel, Model, ModelFiles, VERIFIED_PROMPT_TOKENS,
};
use phineas_core::recording::{
    ARRAYS_FILE, MANIFEST_FILE, OutputDir, PromptFile, ScanSettings, record,
};

use crate::{CommandResult, threads};

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Prompts to run: a JSON Lines file with `id`, `text` and `label` on each line
    #[arg(long, value_name = "FILE")]
    prompts: PathBuf,

    /// Folder to write the results to
    #[arg(long, value_name = "DIR")]
    out: PathBuf,

    /// Replace results that are already in the output folder
    #[arg(long)]
    force: bool,

    /// Where to run the model: `cpu`, or `cuda` for an NVIDIA GPU
    #[arg(long, default_value = "cpu")]
    device: DeviceKind,

    /// Number of threads [default: one per physical core]
    #[arg(long, value_name = "N")]
    threads: Option<NonZeroUsize>,

    /// Qwen2 model on Hugging Face [default: Qwen/Qwen2.5-0.5B]
    #[arg(long, value_name = "OWNER/NAME", requires = "revision")]
    model: Option<String>,

    /// Full commit hash of the model
    #[arg(long, value_name = "HASH", requires = "model")]
    revision: Option<String>,

    /// Use a model in a local folder instead of downloading one
    #[arg(long, value_name = "DIR", conflicts_with = "model")]
    model_dir: Option<PathBuf>,
}

pub fn run(args: &Args) -> CommandResult {
    let threads = threads::set(args.threads);

    // Check everything that is quick to check before loading the model.
    let prompts = PromptFile::read(&args.prompts)?;
    let output = OutputDir::prepare(&args.out, args.force).map_err(|e| match e {
        Error::OutputExists { .. } => format!("{e} (use --force to replace them)"),
        _ => e.to_string(),
    })?;
    let device = Device::open(args.device)?;
    let model = Model::load_on(&find_model(args)?, device)?;
    let inputs = prompts
        .prompts
        .iter()
        .map(|prompt| {
            let ids = model.tokenize(&prompt.text)?;
            model.check_input(&ids).map(|()| ids)
        })
        .zip(&prompts.prompts)
        .map(|(ids, prompt)| ids.map_err(|e| format!("prompt `{}`: {e}", prompt.id)))
        .collect::<Result<Vec<_>, _>>()?;

    let long = inputs
        .iter()
        .filter(|ids| ids.len() > VERIFIED_PROMPT_TOKENS);
    let long = long.count();
    if long > 0 {
        eprintln!(
            "warning: {long} prompt(s) have more than {VERIFIED_PROMPT_TOKENS} tokens; results at \
             that length are not verified against Hugging Face yet (`tokens` in {MANIFEST_FILE} \
             shows which)"
        );
    }

    let tokens: usize = inputs.iter().map(Vec::len).sum();
    let bar = progress_bar(
        tokens as u64,
        "Scanning {wide_bar} {pos}/{len} tokens, {eta} left",
    )?;
    let start = Instant::now();
    let mut recordings = Vec::with_capacity(inputs.len());
    for (ids, prompt) in inputs.iter().zip(&prompts.prompts) {
        let recording = record(&model, ids).map_err(|e| format!("prompt `{}`: {e}", prompt.id))?;
        recordings.push(recording);
        bar.inc(ids.len() as u64);
    }
    let seconds = start.elapsed().as_secs_f64();
    bar.finish_and_clear();

    let settings = ScanSettings {
        tool_version: env!("CARGO_PKG_VERSION").to_owned(),
        threads,
    };
    let saved = output.save(&model, &prompts, &recordings, &settings)?;

    let place = match model.device().gpu() {
        Some(gpu) => format!("on {}", gpu.name),
        None => format!("with {threads} threads"),
    };
    println!(
        "Scanned {} prompts, {} tokens in {seconds:.2} s: {:.0} tokens per second {place}",
        HumanCount(inputs.len() as u64),
        HumanCount(tokens as u64),
        tokens as f64 / seconds,
    );
    for (name, bytes) in [
        (ARRAYS_FILE, saved.arrays_bytes),
        (MANIFEST_FILE, saved.manifest_bytes),
    ] {
        let path = args.out.join(name);
        println!("  {} ({})", path.display(), HumanBytes(bytes));
    }
    let undefined = recordings.iter().filter(|r| r.means.is_none()).count();
    if undefined > 0 {
        eprintln!(
            "warning: {undefined} prompt(s) have only one token, so their means are undefined; \
             `mean_row` is null for them in {MANIFEST_FILE}"
        );
    }
    Ok(())
}

fn find_model(args: &Args) -> Result<ModelFiles, Box<dyn std::error::Error>> {
    if let Some(dir) = &args.model_dir {
        return Ok(ModelFiles::from_dir(dir)?);
    }
    let model = match (&args.model, &args.revision) {
        (Some(id), Some(revision)) => HubModel::new(id, revision)?,
        _ => HubModel::qwen2_5_0_5b(),
    };
    let bar = progress_bar(
        0,
        "Downloading {msg} {wide_bar} {bytes}/{total_bytes}, {eta} left",
    )?;
    let shown = bar.clone();
    let files = ModelFiles::from_hub(
        &model,
        Some(Arc::new(move |progress: DownloadProgress| {
            shown.set_length(progress.total);
            shown.set_message(progress.file);
            shown.set_position(progress.bytes);
        })),
    );
    bar.finish_and_clear();
    files.map_err(|e| match e {
        Error::Network { .. } => {
            format!("{e}\nTo use a model you already have, pass --model-dir").into()
        }
        _ => e.into(),
    })
}

fn progress_bar(length: u64, template: &str) -> Result<ProgressBar, Box<dyn std::error::Error>> {
    let style = ProgressStyle::with_template(template)?;
    Ok(ProgressBar::new(length).with_style(style))
}
