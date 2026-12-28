//! Loading the prompts, and refusing any that are not the recorded ones.

use std::path::Path;

use phineas_core::model::{Model, VERIFIED_PROMPT_TOKENS};
use phineas_core::questions::{Pack, Question, QuestionFile, pack};
use serde::Deserialize;
use serde_json::Value;

use super::{AnyResult, RAW, SUMMARIES, sha256};

/// Tasks that count, in the order they are always stored.
pub const TASKS: [&str; 3] = ["sums", "copying", "language"];
/// Secondary formats.
pub const FORMATS: [&str; 2] = ["sums-in-words", "subtraction"];

/// The questions of one task, ready to run.
pub struct Task {
    pub name: &'static str,
    /// The material each question is built from, in file order.
    pub groups: Vec<String>,
    pub packs: Vec<Pack>,
}

/// Everything that one condition runs.
pub struct Prompts {
    pub tasks: Vec<Task>,
    /// Token ids of each text.
    pub texts: Vec<Vec<u32>>,
}

#[derive(Deserialize)]
struct Text {
    text: String,
}

impl Prompts {
    pub fn load(model: &Model, split: &str, formats: bool) -> AnyResult<Self> {
        let names = TASKS.iter().chain(FORMATS.iter().filter(|_| formats));
        let tasks = names
            .map(|&name| {
                let questions = questions(split, name)?;
                Ok(Task {
                    name,
                    groups: questions.iter().map(|q| q.group.clone()).collect(),
                    packs: pack(model, &questions, VERIFIED_PROMPT_TOKENS)?,
                })
            })
            .collect::<AnyResult<Vec<_>>>()?;
        let prompts = Self {
            tasks,
            texts: texts(model, split)?,
        };
        // Resampling keeps the questions about one number pair together.
        for task in &prompts.tasks {
            if ["copying", "sums-in-words"].contains(&task.name)
                && task.groups != prompts.tasks[0].groups
            {
                return Err(format!("{} does not use the same pairs as sums", task.name).into());
            }
        }
        Ok(prompts)
    }

    /// Number of tokens that one condition runs.
    pub fn tokens(&self) -> usize {
        let packs = self.tasks.iter().flat_map(|t| &t.packs);
        packs.map(|p| p.input().ids().len()).sum::<usize>()
            + self.texts.iter().map(Vec::len).sum::<usize>()
    }
}

pub fn questions(split: &str, name: &str) -> AnyResult<Vec<Question>> {
    let file = format!("{split}/{name}.jsonl");
    let read = QuestionFile::read(&Path::new(SUMMARIES).join("prompts").join(&file))?;
    check(&file, &read.sha256)?;
    Ok(read.questions)
}

/// The texts are not in git, because Wikipedia's licence applies to them.
fn texts(model: &Model, split: &str) -> AnyResult<Vec<Vec<u32>>> {
    let file = format!("{split}/text.jsonl");
    let bytes = std::fs::read(Path::new(RAW).join("prompts").join(&file))?;
    check(&file, &sha256(&bytes))?;
    let lines = bytes.split(|&b| b == b'\n').filter(|line| !line.is_empty());
    lines
        .map(|line| {
            let text: Text = serde_json::from_slice(line)?;
            Ok(model.tokenize(&text.text)?)
        })
        .collect()
}

fn check(file: &str, got: &str) -> AnyResult<()> {
    if summary()?["files"][file]["sha256"] == got {
        return Ok(());
    }
    Err(format!("{file} is not the recorded one; run tools/addition/make_prompts.py").into())
}

/// The summary written by `make_prompts.py`.
pub fn summary() -> AnyResult<Value> {
    let path = Path::new(SUMMARIES).join("prompts.json");
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}
