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

    /// The reason may quote the file. Control characters in it are written out, because a
    /// terminal would obey them.
    pub(crate) fn invalid(path: &Path, reason: impl AsRef<str>) -> Self {
        let mut safe = String::new();
        for c in reason.as_ref().chars() {
            if c.is_control() {
                safe.extend(c.escape_default());
            } else {
                safe.push(c);
            }
        }
        Self::Invalid {
            path: path.to_path_buf(),
            reason: safe,
        }
    }
}

/// A result with this library's [`enum@Error`].
pub type Result<T> = std::result::Result<T, Error>;
