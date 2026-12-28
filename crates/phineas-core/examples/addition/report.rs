//! The steps that analyse saved results.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::conditions::{Condition, Kind, Outcome, Setting, Which};
use super::measures::{
    EqualStrength, PassMark, Report, against_equal_strength, compare, pass_marks, percent,
    shows_a_gap, strength_ratio,
};
use super::runs::{Mode, read_results, validation_file};
use super::{AnyResult, SUMMARIES, rules_sha256, sha256, write_json};

fn validation_summary() -> PathBuf {
    Path::new(SUMMARIES).join("validation.json")
}

/// The header of the validation run that the setting was chosen from.
pub fn validation_header() -> AnyResult<Value> {
    let summary: Value = serde_json::from_slice(&std::fs::read(validation_summary())?)?;
    Ok(summary["header"].clone())
}

/// The setting that `choose` picked, or `None` if there is none (yet).
pub fn chosen_setting() -> AnyResult<Option<Setting>> {
    let bytes = match std::fs::read(validation_summary()) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let summary: Value = serde_json::from_slice(&bytes)?;
    Ok(Option::<Setting>::deserialize(&summary["chosen"])?)
}

fn find(outcomes: &[Outcome], condition: Condition) -> AnyResult<&Outcome> {
    let mut found = outcomes.iter().filter(|o| o.condition == condition);
    match (found.next(), found.next()) {
        (Some(outcome), None) => Ok(outcome),
        (None, _) => Err(format!("{condition:?} has not been run").into()),
        _ => Err(format!("{condition:?} was run twice").into()),
    }
}

/// Compare a setting with its random sets, which must all have been run.
fn report(outcomes: &[Outcome], setting: Setting, kind: Kind, draws: u64) -> AnyResult<Report> {
    let get = |which| find(outcomes, Some((setting, kind, which)));
    let all = |which: fn(u64) -> Which| -> AnyResult<Vec<&Outcome>> {
        (0..draws).map(|draw| get(which(draw))).collect()
    };
    let (layer, size) = (all(Which::LayerMatched)?, all(Which::SizeMatched)?);
    let baseline = find(outcomes, None)?;
    compare(
        setting,
        kind,
        baseline,
        get(Which::Chosen)?,
        [&layer, &size],
    )
}

fn print_marks(marks: &[PassMark]) {
    for mark in marks {
        let met = if mark.met { "met    " } else { "NOT MET" };
        println!("  {met}  {:28} {}", mark.name, mark.detail);
    }
}

fn print_report(report: &Report) {
    for (name, task) in &report.tasks {
        let (drop, lost) = (&task.relative_drop, &task.log_prob_lost);
        println!(
            "  {name:14} accuracy {:5.1}% -> {:5.1}%  drop {}  net {}  random {:.1}% / {:.1}%  \
             log-prob lost {:.3} (random {:.3} / {:.3})",
            100.0 * task.baseline_accuracy,
            100.0 * task.accuracy,
            percent(&drop.chosen),
            percent(&task.net_drop),
            100.0 * drop.layer_matched.mean,
            100.0 * drop.size_matched.mean,
            lost.chosen.value,
            lost.layer_matched.mean,
            lost.size_matched.mean,
        );
    }
    println!(
        "  gap {}, net gap {}; write size of random sets {:?}; {} random sets hold a position-0 \
         outlier, chosen ones: {:?}",
        percent(&report.gap.chosen),
        percent(&report.net_gap),
        report.write_size_ratio,
        report.random_sets_with_outliers,
        report.chosen_outliers,
    );
}

fn print_equal_strength(equal: &EqualStrength) {
    let draws = equal.draws;
    println!(
        "  smallest, mean, largest: neurons {:.0?}, strength {:.2?}; {} sets hold an outlier",
        equal.neurons, equal.strength_ratio, equal.sets_with_outliers
    );
    for (name, task) in &equal.tasks {
        println!(
            "  {name:14} accuracy {:.1?}%; the chosen set drops more than {} of {draws}, net of \
             their mean {}; log-prob lost {:.3}",
            task.accuracy.map(|a| 100.0 * a),
            task.relative_drop.beaten,
            percent(&task.net_drop),
            task.log_prob_lost.mean,
        );
    }
    println!(
        "  the chosen set's gap is larger than {} of {draws}, net gap {}; text loss rises by \
         {:.3} on average",
        equal.gap.beaten,
        percent(&equal.net_gap),
        equal.text_loss_rise.mean,
    );
}

pub fn choose() -> AnyResult<()> {
    const DRAWS: u64 = 20;
    let path = validation_file();
    let (header, outcomes, _) = read_results(&path)?;
    if header["rules_sha256"] != rules_sha256()? {
        return Err("the rules in docs/METHODS.md changed after the validation run".into());
    }
    let (mut rows, mut best) = (Vec::new(), None::<Report>);
    for setting in Setting::all() {
        let report = report(&outcomes, setting, Kind::Mean, DRAWS)?;
        let marks = shows_a_gap(&report);
        let shows = marks.iter().all(|m| m.met);
        println!("{:?}, {} neurons", setting.method, setting.neurons);
        print_report(&report);
        print_marks(&marks);
        // Settings come in the order that breaks ties: by method, then by size.
        let better = best.as_ref().is_none_or(|best| {
            let (new, old) = (report.net_gap.value, best.net_gap.value);
            new > old || (new == old && setting.neurons < best.setting.neurons)
        });
        rows.push(json!({"shows_a_gap": shows, "checks": marks, "report": report}));
        if shows && better {
            best = Some(report);
        }
    }
    let chosen = best.map(|report| report.setting);
    match chosen {
        Some(setting) => println!("chosen: {:?}, {} neurons", setting.method, setting.neurons),
        None => println!("No setting shows a gap. The experiment stops here."),
    }
    let zero = chosen.map(|setting| report(&outcomes, setting, Kind::Zero, DRAWS));
    let zero = zero.and_then(|report| match report {
        Ok(report) => {
            println!("zero ablation of the chosen setting (decides nothing)");
            print_report(&report);
            Some(report)
        }
        Err(e) => {
            println!("zero ablation is not finished: {e}");
            None
        }
    });
    write_json(
        &validation_summary(),
        &json!({
            "header": header,
            "results_sha256": sha256(&std::fs::read(&path)?),
            "chosen": chosen,
            "settings": rows,
            "zero_ablation_of_chosen": zero,
        }),
    )
}

pub fn score(mode: Mode) -> AnyResult<()> {
    let folder = mode.folder();
    let complete: Value = serde_json::from_slice(&std::fs::read(folder.join("complete.json"))?)?;
    let path = folder.join("results.jsonl");
    if complete["results_sha256"] != sha256(&std::fs::read(&path)?) {
        return Err("the raw results changed after the run finished".into());
    }
    let (header, outcomes, _) = read_results(&path)?;
    if header["rules_sha256"] != rules_sha256()? {
        return Err("the rules in docs/METHODS.md changed after the run started".into());
    }
    let started: Value = serde_json::from_slice(&std::fs::read(mode.started_file())?)?;
    let setting = Setting::deserialize(&started["setting"])?;
    let mean = report(&outcomes, setting, Kind::Mean, mode.draws())?;
    let zero = report(&outcomes, setting, Kind::Zero, mode.draws())?;
    let get = |which| find(&outcomes, Some((setting, Kind::Mean, which)));
    let all = |which: fn(u64) -> Which| -> AnyResult<Vec<&Outcome>> {
        (0..mode.draws()).map(|draw| get(which(draw))).collect()
    };
    let (baseline, chosen) = (find(&outcomes, None)?, get(Which::Chosen)?);
    let (layer, size) = (all(Which::LayerMatched)?, all(Which::SizeMatched)?);
    let equal = all(Which::EqualStrength)?;
    let equal = against_equal_strength(setting, baseline, chosen, &equal)?;
    let other = get(Which::OtherGroup)?;
    let other_report = compare(setting, Kind::Mean, baseline, other, [&layer, &size])?;
    let strength = json!({
        "layer-matched": strength_ratio(&layer),
        "size-matched": strength_ratio(&size),
        "other-group": other.strength_ratio,
    });
    let marks = pass_marks(&mean)?;
    let passed = marks.iter().all(|m| m.met);
    println!(
        "mean ablation, {:?}, {} neurons",
        setting.method, setting.neurons
    );
    print_report(&mean);
    print_marks(&marks);
    println!("  RESULT: {}", if passed { "met" } else { "not met" });
    println!("SECONDARY, decides nothing: zero ablation");
    print_report(&zero);
    println!("SECONDARY, decides nothing: random sets of equal strength where sums are answered");
    print_equal_strength(&equal);
    println!("SECONDARY, decides nothing: the other group of neurons, as if it had been chosen");
    print_report(&other_report);
    println!("strength where sums are answered, as a share of the chosen set's: {strength}");
    let out = match mode {
        Mode::Real => Path::new(SUMMARIES).join("held-out.json"),
        Mode::Rehearsal => folder.join("score.json"),
    };
    write_json(
        &out,
        &json!({
            "header": header,
            "results_sha256": complete["results_sha256"],
            "passed": passed,
            "pass_marks": marks,
            "mean_ablation": mean,
            "secondary": {
                "zero_ablation": zero,
                "equal_strength": equal,
                "other_group": other_report,
                "strength_ratio": strength,
            },
        }),
    )
}
