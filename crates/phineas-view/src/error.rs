use std::path::{Path, PathBuf};

/// What can go wrong when opening or serving a scan.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The path is not a folder.
    #[error("`{path}` is not a folder. Give the folder that `phineas scan --out` wrote")]
    NotAFolder {
        /// The path that was given.
        path: PathBuf,
    },
    /// The folder holds no scan.
    #[error("there is no scan in `{path}`. Give the folder that `phineas scan --out` wrote")]
    NoScan {
        /// The folder that was given.
        path: PathBuf,
    },
    /// Some of the scan's files are missing or cut short.
    #[error("the scan in `{path}` is incomplete: {reason}. Run `phineas scan` again")]
    Incomplete {
        /// The folder that was given.
        path: PathBuf,
        /// What is missing.
        reason: String,
    },
    /// A file is there, but is not what a scan should hold.
    #[error("cannot use `{path}`: {reason}")]
    Invalid {
        /// The file with the problem.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// The prompts file is not the one that the scan was made with.
    #[error(
        "`{path}` is not the prompts file that this scan was made with, so its texts could be \
         the wrong ones"
    )]
    OtherPrompts {
        /// The prompts file that was given.
        path: PathBuf,
    },
    /// The prompts file cannot be used.
    #[error("{}", safe(&.0.to_string()))]
    Prompts(#[from] phineas_core::Error),
    /// The operating system gave no random numbers for the secret address.
    #[error("cannot make a secret address: {0}")]
    Secret(getrandom::Error),
    /// A file cannot be read.
    #[error("cannot read `{path}`: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// Why reading failed.
        source: std::io::Error,
    },
    /// The page cannot be served.
    #[error("cannot serve the page on 127.0.0.1, port {port}: {source}")]
    Serve {
        /// The port, or 0 for any free one.
        port: u16,
        /// Why serving failed.
        source: std::io::Error,
    },
}

impl Error {
    pub(crate) fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    pub(crate) fn invalid(path: &Path, reason: impl AsRef<str>) -> Self {
        Self::Invalid {
            path: path.to_path_buf(),
            reason: safe(reason.as_ref()),
        }
    }
}

/// Writes out control characters. A message may quote a file from somebody else, and a
/// terminal would obey them.
fn safe(message: &str) -> String {
    let mut safe = String::new();
    for c in message.chars() {
        if c.is_control() {
            safe.extend(c.escape_default());
        } else {
            safe.push(c);
        }
    }
    safe
}

/// A result with this library's [`enum@Error`].
pub type Result<T> = std::result::Result<T, Error>;
