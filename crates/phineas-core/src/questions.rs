//! Questions with one right answer: reading them, packing them together and marking
//! the model's answers.
//!
//! Every question comes after worked examples. Questions with the same examples can
//! be packed into one run, which is faster and gives the same answers.

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::ablation::Ablation;
use crate::model::{Input, Model, Target, hex};
use crate::{Error, Result};

/// A question with one right answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Question {
    /// A name that is unique within the file.
    pub id: String,
    /// Questions built from the same material, such as the same two numbers, have
    /// the same group, also in other files.
    pub group: String,
    /// Worked examples that come before the question.
    pub examples: String,
    /// The question.
    pub question: String,
    /// The right answer, exactly as it should follow the question.
    pub answer: String,
}

/// All questions from one file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct QuestionFile {
    /// The questions, in file order.
    pub questions: Vec<Question>,
    /// SHA-256 of the file, in hexadecimal.
    pub sha256: String,
}

impl QuestionFile {
    /// Read a file with one question in JSON on each line.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingFile`] if there is no such file, and
    /// [`Error::InvalidPrompts`], with the line number, if a line is not valid, an id
    /// is repeated, a question or answer is empty, or the file has no questions.
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
        let sha256 = hex(&Sha256::digest(&bytes));
        let invalid = |line: usize, reason: String| Error::InvalidPrompts {
            path: path.to_path_buf(),
            line,
            reason,
        };
        let mut seen = HashSet::new();
        let mut questions = Vec::new();
        let lines = bytes.split(|&b| b == b'\n').enumerate();
        for (i, line) in lines.filter(|(_, line)| !line.trim_ascii().is_empty()) {
            let question: Question =
                serde_json::from_slice(line).map_err(|e| invalid(i + 1, e.to_string()))?;
            if question.question.is_empty() || question.answer.is_empty() {
                return Err(invalid(i + 1, "`question` or `answer` is empty".to_owned()));
            }
            if !seen.insert(question.id.clone()) {
                return Err(invalid(i + 1, format!("id `{}` is repeated", question.id)));
            }
            questions.push(question);
        }
        if questions.is_empty() {
            return Err(invalid(1, "the file has no questions".to_owned()));
        }
        Ok(Self { questions, sha256 })
    }
}

/// One question in a [`Pack`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// Index in the list that was packed.
    index: usize,
    /// The rows that predict each answer token.
    answer_rows: Range<usize>,
    answer: Vec<u32>,
}

impl Member {
    /// Index of the question in the list that was packed.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The rows that predict an answer token: from the last token of the question to
    /// the last but one token of the answer.
    pub fn answer_rows(&self) -> Range<usize> {
        self.answer_rows.clone()
    }
}

/// Questions that run together because they have the same worked examples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    input: Input,
    /// Number of rows that the questions share.
    shared: usize,
    members: Vec<Member>,
}

impl Pack {
    /// The tokens to run. Each prompt includes the right answer, so one run shows
    /// what the model predicts at every step of it.
    pub fn input(&self) -> &Input {
        &self.input
    }

    /// The questions in this pack.
    pub fn members(&self) -> &[Member] {
        &self.members
    }

    /// Every answer token, with the row that predicts it.
    pub fn targets(&self) -> Vec<Target> {
        let members = self.members.iter();
        members
            .flat_map(|m| m.answer_rows().zip(&m.answer))
            .map(|(row, &token)| Target { row, token })
            .collect()
    }

    /// Average over the tokens of each prompt except position 0, for one layer.
    /// `values` holds `neurons` values for each row.
    fn prompt_means(
        &self,
        values: &[f32],
        neurons: usize,
        of: impl Fn(f32) -> f32,
    ) -> Vec<Vec<f64>> {
        let add = |sums: &mut [f64], rows: Range<usize>| {
            for row in rows {
                let row = &values[row * neurons..(row + 1) * neurons];
                for (sum, &value) in sums.iter_mut().zip(row) {
                    *sum += f64::from(of(value));
                }
            }
        };
        let mut shared = vec![0.0; neurons];
        add(&mut shared, 1..self.shared);
        let endings = self.input.endings().iter();
        endings
            .map(|rows| {
                let mut sums = shared.clone();
                add(&mut sums, rows.clone());
                let count = (self.shared - 1 + rows.len()) as f64;
                sums.iter().map(|sum| sum / count).collect()
            })
            .collect()
    }
}

/// Turn questions into runs of at most `max_tokens` tokens. Questions share a run if
/// their worked examples are the same; with `max_tokens` of 0 each gets its own.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if a question has no worked examples, or a token
/// would span two parts of a prompt.
pub fn pack(model: &Model, questions: &[Question], max_tokens: usize) -> Result<Vec<Pack>> {
    let mut groups: Vec<(&str, Vec<u32>, Vec<usize>)> = Vec::new();
    for (i, question) in questions.iter().enumerate() {
        match groups.iter_mut().find(|g| g.0 == question.examples) {
            Some((_, _, members)) => members.push(i),
            None => {
                let ids = model.tokenize(&question.examples)?;
                if ids.is_empty() {
                    return Err(Error::InvalidInput {
                        reason: format!("question `{}` has no worked examples", question.id),
                    });
                }
                groups.push((&question.examples, ids, vec![i]));
            }
        }
    }

    let mut packs = Vec::new();
    for (examples, shared, indices) in groups {
        let (mut endings, mut members) = (Vec::new(), Vec::new());
        let mut length = shared.len();
        for index in indices {
            let question = &questions[index];
            let asked = model.tokenize(&question.question)?;
            let answer = model.tokenize(&question.answer)?;
            let whole = format!("{examples}{}{}", question.question, question.answer);
            if model.tokenize(&whole)? != [&shared[..], &asked, &answer].concat() {
                return Err(Error::InvalidInput {
                    reason: format!("a token of `{}` spans two parts of the prompt", question.id),
                });
            }
            let size = asked.len() + answer.len();
            if !members.is_empty() && length + size > max_tokens {
                packs.push(Pack {
                    input: Input::packed(&shared, &std::mem::take(&mut endings)),
                    shared: shared.len(),
                    members: std::mem::take(&mut members),
                });
                length = shared.len();
            }
            let first = length + asked.len() - 1;
            length += size;
            members.push(Member {
                index,
                answer_rows: first..first + answer.len(),
                answer: answer.clone(),
            });
            endings.push([asked, answer].concat());
        }
        packs.push(Pack {
            input: Input::packed(&shared, &endings),
            shared: shared.len(),
            members,
        });
    }
    Ok(packs)
}

/// How the model did on one question.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    /// Whether the most likely token is right at every step of the answer, and the
    /// most likely token after it does not continue it with a letter or digit.
    pub correct: bool,
    /// Log-probability of the whole answer.
    pub log_prob: f64,
}

/// Run a pack and mark each question, in the order of [`Pack::members`].
///
/// # Errors
///
/// Returns any error from [`Model::run_input`], and [`Error::InvalidInput`] if a
/// logit is not a finite number.
pub fn mark(model: &Model, pack: &Pack, ablation: Option<&Ablation>) -> Result<Vec<Mark>> {
    // One more row than the answer has tokens, to see where the model would go on.
    let rows: Vec<usize> = pack
        .members
        .iter()
        .flat_map(|m| m.answer_rows.start..m.answer_rows.end + 1)
        .collect();
    let hidden = model.run_input(pack.input(), ablation, |_| Ok(()))?;
    let logits = model.logits(&hidden, &rows)?;
    let mut logits = logits.chunks_exact(model.config().vocab_size);
    pack.members
        .iter()
        .map(|member| {
            let (mut correct, mut log_prob) = (true, 0.0);
            for (&token, row) in member.answer.iter().zip(&mut logits) {
                correct &= top_token(row)? == token;
                log_prob += log_probability(row, token)?;
            }
            let next = logits.next().map(top_token).transpose()?;
            let next = next.map(|id| model.token_text(id)).transpose()?;
            let goes_on = next.is_some_and(|t| t.starts_with(char::is_alphanumeric));
            Ok(Mark {
                correct: correct && !goes_on,
                log_prob,
            })
        })
        .collect()
}

/// Total loss in nats over every token of a text except the first, which nothing
/// predicts. The number of predicted tokens is one less than the length.
///
/// # Errors
///
/// The same as [`mark`].
pub fn text_loss(model: &Model, ids: &[u32], ablation: Option<&Ablation>) -> Result<f64> {
    let rows: Vec<usize> = (0..ids.len().saturating_sub(1)).collect();
    let hidden = model.run_input(&Input::single(ids), ablation, |_| Ok(()))?;
    let logits = model.logits(&hidden, &rows)?;
    let predicted = logits
        .chunks_exact(model.config().vocab_size)
        .zip(&ids[1..]);
    predicted
        .map(|(row, &token)| Ok(-log_probability(row, token)?))
        .sum()
}

/// The token with the largest logit, or the first of them if several are equal.
fn top_token(logits: &[f32]) -> Result<u32> {
    let mut best = (0, f32::NEG_INFINITY);
    for (i, &logit) in logits.iter().enumerate() {
        if !logit.is_finite() {
            return Err(not_finite());
        }
        if logit > best.1 {
            best = (i as u32, logit);
        }
    }
    Ok(best.0)
}

fn log_probability(logits: &[f32], token: u32) -> Result<f64> {
    let largest = f64::from(logits.iter().copied().fold(f32::NEG_INFINITY, f32::max));
    let total: f64 = logits.iter().map(|&l| (f64::from(l) - largest).exp()).sum();
    let value = f64::from(logits[token as usize]) - largest - total.ln();
    if value.is_finite() {
        Ok(value)
    } else {
        Err(not_finite())
    }
}

fn not_finite() -> Error {
    Error::InvalidInput {
        reason: "the model produced a logit that is not a finite number".to_owned(),
    }
}

/// Each neuron's average over tokens, leaving out position 0. Every type of prompt
/// counts equally, and so does every prompt within a type.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ActivationMeans {
    /// Mean value of each neuron, used for mean ablation.
    pub mean: Vec<f32>,
    /// Mean absolute value of each neuron.
    pub mean_abs: Vec<f32>,
}

impl ActivationMeans {
    /// Average over types of prompts. Each inner list holds the runs of one type.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if a type has no prompts or a prompt has only
    /// one token, [`Error::NotFinite`] if an activation is infinite or undefined, and
    /// any error from [`Model::run_input`].
    pub fn measure(
        model: &Model,
        types: &[Vec<Pack>],
        mut done: impl FnMut(&Pack),
    ) -> Result<Self> {
        let width = model.config().neurons_per_layer;
        let size = model.config().layers * width;
        let (mut mean, mut mean_abs) = (vec![0f64; size], vec![0f64; size]);
        for packs in types {
            let prompts: usize = packs.iter().map(|p| p.input.endings().len()).sum();
            let too_short = |p: &Pack| {
                p.shared == 0 || p.input.endings().iter().any(|e| p.shared + e.len() < 2)
            };
            if prompts == 0 || packs.iter().any(too_short) {
                return Err(Error::InvalidInput {
                    reason: "a mean needs prompts of at least two tokens".to_owned(),
                });
            }
            let share = 1.0 / (types.len() * prompts) as f64;
            for pack in packs {
                model.run_input(&pack.input, None, |layer| {
                    if !layer.values.iter().all(|v| v.is_finite()) {
                        return Err(Error::NotFinite { layer: layer.layer });
                    }
                    let start = layer.layer * width;
                    let add = |total: &mut [f64], prompts: Vec<Vec<f64>>| {
                        for prompt in prompts {
                            for (sum, value) in total[start..].iter_mut().zip(prompt) {
                                *sum += value * share;
                            }
                        }
                    };
                    add(&mut mean, pack.prompt_means(layer.values, width, |v| v));
                    let sizes = pack.prompt_means(layer.values, width, f32::abs);
                    add(&mut mean_abs, sizes);
                    Ok(())
                })?;
                done(pack);
            }
        }
        let narrow = |values: Vec<f64>| values.into_iter().map(|v| v as f32).collect();
        Ok(Self {
            mean: narrow(mean),
            mean_abs: narrow(mean_abs),
        })
    }
}

impl Pack {
    /// A text without a question, for [`ActivationMeans::measure`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if there are fewer than two tokens.
    pub fn text(ids: &[u32]) -> Result<Self> {
        if ids.len() < 2 {
            return Err(Error::InvalidInput {
                reason: "a text needs at least two tokens".to_owned(),
            });
        }
        Ok(Self {
            input: Input::packed(&ids[..1], &[ids[1..].to_vec()]),
            shared: 1,
            members: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_probability_matches_the_definition() {
        let logits = [1.0f32, 3.0, -2.0, 3.0];
        let total: f64 = logits.iter().map(|&l| f64::from(l).exp()).sum();
        for (i, &logit) in logits.iter().enumerate() {
            let want = (f64::from(logit).exp() / total).ln();
            let got = log_probability(&logits, i as u32).unwrap();
            assert!((got - want).abs() < 1e-12);
        }
        assert_eq!(top_token(&logits).unwrap(), 1);
        assert!(top_token(&[0.0, f32::NAN]).is_err());
        assert!(log_probability(&[0.0, f32::NAN], 0).is_err());
        assert!(log_probability(&[0.0, f32::INFINITY], 0).is_err());
    }

    #[test]
    fn prompt_means_count_the_shared_start_for_every_prompt() {
        let pack = Pack {
            input: Input::packed(&[0, 0], &[vec![0, 0], vec![0]]),
            shared: 2,
            members: Vec::new(),
        };
        // One neuron. Position 0 is left out.
        let values = [100.0, 1.0, 2.0, -6.0, 5.0];
        let means = pack.prompt_means(&values, 1, |v| v);
        assert_eq!(means, [vec![-1.0], vec![3.0]]);
        let sizes = pack.prompt_means(&values, 1, f32::abs);
        assert_eq!(sizes, [vec![3.0], vec![3.0]]);
    }

    #[test]
    fn unusable_question_files_name_the_line() {
        let good = r#"{"id":"a","group":"g","examples":"e","question":"q","answer":"1"}"#;
        let read = |text: String| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("questions.jsonl");
            std::fs::write(&path, text).unwrap();
            QuestionFile::read(&path)
        };
        assert_eq!(read(format!("{good}\n\n")).unwrap().questions.len(), 1);
        for (bad, expected) in [
            (good.to_owned(), "repeated"),
            (good.replace("\"q\"", "\"\""), "is empty"),
            (good.replace("answer", "other"), "missing field `answer`"),
        ] {
            match read(format!("{good}\n\n{bad}\n")) {
                Err(Error::InvalidPrompts { line, reason, .. }) => {
                    assert_eq!(line, 3);
                    assert!(reason.contains(expected), "{reason}");
                }
                other => panic!("{bad}: {other:?}"),
            }
        }
        assert!(matches!(
            read(String::new()),
            Err(Error::InvalidPrompts { .. })
        ));
    }
}
