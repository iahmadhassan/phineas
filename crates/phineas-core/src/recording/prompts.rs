//! Reading prompts from a JSON Lines file.

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::model::hex;
use crate::{Error, Result};

/// One prompt to run.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Prompt {
    /// A name that is unique within the file.
    pub id: String,
    /// The text given to the model.
    pub text: String,
    /// The group this prompt belongs to.
    pub label: String,
}

/// All prompts from one file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PromptFile {
    /// The prompts, in file order.
    pub prompts: Vec<Prompt>,
    /// SHA-256 of the file, in hexadecimal.
    pub sha256: String,
}

impl PromptFile {
    /// Read a file with one JSON object per line, each with the text fields `id`,
    /// `text` and `label`. Blank lines are skipped and other fields are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingFile`] if there is no such file, and
    /// [`Error::InvalidPrompts`], with the line number, if a line is not valid,
    /// an id is repeated, a text is empty, or the file has no prompts.
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
        let sha256 = hex(&Sha256::digest(&bytes));
        let invalid = |line: usize, reason: String| Error::InvalidPrompts {
            path: path.to_path_buf(),
            line,
            reason,
        };
        let text = std::str::from_utf8(&bytes).map_err(|e| {
            let line = bytes[..e.valid_up_to()]
                .iter()
                .filter(|&&b| b == b'\n')
                .count();
            invalid(line + 1, "the text is not valid UTF-8".to_owned())
        })?;

        let mut seen = HashSet::new();
        let mut prompts = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let prompt: Prompt =
                serde_json::from_str(line).map_err(|e| invalid(i + 1, e.to_string()))?;
            if prompt.id.is_empty() {
                return Err(invalid(i + 1, "`id` is empty".to_owned()));
            }
            if prompt.text.is_empty() {
                return Err(invalid(i + 1, "`text` is empty".to_owned()));
            }
            if !seen.insert(prompt.id.clone()) {
                return Err(invalid(i + 1, format!("id `{}` is repeated", prompt.id)));
            }
            prompts.push(prompt);
        }
        if prompts.is_empty() {
            return Err(invalid(1, "the file has no prompts".to_owned()));
        }
        Ok(Self { prompts, sha256 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(contents: &[u8]) -> Result<PromptFile> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prompts.jsonl");
        std::fs::write(&path, contents).unwrap();
        PromptFile::read(&path)
    }

    #[test]
    fn reads_prompts_in_order() {
        let file = read("{\"id\":\"b\",\"text\":\"اردو\",\"label\":\"x\"}\n\n{\"id\":\"a\",\"text\":\" \",\"label\":\"\",\"note\":1}\n".as_bytes()).unwrap();
        assert_eq!(file.prompts.len(), 2);
        assert_eq!(file.prompts[0].text, "اردو");
        assert_eq!(file.prompts[1].id, "a");
        assert_eq!(file.sha256.len(), 64);
    }

    #[test]
    fn errors_name_the_line() {
        let good = "{\"id\":\"a\",\"text\":\"x\",\"label\":\"l\"}\n";
        for (bad, expected) in [
            ("{\"id\":\"b\",\"text\":\"x\"}", "missing field `label`"),
            (
                "{\"id\":\"b\",\"text\":\"\",\"label\":\"l\"}",
                "`text` is empty",
            ),
            (
                "{\"id\":\"\",\"text\":\"x\",\"label\":\"l\"}",
                "`id` is empty",
            ),
            (
                "{\"id\":\"a\",\"text\":\"x\",\"label\":\"l\"}",
                "id `a` is repeated",
            ),
            ("not json", "expected"),
        ] {
            match read(format!("{good}\n{bad}\n").as_bytes()) {
                Err(Error::InvalidPrompts { line, reason, .. }) => {
                    assert_eq!(line, 3);
                    assert!(reason.contains(expected), "{reason}");
                }
                other => panic!("{bad}: {other:?}"),
            }
        }
    }

    #[test]
    fn refuses_empty_missing_and_non_text_files() {
        assert!(matches!(read(b"\n\n"), Err(Error::InvalidPrompts { .. })));
        assert!(matches!(
            read(b"{}\n\xff"),
            Err(Error::InvalidPrompts { line: 2, .. })
        ));
        let missing = PromptFile::read(Path::new("/no/such/file.jsonl"));
        assert!(matches!(missing, Err(Error::MissingFile { .. })));
    }
}
