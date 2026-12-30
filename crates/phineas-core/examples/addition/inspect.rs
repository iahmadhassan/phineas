//! What the model says instead of the right answer. Exploratory: it is not one of the
//! measures in `docs/METHODS.md` and decides nothing.

use std::collections::BTreeMap;
use std::path::Path;

use phineas_core::ablation::Ablation;
use phineas_core::model::{DeviceKind, Input, Model};
use phineas_core::questions::Question;
use serde_json::json;

use super::conditions::{Phase, Which, in_parallel};
use super::data::questions;
use super::runs::{Session, WORKERS};
use super::{AnyResult, SUMMARIES, with_device, write_json};

/// Enough for a two-digit answer and to see where the model stops.
const STEPS: usize = 4;

/// The most likely continuation, one token at a time, up to the first token that does
/// not start with a letter or digit.
fn say(model: &Model, prompt: &str, ablation: Option<&Ablation>) -> phineas_core::Result<String> {
    let mut ids = model.tokenize(prompt)?;
    let mut said = String::new();
    for _ in 0..STEPS {
        let hidden = model.run_input(&Input::single(&ids), ablation, |_| Ok(()))?;
        let logits = model.logits(&hidden, &[ids.len() - 1])?;
        let best = (0..logits.len()).max_by(|&a, &b| logits[a].total_cmp(&logits[b]));
        let id = best.unwrap_or(0) as u32;
        let text = model.token_text(id)?;
        if !text.starts_with(char::is_alphanumeric) {
            if said.is_empty() {
                said = format!("{text:?}");
            }
            break;
        }
        said += &text;
        ids.push(id);
    }
    Ok(said)
}

/// Sort an answer to `a + b` or `a | b` into the first kind that fits.
fn kind(said: &str, a: i64, b: i64) -> &'static str {
    let Ok(n) = said.parse::<i64>() else {
        return "not a number";
    };
    match n {
        _ if n == a + b => "the sum",
        _ if n == a => "the first number",
        _ if n == b => "the second number",
        _ if n == (a - b).abs() => "the difference",
        _ if (n - a - b).abs() % 10 == 0 => "the sum with a wrong tens digit",
        _ if n / 10 == (a + b) / 10 => "the sum with a wrong last digit",
        _ => "another number",
    }
}

fn numbers(question: &Question) -> AnyResult<(i64, i64)> {
    let (a, b) = question.group.split_once('-').ok_or("not a number pair")?;
    Ok((a.parse()?, b.parse()?))
}

pub fn inspect(device: DeviceKind) -> AnyResult<()> {
    let setting = super::report::chosen_setting()?.ok_or("no setting was chosen")?;
    let session = Session::open(device)?;
    let set = session.map.set(setting, Which::Chosen, Phase::Validation)?;
    let mean = Ablation::mean(&set, &session.map.mean)?;
    let zero = Ablation::zero(&set);
    let mut out = serde_json::Map::new();
    for task in ["sums", "copying"] {
        let questions = questions("validation", task)?;
        for (name, ablation) in [
            ("no ablation", None),
            ("mean ablation", Some(&mean)),
            ("zero ablation", Some(&zero)),
        ] {
            let said = in_parallel(&questions, WORKERS, |q| {
                say(
                    &session.model,
                    &format!("{}{}", q.examples, q.question),
                    ablation,
                )
            })?;
            let mut counts = BTreeMap::new();
            for (question, said) in questions.iter().zip(&said) {
                let (a, b) = numbers(question)?;
                *counts.entry(kind(said, a, b)).or_insert(0) += 1;
            }
            println!("{task}, {name}: {counts:?}");
            let pairs = questions.iter().zip(&said);
            let first: Vec<String> = pairs.map(|(q, s)| format!("{}{s}", q.question)).collect();
            println!("  {}", first[..8].join("   "));
            let key = format!("{task}, {name}");
            out.insert(key, json!({"counts": counts, "answers": first}));
        }
    }
    write_json(
        &Path::new(SUMMARIES).join("inspect.json"),
        &with_device(
            json!({
                "note": "Exploratory. Not one of the measures in docs/METHODS.md.",
                "split": "validation",
                "setting": setting,
                "answers": out,
            }),
            &session.model,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::kind;

    #[test]
    fn answers_are_sorted_by_the_first_kind_that_fits() {
        for (said, want) in [
            ("42", "the sum"),
            ("17", "the first number"),
            ("25", "the second number"),
            ("8", "the difference"),
            ("52", "the sum with a wrong tens digit"),
            ("2", "the sum with a wrong tens digit"),
            ("41", "the sum with a wrong last digit"),
            ("99", "another number"),
            ("\"\\n\"", "not a number"),
        ] {
            assert_eq!(kind(said, 17, 25), want, "{said}");
        }
    }
}
