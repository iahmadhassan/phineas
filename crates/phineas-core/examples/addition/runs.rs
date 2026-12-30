//! The steps that run the model.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use candle_core::{Device, Tensor};
use phineas_core::model::{DeviceKind, HubModel, Model};
use phineas_core::questions::{ActivationMeans, Pack};
use phineas_core::scoring::{TaskActivity, activation_contrast, selective_damage};
use serde_json::{Value, json};

use super::conditions::{
    Condition, Kind, NeuronMap, Outcome, Phase, Setting, Which, fingerprint, held_out_conditions,
    run, with_controls,
};
use super::data::{FORMATS, Prompts, TASKS, summary};
use super::{
    AnyResult, RAW, SUMMARIES, load_model, rules_sha256, same_device, same_experiment, sha256,
    with_device, write_json, write_whole,
};

/// Random sets of each kind.
const VALIDATION_DRAWS: u64 = 20;
pub const HELD_OUT_DRAWS: u64 = 100;
const REHEARSAL_DRAWS: u64 = 2;
/// Long runs use one thread per physical core, each running its own prompts.
pub const WORKERS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Real,
    Rehearsal,
}

impl Mode {
    pub fn folder(self) -> PathBuf {
        Path::new(RAW).join(match self {
            Self::Real => "held-out",
            Self::Rehearsal => "rehearsal",
        })
    }

    /// Shows that the run has started. For the real run it is in a folder that git
    /// tracks, so that clearing the raw results does not allow a new start.
    pub fn started_file(self) -> PathBuf {
        match self {
            Self::Real => Path::new(SUMMARIES).join("held-out-started.json"),
            Self::Rehearsal => self.folder().join("started.json"),
        }
    }

    pub fn draws(self) -> u64 {
        match self {
            Self::Real => HELD_OUT_DRAWS,
            Self::Rehearsal => REHEARSAL_DRAWS,
        }
    }
}

pub fn validation_file() -> PathBuf {
    Path::new(RAW).join("validation.jsonl")
}

fn map_file() -> PathBuf {
    Path::new(RAW).join("map.safetensors")
}

/// candle reads the number of threads for each matrix product from the environment.
pub fn need_threads(count: usize) -> AnyResult<()> {
    if std::env::var("RAYON_NUM_THREADS").ok() == Some(count.to_string()) {
        return Ok(());
    }
    Err(format!("set RAYON_NUM_THREADS={count} for this step").into())
}

fn accuracy(marks: &[bool]) -> f64 {
    marks.iter().filter(|&&c| c).count() as f64 / marks.len() as f64
}

/// A map that is never used, for conditions without ablation.
fn no_map() -> NeuronMap {
    NeuronMap {
        mean: vec![],
        write_size: vec![],
        contrast: vec![],
        damage: vec![],
        neurons_per_layer: 1,
        extra: None,
    }
}

pub fn baseline(device: DeviceKind) -> AnyResult<()> {
    need_threads(1)?;
    let model = load_model(device)?;
    same_experiment(&model)?;
    let prompts = Prompts::load(&model, "validation", true)?;
    let outcome = run(
        &model,
        &no_map(),
        &prompts,
        None,
        Phase::Validation,
        WORKERS,
    )?;
    let mut rows = serde_json::Map::new();
    for name in TASKS.iter().chain(&FORMATS) {
        let marks = &outcome.tasks[*name];
        let accuracy = accuracy(&marks.correct);
        println!(
            "{name:14} {:5.1}% of {}  {}",
            100.0 * accuracy,
            marks.correct.len(),
            if accuracy >= 0.7 {
                "usable"
            } else {
                "BELOW 70%"
            }
        );
        rows.insert(
            (*name).to_owned(),
            json!({"accuracy": accuracy, "questions": marks.correct.len(), "usable": accuracy >= 0.7}),
        );
    }
    let loss = phineas_core::statistics::mean(&outcome.text_loss);
    println!("text loss      {loss:.3} nats per token");
    write_json(
        &Path::new(SUMMARIES).join("baseline.json"),
        &with_device(
            json!({"split": "validation", "minimum_accuracy": 0.7, "tasks": rows, "text_loss": loss}),
            &model,
        ),
    )
}

pub fn map(device: DeviceKind) -> AnyResult<()> {
    need_threads(WORKERS)?;
    let model = load_model(device)?;
    same_experiment(&model)?;
    let prompts = Prompts::load(&model, "find", false)?;
    let mut types: Vec<Vec<Pack>> = prompts.tasks.iter().map(|t| t.packs.clone()).collect();
    let texts = prompts.texts.iter().map(|ids| Pack::text(ids));
    types.push(texts.collect::<phineas_core::Result<_>>()?);

    let start = Instant::now();
    let mut done = 0;
    let total: usize = types.iter().map(Vec::len).sum();
    let means = ActivationMeans::measure(&model, &types, |_| {
        done += 1;
        progress("means", 0, done, total, start);
    })?;
    let start = Instant::now();
    let mut done = 0;
    let total: usize = prompts.tasks.iter().map(|t| t.packs.len()).sum();
    let activity = prompts
        .tasks
        .iter()
        .map(|task| {
            let measured = TaskActivity::measure(&model, &task.packs, &means.mean, |_| {
                done += 1;
                progress("scores", 0, done, total, start);
            });
            Ok(measured?)
        })
        .collect::<AnyResult<Vec<_>>>()?;
    let [sums, copying, language] = &activity[..] else {
        return Err("three tasks are needed".into());
    };
    let controls = [copying, language];
    let lengths = model.output_lengths()?;
    let sizes = means.mean_abs.iter().zip(&lengths);
    let map = NeuronMap {
        write_size: sizes.map(|(size, length)| size * length).collect(),
        contrast: activation_contrast(sums, &controls),
        damage: selective_damage(sums, &controls),
        mean: means.mean,
        neurons_per_layer: model.config().neurons_per_layer,
        extra: None,
    };

    let shape = (model.config().layers, map.neurons_per_layer);
    let narrow = |values: &[f32]| Tensor::from_slice(values, shape, &Device::Cpu);
    let wide = |values: &[f64]| Tensor::from_slice(values, shape, &Device::Cpu);
    let arrays = HashMap::from([
        ("mean", narrow(&map.mean)?),
        ("write_size", narrow(&map.write_size)?),
        ("activation_contrast", wide(&map.contrast)?),
        ("predicted_damage", wide(&map.damage)?),
    ]);
    candle_core::safetensors::save(&arrays, map_file())?;

    let sets = Setting::all()
        .map(|setting| {
            let set = map.chosen(setting)?;
            let per_layer: Vec<usize> = set.layers().iter().map(Vec::len).collect();
            Ok(json!({
                "setting": setting,
                "neurons_sha256": fingerprint(&set),
                "per_layer": per_layer,
            }))
        })
        .collect::<AnyResult<Vec<_>>>()?;
    write_json(
        &Path::new(SUMMARIES).join("map.json"),
        &with_device(
            json!({
                "split": "find",
                "rules_sha256": rules_sha256()?,
                "arrays_sha256": sha256(&std::fs::read(map_file())?),
                "prompt_files": summary()?["files"],
                "sets": sets,
            }),
            &model,
        ),
    )
}

/// The saved scores, if they are the recorded ones.
pub fn load_map(model: &Model) -> AnyResult<NeuronMap> {
    let recorded: Value =
        serde_json::from_slice(&std::fs::read(Path::new(SUMMARIES).join("map.json"))?)?;
    let bytes = std::fs::read(map_file())?;
    if recorded["arrays_sha256"] != sha256(&bytes) {
        return Err("map.safetensors is not the one described in map.json".into());
    }
    let arrays = candle_core::safetensors::load_buffer(&bytes, &Device::Cpu)?;
    let array = |name: &str| -> AnyResult<Tensor> {
        Ok(arrays
            .get(name)
            .ok_or("an array is missing")?
            .flatten_all()?)
    };
    Ok(NeuronMap {
        mean: array("mean")?.to_vec1()?,
        write_size: array("write_size")?.to_vec1()?,
        contrast: array("activation_contrast")?.to_vec1()?,
        damage: array("predicted_damage")?.to_vec1()?,
        neurons_per_layer: model.config().neurons_per_layer,
        extra: None,
    })
}

pub fn map_sha256() -> AnyResult<String> {
    Ok(sha256(&std::fs::read(map_file())?))
}

/// `before` of the `done` items were finished before `start`.
fn progress(what: &str, before: usize, done: usize, total: usize, start: Instant) {
    let elapsed = start.elapsed().as_secs_f64();
    let left = elapsed / (done - before) as f64 * (total - done) as f64;
    eprintln!("{what}: {done} of {total}, {} left", duration(left));
}

fn duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    if minutes < 1 {
        format!("{seconds:.0} s")
    } else {
        format!("{} h {:02} min", minutes / 60, minutes % 60)
    }
}

/// Everything the long runs need, and a header that records how they were made.
pub struct Session {
    pub model: Model,
    pub map: NeuronMap,
}

impl Session {
    pub fn open(device: DeviceKind) -> AnyResult<Self> {
        need_threads(1)?;
        let model = load_model(device)?;
        same_experiment(&model)?;
        let map = load_map(&model)?;
        Ok(Self { model, map })
    }

    fn header(&self, split: &str, formats: bool) -> AnyResult<Value> {
        let prompts = summary()?;
        let files = prompts["files"].as_object().ok_or("no prompt files")?;
        let files: serde_json::Map<String, Value> = files
            .iter()
            .filter(|(name, _)| name.starts_with(&format!("{split}/")))
            .map(|(name, info)| (name.clone(), info["sha256"].clone()))
            .collect();
        let header = json!({
            "split": split,
            "formats": formats,
            "model": HubModel::qwen2_5_0_5b().id(),
            "revision": HubModel::qwen2_5_0_5b().revision(),
            "weights_sha256": self.model.weights_sha256(),
            "rules_sha256": rules_sha256()?,
            "map_sha256": map_sha256()?,
            "prompt_files_sha256": files,
            "program_sha256": sha256(&std::fs::read(std::env::current_exe()?)?),
            "phineas_core_version": env!("CARGO_PKG_VERSION"),
        });
        Ok(with_device(header, &self.model))
    }
}

pub fn estimate(device: DeviceKind) -> AnyResult<()> {
    let session = Session::open(device)?;
    let prompts = Prompts::load(&session.model, "find", false)?;
    let setting = Setting::all().last().ok_or("no settings")?;
    let mut seconds = 0.0;
    // The first run is slower, because memory is still being set up.
    for (i, which) in [Which::Chosen, Which::LayerMatched(0), Which::SizeMatched(0)]
        .into_iter()
        .enumerate()
    {
        let condition = Some((setting, Kind::Mean, which));
        let (model, map) = (&session.model, &session.map);
        let outcome = run(model, map, &prompts, condition, Phase::Validation, WORKERS)?;
        println!("condition {i}: {:.1} s", outcome.seconds);
        if i > 0 {
            seconds += outcome.seconds / 2.0;
        }
    }
    let rate = prompts.tokens() as f64 / seconds;
    println!("{rate:.0} tokens per second with {WORKERS} threads");
    // The held-out files are not opened. Their size follows from the number of prompts.
    let validation = Prompts::load(&session.model, "validation", true)?;
    let files = &summary()?["files"];
    let tokens = |split: &str, formats: bool| -> AnyResult<f64> {
        let prompts = |split: &str, name: &str| {
            let count = files[format!("{split}/{name}.jsonl")]["prompts"].as_f64();
            count.ok_or("a prompt file is not recorded")
        };
        let mut total = 0.0;
        for task in &validation.tasks {
            if formats || TASKS.contains(&task.name) {
                let packs = task.packs.iter().map(|p| p.input().ids().len());
                let scale = prompts(split, task.name)? / prompts("validation", task.name)?;
                total += packs.sum::<usize>() as f64 * scale;
            }
        }
        let texts = validation.texts.iter().map(Vec::len).sum::<usize>() as f64;
        Ok(total + texts * prompts(split, "text")? / prompts("validation", "text")?)
    };
    let count = |draws: u64| (1 + 2 * draws) as f64;
    let validation = 1.0 + 8.0 * count(VALIDATION_DRAWS);
    let held_out = held_out_conditions(setting, HELD_OUT_DRAWS).len() as f64;
    for (name, split, formats, conditions) in [
        ("validation", "validation", false, validation),
        (
            "zero ablation of the chosen setting",
            "validation",
            false,
            count(VALIDATION_DRAWS),
        ),
        ("held-out", "held-out", false, held_out),
        ("held-out with other formats", "held-out", true, held_out),
    ] {
        let tokens = tokens(split, formats)?;
        println!(
            "{name:36} {conditions:3} conditions x {tokens:5.0} tokens: about {}",
            duration(conditions * tokens / rate)
        );
    }
    Ok(())
}

/// Every task that is about to run must have reached 70% without ablation.
fn check_baseline(formats: bool) -> AnyResult<()> {
    let path = Path::new(SUMMARIES).join("baseline.json");
    let baseline: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    for name in TASKS.iter().chain(FORMATS.iter().filter(|_| formats)) {
        if baseline["tasks"][*name]["usable"] != true {
            return Err(format!("{name} did not reach 70% on the validation set").into());
        }
    }
    Ok(())
}

/// Run conditions and append each result to `file` as soon as it is known. `before`
/// others were done earlier, which only matters for the progress that is shown.
fn run_all(
    session: &Session,
    prompts: &Prompts,
    conditions: &[Condition],
    before: usize,
    phase: Phase,
    mut file: File,
    what: &str,
) -> AnyResult<()> {
    let (start, total) = (Instant::now(), before + conditions.len());
    for (i, &condition) in conditions.iter().enumerate() {
        let (model, map) = (&session.model, &session.map);
        let outcome = run(model, map, prompts, condition, phase, WORKERS)?;
        append(&mut file, &outcome)?;
        progress(what, before, before + i + 1, total, start);
    }
    Ok(())
}

/// Add one line, and make sure that it is on the disk.
fn append(file: &mut File, value: &impl serde::Serialize) -> AnyResult<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    file.write_all(&line)?;
    file.sync_data()?;
    Ok(())
}

/// The header and results in a raw file, and the length of its complete lines. A last
/// line without a line break was cut off, so it is not counted.
pub fn read_results(path: &Path) -> AnyResult<(Value, Vec<Outcome>, usize)> {
    let bytes = std::fs::read(path)?;
    let complete = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut lines = bytes[..complete]
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty());
    let header = serde_json::from_slice(lines.next().ok_or("the file has no header")?)?;
    let outcomes = lines
        .map(|line| Ok(serde_json::from_slice(line)?))
        .collect::<AnyResult<_>>()?;
    Ok((header, outcomes, complete))
}

pub fn validate(device: DeviceKind) -> AnyResult<()> {
    let session = Session::open(device)?;
    let prompts = Prompts::load(&session.model, "validation", false)?;
    let header = session.header("validation", false)?;
    let path = validation_file();
    let mut conditions: Vec<Condition> = vec![None];
    for setting in Setting::all() {
        conditions.extend(with_controls(setting, Kind::Mean, VALIDATION_DRAWS));
    }
    // Zero ablation is only run for the setting that `choose` picked.
    if let Some(setting) = super::report::chosen_setting()? {
        conditions.extend(with_controls(setting, Kind::Zero, VALIDATION_DRAWS));
    }

    let file = if path.exists() {
        let (old, outcomes, complete) = read_results(&path)?;
        same_device("the saved validation results", &old, &header)?;
        // One set of results must come from one program with one set of inputs.
        if old != header {
            return Err(
                "the saved validation results were made with another build of this \
                        program or with other inputs"
                    .into(),
            );
        }
        conditions.retain(|c| !outcomes.iter().any(|o| o.condition == *c));
        println!("resuming: {} conditions are done", outcomes.len());
        let file = File::options().append(true).open(&path)?;
        file.set_len(complete as u64)?;
        file
    } else {
        let mut file = File::create_new(&path)?;
        append(&mut file, &header)?;
        file
    };
    println!("{} conditions to run", conditions.len());
    let phase = Phase::Validation;
    run_all(
        &session,
        &prompts,
        &conditions,
        0,
        phase,
        file,
        "validation",
    )
}

/// The files of a run that is done once.
struct Once {
    results: PathBuf,
    started: PathBuf,
    complete: PathBuf,
}

impl Once {
    fn new(mode: Mode) -> Self {
        let folder = mode.folder();
        Self {
            results: folder.join("results.jsonl"),
            started: mode.started_file(),
            complete: folder.join("complete.json"),
        }
    }

    /// Open the results to add to them, and count the conditions that are done.
    ///
    /// The first time, this records that the run has started. After a crash or a power
    /// cut the run goes on after the last saved condition. It never starts over: that is
    /// refused if results are missing, or come from other code, inputs or conditions.
    fn open(&self, start: &Value, conditions: &[Condition]) -> AnyResult<(File, usize)> {
        if self.complete.exists() {
            return Err("this run is finished, and it must not run again".into());
        }
        if !self.started.exists() {
            // No condition runs before `started` exists, so there can be no results yet.
            let bytes = std::fs::read(&self.results).unwrap_or_default();
            if bytes.iter().filter(|&&b| b == b'\n').count() > 1 {
                return Err("there are results, but no record that the run started".into());
            }
            let mut header = serde_json::to_vec(&start["header"])?;
            header.push(b'\n');
            write_whole(&self.results, &header)?;
            write_json(&self.started, start)?;
        }
        if !self.results.exists() {
            return Err(
                "the run was started, but its results are gone. It must not start over".into(),
            );
        }
        let started: Value = serde_json::from_slice(&std::fs::read(&self.started)?)?;
        let (header, outcomes, length) = read_results(&self.results)?;
        same_device("the saved results", &header, &start["header"])?;
        let same = ["header", "setting"]
            .iter()
            .all(|&k| started[k] == start[k]);
        if !same || header != start["header"] {
            return Err(
                "the saved results were made with another build of this program or \
                        with other inputs"
                    .into(),
            );
        }
        let done = outcomes.len();
        let in_order = outcomes
            .iter()
            .zip(conditions)
            .all(|(o, c)| o.condition == *c);
        if done > conditions.len() || !in_order {
            return Err("the saved results are not the first conditions of this run".into());
        }
        let file = File::options().append(true).open(&self.results)?;
        file.set_len(length as u64)?;
        file.sync_all()?;
        Ok((file, done))
    }
}

/// The commit that is checked out, to record with the results.
fn commit() -> Option<String> {
    let git = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output();
    let output = git.ok().filter(|o| o.status.success())?;
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

/// The rehearsal must be finished, with this program and the same secondary checks.
fn check_rehearsal(header: &Value) -> AnyResult<()> {
    let files = Once::new(Mode::Rehearsal);
    if !files.complete.exists() {
        return Err("finish a rehearsal first".into());
    }
    let (rehearsed, _, _) = read_results(&files.results)?;
    same_device("the rehearsal", &rehearsed, header)?;
    for name in ["program_sha256", "secondary_sha256", "formats"] {
        if rehearsed[name] != header[name] {
            return Err(format!("`{name}` is not the same as in the rehearsal").into());
        }
    }
    Ok(())
}

pub fn held_out(mode: Mode, formats: bool, device: DeviceKind) -> AnyResult<()> {
    let setting = super::report::chosen_setting()?;
    let setting = setting.ok_or("no setting was chosen on the validation set")?;
    check_baseline(formats)?;
    let mut session = Session::open(device)?;
    super::secondary::load(&mut session.map, setting, &session.model)?;
    // Everything that can be checked without a held-out prompt comes first.
    let (split, phase) = match mode {
        Mode::Real => ("held-out", Phase::HeldOut),
        Mode::Rehearsal => ("validation", Phase::Validation),
    };
    let mut header = session.header(split, formats)?;
    header["secondary_sha256"] = sha256(&std::fs::read(super::secondary::summary_file())?).into();
    // The neurons and the rules must be the ones that were validated.
    let validated = super::report::validation_header()?;
    same_device("the validation run", &validated, &header)?;
    for name in ["rules_sha256", "map_sha256", "weights_sha256"] {
        if header[name] != validated[name] {
            return Err(format!("`{name}` is not the same as in the validation run").into());
        }
    }
    if mode == Mode::Real {
        check_rehearsal(&header)?;
    }
    let conditions = held_out_conditions(setting, mode.draws());

    let folder = mode.folder();
    std::fs::create_dir_all(&folder)?;
    // Held until the program ends, however it ends.
    let lock = File::create(folder.join("lock"))?;
    lock.try_lock().map_err(|_| "this run is already going")?;
    // A damaged prompt file must not use up the only run, so load them first.
    let prompts = Prompts::load(&session.model, split, formats)?;
    let files = Once::new(mode);
    let start = json!({"header": header, "setting": setting, "commit": commit()});
    let (file, done) = files.open(&start, &conditions)?;
    println!(
        "{done} of {} conditions were already saved",
        conditions.len()
    );
    let left = &conditions[done..];
    run_all(&session, &prompts, left, done, phase, file, split)?;
    write_json(
        &files.complete,
        &json!({
            "conditions": conditions.len(),
            "results_sha256": sha256(&std::fs::read(&files.results)?),
        }),
    )?;
    println!("All raw results are saved. No score has been worked out yet; `score` does that.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn files(folder: &Path) -> Once {
        Once {
            results: folder.join("results.jsonl"),
            started: folder.join("started.json"),
            complete: folder.join("complete.json"),
        }
    }

    fn start(program: &str) -> Value {
        json!({"header": {"program_sha256": program}, "setting": 1, "commit": "a"})
    }

    fn conditions() -> Vec<Condition> {
        held_out_conditions(Setting::all().nth(4).unwrap(), 2)
    }

    fn outcome(condition: Condition) -> Outcome {
        Outcome {
            condition,
            neurons_sha256: None,
            outliers: vec![],
            write_size_ratio: None,
            neurons: None,
            strength_ratio: None,
            seconds: 0.1,
            tasks: BTreeMap::new(),
            text_loss: vec![0.1, 1.0 / 3.0],
        }
    }

    /// Stopped after every condition and in the middle of every line, a run goes on
    /// where it was and ends with the same results.
    #[test]
    fn a_run_goes_on_after_the_last_saved_condition() {
        let folder = tempfile::tempdir().unwrap();
        let (files, conditions) = (files(folder.path()), conditions());
        let mut runs = 0;
        loop {
            let (mut file, done) = files.open(&start("p"), &conditions).unwrap();
            assert_eq!(done, runs);
            let Some(&next) = conditions.get(done) else {
                break;
            };
            append(&mut file, &outcome(next)).unwrap();
            runs += 1;
            // The power fails while the next line is being written.
            if let Some(&cut) = conditions.get(runs) {
                let line = serde_json::to_vec(&outcome(cut)).unwrap();
                file.write_all(&line[..line.len() * runs / conditions.len()])
                    .unwrap();
            }
        }
        let (_, outcomes, length) = read_results(&files.results).unwrap();
        let wanted: Vec<Outcome> = conditions.iter().map(|&c| outcome(c)).collect();
        assert_eq!(outcomes, wanted);
        assert_eq!(length, std::fs::read(&files.results).unwrap().len());
    }

    #[test]
    fn a_run_never_starts_over() {
        let refused = |change: &dyn Fn(&Once), start: &Value, reason: &str| {
            let folder = tempfile::tempdir().unwrap();
            let (files, conditions) = (files(folder.path()), conditions());
            let (mut file, _) = files.open(&super::tests::start("p"), &conditions).unwrap();
            append(&mut file, &outcome(conditions[0])).unwrap();
            change(&files);
            let before = std::fs::read(&files.results).ok();
            let error = files.open(start, &conditions).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
            assert_eq!(
                before,
                std::fs::read(&files.results).ok(),
                "results changed"
            );
        };
        let same = start("p");
        let finish = |f: &Once| std::fs::write(&f.complete, "{}").unwrap();
        refused(&finish, &same, "finished");
        let lose = |f: &Once| std::fs::remove_file(&f.results).unwrap();
        refused(&lose, &same, "must not start over");
        let forget = |f: &Once| std::fs::remove_file(&f.started).unwrap();
        refused(&forget, &same, "no record");
        refused(&|_| (), &start("another"), "another build");
        let mut on_gpu = start("p");
        on_gpu["header"]["device"] = "cuda".into();
        on_gpu["header"]["gpu"] = json!({"name": "A", "driver": "1"});
        refused(
            &|_| (),
            &on_gpu,
            "came from cpu, and this run is on cuda (A, driver 1)",
        );
        let mix = |f: &Once| {
            let mut file = File::options().append(true).open(&f.results).unwrap();
            append(&mut file, &outcome(conditions()[2])).unwrap();
        };
        refused(&mix, &same, "not the first conditions");
    }

    /// `secondary::load` and the resumed run both rely on this.
    #[test]
    fn saved_numbers_read_back_exactly() {
        let mut wrong = 0;
        for i in 1..=100_000_u32 {
            let number = -(f64::from(i) * 0.618_033_988_749_894_9).ln_1p() / 3.0;
            let text = serde_json::to_vec(&number).unwrap();
            let read: f64 = serde_json::from_slice(&text).unwrap();
            wrong += u32::from(read.to_bits() != number.to_bits());
        }
        assert_eq!(wrong, 0, "of 100000 numbers changed");
    }

    /// The power fails between writing the header and recording the start.
    #[test]
    fn a_run_that_stopped_before_its_first_condition_can_start() {
        let folder = tempfile::tempdir().unwrap();
        let files = files(folder.path());
        std::fs::write(&files.results, "{\"program_sha256\":\"p\"}\n").unwrap();
        let (_, done) = files.open(&start("p"), &conditions()).unwrap();
        assert_eq!(done, 0);
        // It started once. A later start keeps the first record.
        let mut later = start("p");
        later["commit"] = "b".into();
        files.open(&later, &conditions()).unwrap();
        let started = std::fs::read(&files.started).unwrap();
        let started: Value = serde_json::from_slice(&started).unwrap();
        assert_eq!(started["commit"], "a");
    }
}
