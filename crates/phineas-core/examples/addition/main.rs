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

use phineas_core::model::{HubModel, Model, ModelFiles};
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
  score [rehearsal]   analyse the finished held-out run";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["baseline"] => runs::baseline(),
        ["map"] => runs::map(),
        ["estimate"] => runs::estimate(),
        ["validate"] => runs::validate(),
        ["choose"] => report::choose(),
        ["inspect"] => inspect::inspect(),
        ["secondary"] => secondary::secondary(),
        ["rehearse"] => runs::held_out(runs::Mode::Rehearsal, false),
        ["rehearse", "formats"] => runs::held_out(runs::Mode::Rehearsal, true),
        ["held-out"] => runs::held_out(runs::Mode::Real, false),
        ["held-out", "formats"] => runs::held_out(runs::Mode::Real, true),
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

fn load_model() -> AnyResult<Model> {
    let hub = HubModel::qwen2_5_0_5b();
    Ok(Model::load(&ModelFiles::from_hub(&hub, None)?)?)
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
