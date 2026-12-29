//! Checks ablation and packing on the tiny random model.

#![allow(
    clippy::unwrap_used,
    reason = "a test should stop at the first surprise"
)]

use std::path::Path;

use phineas_core::Error;
use phineas_core::ablation::{Ablation, NeuronSet};
use phineas_core::model::{Input, Model, ModelFiles};
use phineas_core::questions::{ActivationMeans, Pack, QuestionFile, mark, pack, text_loss};
use phineas_core::recording::record;
use phineas_core::scoring::{TaskActivity, answer_strength};

const LAYERS: usize = 3;
const WIDTH: usize = 40;
const VOCABULARY: usize = 321;

fn model() -> Model {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny-qwen2");
    Model::load(&ModelFiles::from_dir(&dir).unwrap()).unwrap()
}

fn largest_difference(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    let each = a.iter().zip(b).map(|(x, y)| (x - y).abs());
    each.fold(0.0, f32::max)
}

/// Every neuron value, layer by layer, and every logit.
fn run(model: &Model, input: &Input, ablation: Option<&Ablation>) -> (Vec<Vec<f32>>, Vec<f32>) {
    let mut neurons = Vec::new();
    let hidden = model
        .run_input(input, ablation, |layer| {
            neurons.push(layer.values.to_vec());
            Ok(())
        })
        .unwrap();
    let rows: Vec<usize> = (0..input.ids().len()).collect();
    (neurons, model.logits(&hidden, &rows).unwrap())
}

fn means() -> Vec<f32> {
    (0..LAYERS * WIDTH).map(|i| (i as f32).sin()).collect()
}

fn some_neurons() -> NeuronSet {
    NeuronSet::new(LAYERS, WIDTH, [0, 7, 39, 45, 81, 119]).unwrap()
}

fn ablations() -> [Ablation; 2] {
    let set = some_neurons();
    [
        Ablation::zero(&set),
        Ablation::mean(&set, &means()).unwrap(),
    ]
}

const SHARED: [u32; 4] = [5, 9, 200, 31];

fn endings() -> Vec<Vec<u32>> {
    vec![vec![7, 40, 12], vec![100], vec![3, 3, 250, 18, 90]]
}

#[test]
fn packed_prompts_give_the_same_result_as_separate_ones() {
    let model = model();
    let packed = Input::packed(&SHARED, &endings());
    let [zero, mean] = ablations();
    for ablation in [None, Some(&zero), Some(&mean)] {
        let (neurons, logits) = run(&model, &packed, ablation);
        for (ending, rows) in endings().iter().zip(packed.endings()) {
            let alone = Input::single(&[&SHARED[..], ending].concat());
            let (own_neurons, own_logits) = run(&model, &alone, ablation);
            // Its own rows, and the shared start.
            for (at, own_at, count) in [(rows.start, 4, ending.len()), (0, 0, 4)] {
                let part = |v: &[f32], start: usize, width: usize| {
                    v[start * width..(start + count) * width].to_vec()
                };
                let difference = largest_difference(
                    &part(&logits, at, VOCABULARY),
                    &part(&own_logits, own_at, VOCABULARY),
                );
                assert!(difference < 1e-4, "logits differ by {difference}");
                for (ours, own) in neurons.iter().zip(&own_neurons) {
                    let difference =
                        largest_difference(&part(ours, at, WIDTH), &part(own, own_at, WIDTH));
                    assert!(difference < 1e-4, "neurons differ by {difference}");
                }
            }
        }
    }
}

/// Changing one ending must not change a single bit of another.
#[test]
fn packed_prompts_do_not_see_each_other() {
    let model = model();
    let mut changed = endings();
    changed[0] = vec![250, 1, 77];
    let first = run(&model, &Input::packed(&SHARED, &endings()), None).1;
    let second = run(&model, &Input::packed(&SHARED, &changed), None).1;
    let rows = |from: usize, to: usize| from * VOCABULARY..to * VOCABULARY;
    assert_eq!(first[rows(0, 4)], second[rows(0, 4)]);
    assert_ne!(first[rows(4, 7)], second[rows(4, 7)]);
    assert_eq!(first[rows(7, 13)], second[rows(7, 13)]);
}

#[test]
fn ablation_leaves_position_0_and_earlier_layers_alone() {
    let model = model();
    let input = Input::single(&[5, 9, 200, 31]);
    // Only the last layer, so the neurons themselves are unchanged everywhere.
    let last = NeuronSet::new(LAYERS, WIDTH, [80, 90, 100]).unwrap();
    let (neurons, logits) = run(&model, &input, None);
    let (same, changed) = run(&model, &input, Some(&Ablation::zero(&last)));
    assert_eq!(neurons, same);
    assert_eq!(logits[..VOCABULARY], changed[..VOCABULARY]);
    for row in 1..4 {
        let rows = row * VOCABULARY..(row + 1) * VOCABULARY;
        assert!(largest_difference(&logits[rows.clone()], &changed[rows]) > 1e-3);
    }
    // A prompt with one token has nothing to ablate.
    let single = Input::single(&[5]);
    let [zero, _] = ablations();
    assert_eq!(
        run(&model, &single, None),
        run(&model, &single, Some(&zero))
    );
}

/// The worked examples are part of every prompt, so they are ablated as well, all
/// but position 0.
#[test]
fn the_shared_start_is_ablated_too() {
    let model = model();
    let first_layer = NeuronSet::new(LAYERS, WIDTH, 0..WIDTH).unwrap();
    let ablation = Ablation::zero(&first_layer);
    let input = Input::packed(&SHARED, &endings());
    let (plain, _) = run(&model, &input, None);
    let (ablated, _) = run(&model, &input, Some(&ablation));
    // Layer 1 sees the change in layer 0, in the shared rows 1 to 3 as well.
    assert_eq!(plain[1][..WIDTH], ablated[1][..WIDTH]);
    for row in 1..4 {
        let row = row * WIDTH..(row + 1) * WIDTH;
        assert!(largest_difference(&plain[1][row.clone()], &ablated[1][row]) > 1e-3);
    }
}

/// Mean ablation with the value a neuron already has changes nothing.
#[test]
fn replacing_a_neuron_with_its_own_value_changes_nothing() {
    let model = model();
    // Two tokens, so that only one position is ablated.
    let input = Input::single(&[5, 9]);
    let (neurons, logits) = run(&model, &input, None);
    let own: Vec<f32> = neurons.iter().flat_map(|l| l[WIDTH..].to_vec()).collect();
    let ablation = Ablation::mean(&some_neurons(), &own).unwrap();
    assert_eq!(logits, run(&model, &input, Some(&ablation)).1);
}

#[test]
fn an_ablation_for_another_model_is_refused() {
    let set = NeuronSet::new(2, WIDTH, [1]).unwrap();
    let ablation = Ablation::zero(&set);
    let result = model().run_input(&Input::single(&[1, 2]), Some(&ablation), |_| Ok(()));
    assert!(matches!(result, Err(Error::InvalidInput { .. })));
}

fn questions(dir: &Path) -> QuestionFile {
    let line = |i: usize, examples: &str, question: &str, answer: &str| {
        serde_json::json!({
            "id": format!("q{i}"), "group": "g", "examples": examples,
            "question": question, "answer": answer
        })
        .to_string()
    };
    let lines = [
        line(0, "1 + 2 = 3\n", "4 + 5 = ", "9"),
        line(1, "if n:\n", "    return", " n"),
        line(2, "1 + 2 = 3\n", "14 + 5 = ", "19"),
        line(3, "1 + 2 = 3\n", "7 + 1 = ", "8"),
    ];
    let path = dir.join("questions.jsonl");
    std::fs::write(&path, lines.join("\n")).unwrap();
    QuestionFile::read(&path).unwrap()
}

#[test]
fn packing_questions_does_not_change_their_marks() {
    let (model, dir) = (model(), tempfile::tempdir().unwrap());
    let questions = questions(dir.path()).questions;
    let [_, mean] = ablations();
    for ablation in [None, Some(&mean)] {
        let marks = |max_tokens| {
            let packs = pack(&model, &questions, max_tokens).unwrap();
            let mut all = vec![None; questions.len()];
            for pack in &packs {
                let tokens = pack.input().ids().len();
                assert!(tokens <= max_tokens || pack.members().len() == 1);
                for (member, mark) in pack
                    .members()
                    .iter()
                    .zip(mark(&model, pack, ablation).unwrap())
                {
                    assert!(all[member.index()].replace(mark).is_none());
                }
            }
            (packs.len(), all.into_iter().map(Option::unwrap))
        };
        let (separate, alone) = marks(0);
        let (packed, together) = marks(60);
        assert_eq!((separate, packed), (4, 2));
        for (a, b) in alone.zip(together) {
            assert_eq!(a.correct, b.correct);
            assert!((a.log_prob - b.log_prob).abs() < 1e-4, "{a:?} {b:?}");
        }
    }
}

/// The answer is right exactly when generating one token at a time gives it.
#[test]
fn marks_agree_with_generating_the_answer() {
    let (model, dir) = (model(), tempfile::tempdir().unwrap());
    let top = |ids: &[u32]| {
        let logits = model.run_with_logits(ids, |_| Ok(())).unwrap();
        let row = &logits[logits.len() - VOCABULARY..];
        (0..VOCABULARY)
            .max_by(|&a, &b| row[a].total_cmp(&row[b]))
            .unwrap() as u32
    };
    let mut right = 0;
    for (i, question) in ["4 + 5 = ", "7 + 1 = ", "14 + 25 = ", "    return"]
        .iter()
        .enumerate()
    {
        let examples = "1 + 2 = 3\n";
        let mut ids = model.tokenize(&format!("{examples}{question}")).unwrap();
        // What the model really says, so that right answers occur too.
        let mut said = String::new();
        for _ in 0..2 {
            let next = top(&ids);
            said += &model.token_text(next).unwrap();
            ids.push(next);
        }
        let goes_on = model.token_text(top(&ids)).unwrap();
        let goes_on = goes_on.starts_with(char::is_alphanumeric);
        for (answer, says_it) in [(said.as_str(), true), ("9", false)] {
            let line = serde_json::json!({
                "id": format!("{i}"), "group": "g", "examples": examples,
                "question": question, "answer": answer
            });
            let path = dir.path().join("q.jsonl");
            std::fs::write(&path, line.to_string()).unwrap();
            let file = QuestionFile::read(&path).unwrap();
            // A generated answer may join up with the question; skip those.
            let Ok(packs) = pack(&model, &file.questions, 0) else {
                continue;
            };
            if says_it && packs[0].targets().len() != 2 {
                continue;
            }
            let mark = mark(&model, &packs[0], None).unwrap()[0];
            if says_it {
                assert_eq!(mark.correct, !goes_on, "{question}{answer}");
                right += usize::from(mark.correct);
            } else if !said.starts_with('9') {
                assert!(!mark.correct);
            }
        }
    }
    println!("{right} generated answers were marked right");
}

#[test]
fn means_match_a_scan_of_each_prompt() {
    let (model, dir) = (model(), tempfile::tempdir().unwrap());
    let questions = questions(dir.path()).questions;
    let text = model
        .tokenize("Bridges fail for many dull reasons.")
        .unwrap();
    let types = [
        pack(&model, &questions, 60).unwrap(),
        vec![Pack::text(&text).unwrap()],
    ];
    let means = ActivationMeans::measure(&model, &types, |_| ()).unwrap();

    let recorded = |ids: &[u32]| record(&model, ids).unwrap().means.unwrap();
    let separate: Vec<_> = questions
        .iter()
        .map(|q| {
            let prompt = format!("{}{}{}", q.examples, q.question, q.answer);
            recorded(&model.tokenize(&prompt).unwrap())
        })
        .collect();
    let text = recorded(&text);
    for i in 0..LAYERS * WIDTH {
        let average = |of: &dyn Fn(&phineas_core::recording::Means) -> f32| {
            let questions = separate.iter().map(|m| of(m) / 4.0).sum::<f32>();
            (questions + of(&text)) / 2.0
        };
        assert!((means.mean[i] - average(&|m| m.mean[i])).abs() < 1e-4);
        assert!((means.mean_abs[i] - average(&|m| m.mean_abs[i])).abs() < 1e-4);
    }
    assert!(ActivationMeans::measure(&model, &[vec![]], |_| ()).is_err());
}

#[test]
fn text_loss_is_the_mean_surprise_of_later_tokens() {
    let model = model();
    let ids = model
        .tokenize("Bridges fail for many dull reasons.")
        .unwrap();
    let logits = model.run_with_logits(&ids, |_| Ok(())).unwrap();
    let mut want = 0.0;
    let (rows, _) = logits.as_chunks::<VOCABULARY>();
    for (row, &next) in rows.iter().zip(&ids[1..]) {
        let total: f64 = row.iter().map(|&v| f64::from(v).exp()).sum();
        want += total.ln() - f64::from(row[next as usize]);
    }
    let got = text_loss(&model, &ids, None).unwrap();
    assert!((got - want).abs() < 1e-4, "{got} {want}");
}

/// Strength in packed runs is the same as working it out for one question at a time.
#[test]
fn strength_matches_its_definition() {
    let (model, dir) = (model(), tempfile::tempdir().unwrap());
    let questions = questions(dir.path()).questions;
    let means = means();
    let mut wanted = vec![0f64; LAYERS * WIDTH];
    for q in &questions {
        let asked = model.tokenize(&format!("{}{}", q.examples, q.question));
        let answer = model.tokenize(&q.answer).unwrap();
        let ids = [asked.unwrap(), answer.clone()].concat();
        let (first, last) = (ids.len() - answer.len() - 1, ids.len() - 1);
        let (layers, _) = run(&model, &Input::single(&ids), None);
        for (i, wanted) in wanted.iter_mut().enumerate() {
            let value = |row: usize| f64::from(layers[i / WIDTH][row * WIDTH + i % WIDTH]);
            let distance = |row| (value(row) - f64::from(means[i])).abs();
            let mean = (first..last).map(distance).sum::<f64>() / answer.len() as f64;
            *wanted += mean / questions.len() as f64;
        }
    }
    let lengths = model.output_lengths().unwrap();
    for max_tokens in [0, 60] {
        let packs = pack(&model, &questions, max_tokens).unwrap();
        let got = answer_strength(&model, &packs, &means, |_| ()).unwrap();
        for ((got, wanted), length) in got.iter().zip(&wanted).zip(&lengths) {
            let wanted = wanted * f64::from(*length);
            // Relative, because f32 rounding grows with the value.
            assert!(
                (got - wanted).abs() < 1e-5 * (1.0 + wanted),
                "{got} {wanted}"
            );
        }
        assert!(answer_strength(&model, &packs, &means[1..], |_| ()).is_err());
    }
    assert!(answer_strength(&model, &[], &means, |_| ()).is_err());
}

/// Predicted damage of a neuron in the last layer, on a question where only one row
/// matters, is close to the damage that ablating it does.
#[test]
fn predicted_damage_is_close_to_real_damage() {
    let (model, dir) = (model(), tempfile::tempdir().unwrap());
    let questions = &questions(dir.path()).questions;
    let one_token: Vec<_> = questions.iter().filter(|q| q.id != "q2").cloned().collect();
    let packs = pack(&model, &one_token, 60).unwrap();
    // Means close to the real values, so that a first-order estimate is good.
    let base = ActivationMeans::measure(&model, std::slice::from_ref(&packs), |_| ()).unwrap();
    let activity = TaskActivity::measure(&model, &packs, &base.mean, |_| ()).unwrap();
    let total = |ablation: Option<&Ablation>| -> f64 {
        let marks = packs
            .iter()
            .flat_map(|p| mark(&model, p, ablation).unwrap());
        marks.map(|m| m.log_prob).sum::<f64>() / one_token.len() as f64
    };
    let (mut predicted, mut real) = (Vec::new(), Vec::new());
    for index in 80..120 {
        let set = NeuronSet::new(LAYERS, WIDTH, [index]).unwrap();
        let ablation = Ablation::mean(&set, &base.mean).unwrap();
        predicted.push(activity.predicted_damage()[index]);
        real.push(total(None) - total(Some(&ablation)));
    }
    let centre = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let (p, r) = (centre(&predicted), centre(&real));
    let covariance: f64 = predicted
        .iter()
        .zip(&real)
        .map(|(a, b)| (a - p) * (b - r))
        .sum();
    let size = |v: &[f64], c: f64| v.iter().map(|x| (x - c).powi(2)).sum::<f64>().sqrt();
    let correlation = covariance / (size(&predicted, p) * size(&real, r));
    assert!(correlation > 0.9, "correlation {correlation}");
}
