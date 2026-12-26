//! Finding a model's files, in a local folder or on Hugging Face.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hf_hub::progress::{DownloadEvent, ProgressEvent, ProgressHandler};
use hf_hub::{HFClientSync, HFError};

use super::ModelConfig;
use crate::{Error, Result};

const CONFIG: &str = "config.json";
const TOKENIZER: &str = "tokenizer.json";
const WEIGHTS: &str = "model.safetensors";

/// A model on Hugging Face, fixed to one exact commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubModel {
    owner: String,
    name: String,
    revision: String,
}

impl HubModel {
    /// Refer to `id` (such as `Qwen/Qwen2.5-0.5B`) at a full commit hash.
    ///
    /// Branch and tag names are refused, because what they point to can change
    /// and results would no longer be reproducible.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidModelReference`] if either part is malformed.
    pub fn new(id: &str, revision: &str) -> Result<Self> {
        let invalid = |reason: String| Err(Error::InvalidModelReference { reason });
        let Some((owner, name)) = id
            .split_once('/')
            .filter(|(owner, name)| !owner.is_empty() && !name.is_empty() && !name.contains('/'))
        else {
            return invalid(format!("`{id}` is not in the form owner/name"));
        };
        let is_hash = revision.len() == 40
            && revision
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !is_hash {
            return invalid(format!(
                "`{revision}` is not a full 40-character commit hash"
            ));
        }
        Ok(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            revision: revision.to_owned(),
        })
    }

    /// Qwen2.5-0.5B at the commit that phineas was checked against.
    pub fn qwen2_5_0_5b() -> Self {
        Self {
            owner: "Qwen".to_owned(),
            name: "Qwen2.5-0.5B".to_owned(),
            revision: "060db6499f32faf8b98477b0a26969ef7d8b9987".to_owned(),
        }
    }

    /// The model name, in the form `owner/name`.
    pub fn id(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// The full commit hash.
    pub fn revision(&self) -> &str {
        &self.revision
    }
}

/// How far a download has got. Reported only when something is downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DownloadProgress {
    /// The file being downloaded.
    pub file: &'static str,
    /// Bytes received so far.
    pub bytes: u64,
    /// Size of the whole file in bytes.
    pub total: u64,
}

/// Called with the progress of a download. It may run on another thread.
pub type OnDownload = Arc<dyn Fn(DownloadProgress) + Send + Sync>;

/// The files that make up a model, and where they came from.
#[derive(Debug, Clone)]
pub struct ModelFiles {
    pub(crate) config: PathBuf,
    pub(crate) tokenizer: PathBuf,
    pub(crate) weights: PathBuf,
    pub(crate) origin: Option<HubModel>,
}

impl ModelFiles {
    /// Use the model in a local folder, which must hold `config.json`,
    /// `tokenizer.json` and `model.safetensors`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingFile`] naming the first file that is not there.
    pub fn from_dir(dir: &Path) -> Result<Self> {
        let file = |name: &str| {
            let path = dir.join(name);
            if path.is_file() {
                Ok(path)
            } else {
                Err(Error::MissingFile { path })
            }
        };
        Ok(Self {
            config: file(CONFIG)?,
            tokenizer: file(TOKENIZER)?,
            weights: file(WEIGHTS)?,
            origin: None,
        })
    }

    /// Find the model in the standard Hugging Face cache, downloading any file
    /// that is missing. A model that is fully cached needs no network.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Network`] if Hugging Face cannot be reached,
    /// [`Error::Download`] if it does not have the model, commit or file, and
    /// the errors of [`ModelConfig::from_file`] before downloading any weights.
    pub fn from_hub(model: &HubModel, on_download: Option<OnDownload>) -> Result<Self> {
        let client = HFClientSync::new().map_err(|e| download_error(model, CONFIG, e))?;
        let repo = client.model(&model.owner, &model.name);
        let get = |file: &'static str| {
            let request = repo
                .download_file()
                .filename(file)
                .revision(model.revision.as_str());
            let sent = match &on_download {
                Some(callback) => request
                    .progress(Reporter {
                        file,
                        callback: Arc::clone(callback),
                        total: 0.into(),
                    })
                    .send(),
                None => request.send(),
            };
            sent.map_err(|e| download_error(model, file, e))
        };
        let config = get(CONFIG)?;
        // Refuse an unsupported model before downloading its weights.
        ModelConfig::from_file(&config)?;
        Ok(Self {
            config,
            tokenizer: get(TOKENIZER)?,
            weights: get(WEIGHTS)?,
            origin: Some(model.clone()),
        })
    }
}

fn download_error(model: &HubModel, file: &str, error: HFError) -> Error {
    match error {
        HFError::Request { .. } | HFError::Xet { .. } => Error::Network {
            file: file.to_owned(),
            source: Box::new(error),
        },
        _ => Error::Download {
            repo: model.id(),
            revision: model.revision.clone(),
            file: file.to_owned(),
            source: Box::new(error),
        },
    }
}

/// Turns hf-hub's download events into [`DownloadProgress`].
struct Reporter {
    file: &'static str,
    callback: OnDownload,
    total: std::sync::atomic::AtomicU64,
}

impl ProgressHandler for Reporter {
    fn on_progress(&self, event: &ProgressEvent) {
        use std::sync::atomic::Ordering::Relaxed;
        let ProgressEvent::Download(event) = event else {
            return;
        };
        let bytes = match event {
            DownloadEvent::Start { total_bytes, .. } => {
                self.total.store(*total_bytes, Relaxed);
                0
            }
            DownloadEvent::Progress { files } => files.iter().map(|f| f.bytes_completed).sum(),
            DownloadEvent::AggregateProgress {
                bytes_completed, ..
            } => *bytes_completed,
            _ => return,
        };
        let total = self.total.load(Relaxed);
        // A cached file reports no size, and nothing is being downloaded.
        if total > 0 {
            (self.callback)(DownloadProgress {
                file: self.file,
                bytes,
                total,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_model_is_a_valid_reference() {
        let model = HubModel::qwen2_5_0_5b();
        assert_eq!(HubModel::new(&model.id(), model.revision()).unwrap(), model);
    }

    #[test]
    fn refuses_anything_but_a_full_commit_hash() {
        let hash = "060db6499f32faf8b98477b0a26969ef7d8b9987";
        for (id, revision) in [
            ("Qwen/Qwen2.5-0.5B", "main"),
            ("Qwen/Qwen2.5-0.5B", "060db64"),
            ("Qwen/Qwen2.5-0.5B", &hash.to_uppercase()),
            ("Qwen2.5-0.5B", hash),
            ("a/b/c", hash),
            ("/b", hash),
        ] {
            let result = HubModel::new(id, revision);
            assert!(
                matches!(result, Err(Error::InvalidModelReference { .. })),
                "{id} {revision}"
            );
        }
    }

    #[test]
    fn names_the_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG), "{}").unwrap();
        let error = ModelFiles::from_dir(dir.path()).unwrap_err();
        assert!(matches!(&error, Error::MissingFile { path } if path.ends_with(TOKENIZER)));
    }
}
