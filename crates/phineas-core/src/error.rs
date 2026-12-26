//! The error type shared by the whole library.

use std::path::{Path, PathBuf};

/// A [`std::result::Result`] whose error is [`enum@Error`].
pub type Result<T> = std::result::Result<T, Error>;

type Source = Box<dyn std::error::Error + Send + Sync>;

/// Everything that can go wrong in `phineas-core`.
///
/// New variants may be added in any release, so a `match` on this type needs a
/// wildcard arm.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The requested feature is planned but has no implementation.
    #[error("`{feature}` is not implemented yet")]
    NotImplemented {
        /// Name of the missing feature, as the user would type it.
        feature: &'static str,
    },

    /// A file that is needed does not exist.
    #[error("file not found: {}", path.display())]
    MissingFile {
        /// The path that was looked for.
        path: PathBuf,
    },

    /// Reading or writing a file failed.
    #[error("could not access {}: {source}", path.display())]
    Io {
        /// The file or folder involved.
        path: PathBuf,
        /// What the operating system reported.
        source: std::io::Error,
    },

    /// The model is not in the local cache and Hugging Face could not be reached.
    #[error("could not reach Hugging Face to download {file}: {source}")]
    Network {
        /// The file being downloaded.
        file: String,
        /// The underlying network error.
        source: Source,
    },

    /// Hugging Face was reached but did not provide the file.
    #[error("could not download {file} from {repo} at {revision}: {source}")]
    Download {
        /// The model repository.
        repo: String,
        /// The commit hash.
        revision: String,
        /// The file being downloaded.
        file: String,
        /// What Hugging Face reported.
        source: Source,
    },

    /// A model name or commit hash is not in the expected form.
    #[error("invalid model reference: {reason}")]
    InvalidModelReference {
        /// What is wrong with it.
        reason: String,
    },

    /// The model is valid but uses something this library does not implement.
    #[error("unsupported model: {reason}")]
    UnsupportedModel {
        /// What is not supported.
        reason: String,
    },

    /// A model file is damaged or does not match the configuration.
    #[error("invalid model file {}: {reason}", path.display())]
    InvalidModel {
        /// The file with the problem.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },

    /// The prompt file is not valid.
    #[error("{}, line {line}: {reason}", path.display())]
    InvalidPrompts {
        /// The prompt file.
        path: PathBuf,
        /// Line number, counted from 1.
        line: usize,
        /// What is wrong with the line.
        reason: String,
    },

    /// The model cannot run on this input.
    #[error("invalid input: {reason}")]
    InvalidInput {
        /// What is wrong with the input.
        reason: String,
    },

    /// The model produced an infinite or undefined activation.
    #[error("layer {layer} produced an activation that is not a finite number")]
    NotFinite {
        /// The layer, counted from 0.
        layer: usize,
    },

    /// Results already exist where new ones would be written.
    #[error("results already exist: {}", path.display())]
    OutputExists {
        /// The existing file.
        path: PathBuf,
    },

    /// A tensor operation failed.
    #[error("tensor operation failed: {0}")]
    Tensor(#[from] candle_core::Error),
}

impl Error {
    /// Attach a path to an I/O error, separating out "not found".
    pub(crate) fn io(path: &Path, source: std::io::Error) -> Self {
        let path = path.to_path_buf();
        if source.kind() == std::io::ErrorKind::NotFound {
            Self::MissingFile { path }
        } else {
            Self::Io { path, source }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Error;

    #[test]
    fn not_implemented_names_the_feature() {
        let error = Error::NotImplemented { feature: "map" };
        assert_eq!(error.to_string(), "`map` is not implemented yet");
    }

    #[test]
    fn error_can_cross_threads() {
        fn assert_bounds<T: std::error::Error + Send + Sync + 'static>() {}
        assert_bounds::<Error>();
    }
}
