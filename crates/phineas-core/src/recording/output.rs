//! Saving a scan as a safetensors file and a JSON file.

use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use candle_core::{Device, Tensor};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{Prompt, PromptFile, Recording};
use crate::model::{Gpu, Model, hex};
use crate::{Error, Result};

/// Name of the file that holds the recorded arrays.
pub const ARRAYS_FILE: &str = "activations.safetensors";
/// Name of the file that describes the scan.
pub const MANIFEST_FILE: &str = "scan.json";

/// Settings that are saved with the results.
#[derive(Debug, Clone)]
pub struct ScanSettings {
    /// Version of the tool that ran the scan.
    pub tool_version: String,
    /// Number of threads used.
    pub threads: usize,
}

/// Sizes of the files that were written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedFiles {
    /// Size of [`ARRAYS_FILE`] in bytes.
    pub arrays_bytes: u64,
    /// Size of [`MANIFEST_FILE`] in bytes.
    pub manifest_bytes: u64,
}

/// A folder that is ready to receive results.
#[derive(Debug, Clone)]
pub struct OutputDir {
    dir: PathBuf,
}

impl OutputDir {
    /// Prepare a folder, creating it if needed. Call this before the model runs,
    /// so that a scan is not wasted.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OutputExists`] if the folder already holds results and
    /// `overwrite` is false, and [`Error::Io`] if it cannot be created.
    pub fn prepare(dir: &Path, overwrite: bool) -> Result<Self> {
        for name in [MANIFEST_FILE, ARRAYS_FILE] {
            let path = dir.join(name);
            if !overwrite && path.symlink_metadata().is_ok() {
                return Err(Error::OutputExists { path });
            }
        }
        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        Ok(Self {
            dir: dir.to_path_buf(),
        })
    }

    /// Save one recording for each prompt.
    ///
    /// Both files are written to a temporary folder and then moved, the JSON file
    /// last. So if the JSON file exists, the results are complete. Nothing else in
    /// the folder is touched.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if the recordings do not match the prompts
    /// or the model, and [`Error::Io`] if a file cannot be written.
    pub fn save(
        &self,
        model: &Model,
        prompts: &PromptFile,
        recordings: &[Recording],
        settings: &ScanSettings,
    ) -> Result<SavedFiles> {
        let arrays = arrays(model, &prompts.prompts, recordings)?;
        let arrays_path = self.dir.join(ARRAYS_FILE);
        let manifest_path = self.dir.join(MANIFEST_FILE);
        // Work in a new folder with a random name. A fixed name could be a link
        // that someone placed there to have another file overwritten. The folder
        // is deleted when this function returns, even if saving fails.
        let partial = tempfile::Builder::new()
            .prefix(".phineas-partial-")
            .tempdir_in(&self.dir)
            .map_err(|e| Error::io(&self.dir, e))?;
        let arrays_partial = partial.path().join(ARRAYS_FILE);
        let manifest_partial = partial.path().join(MANIFEST_FILE);

        candle_core::safetensors::save(&arrays, &arrays_partial).map_err(|e| Error::Io {
            path: arrays_partial.clone(),
            source: std::io::Error::other(e),
        })?;
        let manifest = manifest(model, prompts, recordings, settings, &arrays_partial)?;
        std::fs::write(&manifest_partial, &manifest)
            .map_err(|e| Error::io(&manifest_partial, e))?;
        // safetensors makes its file private to the user. Give it the same
        // permissions as any other new file, so that results can be shared.
        std::fs::metadata(&manifest_partial)
            .and_then(|m| std::fs::set_permissions(&arrays_partial, m.permissions()))
            .map_err(|e| Error::io(&arrays_partial, e))?;

        // An old JSON file must not end up describing new arrays.
        match std::fs::remove_file(&manifest_path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(Error::io(&manifest_path, e));
            }
            _ => {}
        }
        for (from, to) in [
            (&arrays_partial, &arrays_path),
            (&manifest_partial, &manifest_path),
        ] {
            std::fs::rename(from, to).map_err(|e| Error::io(to, e))?;
        }
        Ok(SavedFiles {
            arrays_bytes: file_size(&arrays_path)?,
            manifest_bytes: file_size(&manifest_path)?,
        })
    }
}

fn file_size(path: &Path) -> Result<u64> {
    Ok(std::fs::metadata(path)
        .map_err(|e| Error::io(path, e))?
        .len())
}

/// Stack the recordings into arrays of `[prompt, layer, neuron]`.
///
/// Prompts with one token have no row in `mean` and `mean_abs`. The JSON file
/// says which row belongs to which prompt.
fn arrays(
    model: &Model,
    prompts: &[Prompt],
    recordings: &[Recording],
) -> Result<HashMap<&'static str, Tensor>> {
    let config = model.config();
    let size = config.layers * config.neurons_per_layer;
    let fits = |r: &Recording| {
        let means = r.means.as_ref();
        r.first.len() == size
            && r.last.len() == size
            && means.is_none_or(|m| m.mean.len() == size && m.mean_abs.len() == size)
    };
    if prompts.len() != recordings.len() || !recordings.iter().all(fits) {
        return Err(Error::InvalidInput {
            reason: "the recordings do not match the prompts and model".to_owned(),
        });
    }
    let stack = |rows: Vec<&[f32]>| {
        let shape = (rows.len(), config.layers, config.neurons_per_layer);
        Tensor::from_vec(rows.concat(), shape, &Device::Cpu)
    };
    let means = || recordings.iter().filter_map(|r| r.means.as_ref());
    Ok(HashMap::from([
        ("mean", stack(means().map(|m| &m.mean[..]).collect())?),
        (
            "mean_abs",
            stack(means().map(|m| &m.mean_abs[..]).collect())?,
        ),
        (
            "first",
            stack(recordings.iter().map(|r| &r.first[..]).collect())?,
        ),
        (
            "last",
            stack(recordings.iter().map(|r| &r.last[..]).collect())?,
        ),
    ]))
}

#[derive(Serialize)]
struct Manifest<'a> {
    format_version: u32,
    tool: Tool<'a>,
    model: ModelInfo<'a>,
    settings: Settings<'a>,
    prompts_sha256: &'a str,
    arrays: ArraysInfo,
    prompts: Vec<PromptInfo<'a>>,
}

#[derive(Serialize)]
struct Tool<'a> {
    name: &'a str,
    version: &'a str,
}

#[derive(Serialize)]
struct ModelInfo<'a> {
    /// Null for a model in a local folder.
    id: Option<String>,
    revision: Option<&'a str>,
    weights_sha256: &'a str,
    layers: usize,
    neurons_per_layer: usize,
}

#[derive(Serialize)]
struct Settings<'a> {
    dtype: &'a str,
    device: &'a str,
    /// Only for a scan on a GPU.
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu: Option<&'a Gpu>,
    threads: usize,
}

#[derive(Serialize)]
struct ArraysInfo {
    file: &'static str,
    sha256: String,
    axes: [&'static str; 3],
    first: &'static str,
    last: &'static str,
    mean: &'static str,
    mean_abs: &'static str,
}

#[derive(Serialize)]
struct PromptInfo<'a> {
    id: &'a str,
    label: &'a str,
    tokens: usize,
    /// Row in `mean` and `mean_abs`, or null if the means are undefined.
    mean_row: Option<usize>,
}

fn manifest(
    model: &Model,
    prompts: &PromptFile,
    recordings: &[Recording],
    settings: &ScanSettings,
    arrays: &Path,
) -> Result<Vec<u8>> {
    let mut next_row = 0..;
    let rows = prompts.prompts.iter().zip(recordings);
    let manifest = Manifest {
        format_version: 1,
        tool: Tool {
            name: "phineas",
            version: &settings.tool_version,
        },
        model: ModelInfo {
            id: model.origin().map(|m| m.id()),
            revision: model.origin().map(|m| m.revision()),
            weights_sha256: model.weights_sha256(),
            layers: model.config().layers,
            neurons_per_layer: model.config().neurons_per_layer,
        },
        settings: Settings {
            dtype: "f32",
            device: model.device().kind().name(),
            gpu: model.device().gpu(),
            threads: settings.threads,
        },
        prompts_sha256: &prompts.sha256,
        arrays: ArraysInfo {
            file: ARRAYS_FILE,
            sha256: file_sha256(arrays)?,
            axes: ["prompt", "layer", "neuron"],
            first: "value at position 0; row = place in `prompts`",
            last: "value at the last token; row = place in `prompts`",
            mean: "mean over all tokens except position 0; row = `mean_row`",
            mean_abs: "mean absolute value over all tokens except position 0; row = `mean_row`",
        },
        prompts: rows
            .map(|(prompt, recording)| PromptInfo {
                id: &prompt.id,
                label: &prompt.label,
                tokens: recording.tokens,
                mean_row: recording.means.as_ref().and_then(|_| next_row.next()),
            })
            .collect(),
    };
    let mut json = serde_json::to_vec_pretty(&manifest).map_err(|e| Error::Io {
        path: PathBuf::from(MANIFEST_FILE),
        source: e.into(),
    })?;
    json.push(b'\n');
    Ok(json)
}

fn file_sha256(path: &Path) -> Result<String> {
    let file = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        match reader.read(&mut buffer).map_err(|e| Error::io(path, e))? {
            0 => return Ok(hex(&hasher.finalize())),
            count => hasher.update(&buffer[..count]),
        }
    }
}
