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

    /// A GPU was asked for, and this build cannot use one.
    #[error(
        "this build has no GPU support. Build it again with `--features cuda`, or use \
         `--device cpu`"
    )]
    NoGpuSupport,

    /// A GPU was asked for, and there is none that can be used.
    #[error(
        "no NVIDIA GPU found that can be used: {reason}. Check that `nvidia-smi` lists one, or \
         use `--device cpu`"
    )]
    NoGpu {
        /// What CUDA reported.
        reason: String,
    },

    /// The GPU's memory is full.
    #[error(
        "not enough GPU memory. Close other programs that use the GPU (`nvidia-smi` lists \
         them), use shorter prompts, or use `--device cpu`"
    )]
    GpuMemory,

    /// A tensor operation failed.
    #[error("tensor operation failed: {0}")]
    Tensor(#[source] candle_core::Error),
}

impl From<candle_core::Error> for Error {
    fn from(error: candle_core::Error) -> Self {
        // candle has no error of its own for this, so look for the codes that the CUDA
        // driver and cuBLAS give.
        let text = error.to_string();
        let codes = ["CUDA_ERROR_OUT_OF_MEMORY", "CUBLAS_STATUS_ALLOC_FAILED"];
        if codes.iter().any(|code| text.contains(code)) {
            Self::GpuMemory
        } else {
            Self::Tensor(error)
        }
    }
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
    fn full_gpu_memory_is_told_apart_from_other_failures() {
        let from = |text: &str| Error::from(candle_core::Error::Msg(text.to_owned()));
        let full = from("DriverError(CUDA_ERROR_OUT_OF_MEMORY, \"out of memory\")");
        assert!(matches!(full, Error::GpuMemory));
        assert!(full.to_string().contains("not enough GPU memory"));
        assert!(full.to_string().contains("--device cpu"));
        assert!(matches!(from("shape mismatch"), Error::Tensor(_)));
    }

    #[test]
    fn error_can_cross_threads() {
        fn assert_bounds<T: std::error::Error + Send + Sync + 'static>() {}
        assert_bounds::<Error>();
    }
}
