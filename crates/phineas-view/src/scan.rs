//! Reading a scan folder, and checking that it is whole.

use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use phineas_core::recording::{ARRAYS_FILE, MANIFEST_FILE, PromptFile};
use safetensors::Dtype;
use safetensors::tensor::Metadata;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{Error, Result, chosen};

/// The version of `scan.json` that this reads.
const FORMAT: u32 = 1;
/// A safetensors header never comes close to this. It stops a broken file from asking
/// for all the memory there is.
const LARGEST_HEADER: u64 = 100 << 20;

/// The parts of `scan.json` that the page needs.
#[derive(Deserialize)]
struct Manifest {
    tool: Value,
    model: ModelInfo,
    settings: Value,
    arrays: Arrays,
    prompts: Vec<ManifestPrompt>,
    prompts_sha256: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct ModelInfo {
    id: Option<String>,
    revision: Option<String>,
    weights_sha256: String,
    layers: usize,
    neurons_per_layer: usize,
}

#[derive(Deserialize)]
struct Arrays {
    file: String,
    sha256: String,
}

#[derive(Deserialize)]
struct ManifestPrompt {
    id: String,
    label: String,
    tokens: usize,
    mean_row: Option<usize>,
}

/// One of the numbers that a scan saves for each prompt and neuron.
#[derive(Clone, Copy, Serialize)]
struct Measure {
    /// Name of the array in the safetensors file.
    name: &'static str,
    /// Whether a value can be below zero.
    signed: bool,
    /// Whether it is undefined for a prompt with one token.
    needs_two_tokens: bool,
}

const MEASURES: [Measure; 4] = [
    Measure {
        name: "mean_abs",
        signed: false,
        needs_two_tokens: true,
    },
    Measure {
        name: "mean",
        signed: true,
        needs_two_tokens: true,
    },
    Measure {
        name: "first",
        signed: true,
        needs_two_tokens: false,
    },
    Measure {
        name: "last",
        signed: true,
        needs_two_tokens: false,
    },
];

/// What the page is told about the scan.
#[derive(Serialize)]
struct Description {
    layers: usize,
    neurons_per_layer: usize,
    measures: [Measure; 4],
    prompts: Vec<Prompt>,
    /// Recordings of the same neurons on the same prompts. There is one today. Later
    /// there can be more, such as checkpoints of one model.
    frames: Vec<FrameInfo>,
    /// The chosen 117, or null for any other model.
    chosen: Option<Value>,
}

#[derive(Serialize)]
struct Prompt {
    id: String,
    label: String,
    tokens: usize,
    /// What the model read. `scan.json` does not hold it, so it is only known after
    /// [`Scan::add_texts`].
    text: Option<String>,
}

#[derive(Serialize)]
struct FrameInfo {
    model: ModelInfo,
    tool: Value,
    settings: Value,
    /// Path of the safetensors file, as the user would type it.
    file: String,
    /// For each measure, the row of each prompt in its array, or null if undefined.
    rows: [Vec<Option<usize>>; 4],
}

/// The open safetensors file of one frame.
struct FrameData {
    path: PathBuf,
    file: Mutex<File>,
    /// Where each measure's array starts in the file.
    starts: [u64; 4],
}

/// A scan that was read and checked.
pub struct Scan {
    description: Description,
    data: Vec<FrameData>,
    prompts_sha256: Option<String>,
}

impl Scan {
    /// Open the folder that `phineas scan` wrote.
    ///
    /// This reads every byte once, to compare the arrays with the checksum in
    /// `scan.json`. After that, values are read from the same open file, so a new scan in
    /// this folder, which gets a new file, cannot change what is shown. A program that
    /// writes into the open file itself could, and that is not noticed.
    ///
    /// # Errors
    ///
    /// Returns an [`enum@Error`] that says what is wrong with the folder.
    pub fn open(folder: &Path) -> Result<Self> {
        if !folder.is_dir() {
            return Err(Error::NotAFolder {
                path: folder.to_path_buf(),
            });
        }
        let manifest_path = folder.join(MANIFEST_FILE);
        let path = folder.join(ARRAYS_FILE);
        let manifest = match std::fs::read(&manifest_path) {
            Ok(bytes) => parse_manifest(&manifest_path, &bytes)?,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Err(if left_behind(folder) {
                    incomplete(folder, format!("it has no `{MANIFEST_FILE}`"))
                } else {
                    Error::NoScan {
                        path: folder.to_path_buf(),
                    }
                });
            }
            Err(e) => return Err(Error::io(&manifest_path, e)),
        };
        // The name is fixed, so `scan.json` cannot point at some other file.
        if manifest.arrays.file != ARRAYS_FILE {
            let reason = format!("its arrays should be in `{ARRAYS_FILE}`");
            return Err(Error::invalid(&manifest_path, reason));
        }
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Err(incomplete(folder, format!("it has no `{ARRAYS_FILE}`")));
            }
            Err(e) => return Err(Error::io(&path, e)),
        };
        if sha256(&mut file).map_err(|e| Error::io(&path, e))? != manifest.arrays.sha256 {
            let reason = format!(
                "`{ARRAYS_FILE}` does not match its checksum in `{MANIFEST_FILE}`, so it was \
                 changed or only partly copied"
            );
            return Err(incomplete(folder, reason));
        }

        let rows = rows(&manifest_path, &manifest.prompts)?;
        let starts = array_starts(&path, &mut file, &manifest.model, &rows)?;
        let model = manifest.model;
        Ok(Self {
            description: Description {
                layers: model.layers,
                neurons_per_layer: model.neurons_per_layer,
                measures: MEASURES,
                prompts: manifest
                    .prompts
                    .into_iter()
                    .map(|p| Prompt {
                        id: p.id,
                        label: p.label,
                        tokens: p.tokens,
                        text: None,
                    })
                    .collect(),
                chosen: chosen::for_model(
                    model.id.as_deref(),
                    model.revision.as_deref(),
                    &model.weights_sha256,
                    (model.layers, model.neurons_per_layer),
                ),
                frames: vec![FrameInfo {
                    model,
                    tool: manifest.tool,
                    settings: manifest.settings,
                    file: path.display().to_string(),
                    rows,
                }],
            },
            data: vec![FrameData {
                path,
                file: Mutex::new(file),
                starts,
            }],
            prompts_sha256: manifest.prompts_sha256,
        })
    }

    /// Add the text of each prompt, from the file that was given to `phineas scan`.
    ///
    /// A scan keeps only a checksum of that file. It decides whether this is the same file.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OtherPrompts`] for any other file, and [`Error::Prompts`] for one
    /// that cannot be read.
    pub fn add_texts(&mut self, path: &Path) -> Result<()> {
        let file = PromptFile::read(path)?;
        let shown = &mut self.description.prompts;
        let same = self.prompts_sha256.as_ref() == Some(&file.sha256)
            && shown
                .iter()
                .map(|p| &p.id)
                .eq(file.prompts.iter().map(|p| &p.id));
        if !same {
            return Err(Error::OtherPrompts {
                path: path.to_path_buf(),
            });
        }
        for (prompt, read) in shown.iter_mut().zip(file.prompts) {
            prompt.text = Some(read.text);
        }
        Ok(())
    }

    /// What the page needs to know, as JSON.
    pub(crate) fn description(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(&self.description)
    }

    /// One value for each neuron, as little-endian f32 in layer order. `None` if there is
    /// no such frame, measure or prompt, or if the value is undefined.
    pub(crate) fn values(
        &self,
        frame: usize,
        measure: &str,
        prompt: usize,
    ) -> Option<Result<Vec<u8>>> {
        let measure = MEASURES.iter().position(|m| m.name == measure)?;
        let info = self.description.frames.get(frame)?;
        let row = (*info.rows[measure].get(prompt)?)?;
        let data = self.data.get(frame)?;
        // `open` checked that every row is inside the file.
        let size = 4 * self.description.layers * self.description.neurons_per_layer;
        let start = data.starts[measure] + (row * size) as u64;
        let mut bytes = vec![0; size];
        let mut file = data.file.lock().unwrap_or_else(PoisonError::into_inner);
        let read = file
            .seek(SeekFrom::Start(start))
            .and_then(|_| file.read_exact(&mut bytes));
        Some(match read {
            Ok(()) => Ok(bytes),
            Err(e) => Err(Error::io(&data.path, e)),
        })
    }
}

fn incomplete(folder: &Path, reason: String) -> Error {
    Error::Incomplete {
        path: folder.to_path_buf(),
        reason,
    }
}

/// Whether a scan was started here but never finished.
fn left_behind(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name();
            name == ARRAYS_FILE || name.to_string_lossy().starts_with(".phineas-partial-")
        })
    })
}

fn parse_manifest(path: &Path, bytes: &[u8]) -> Result<Manifest> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| Error::invalid(path, e.to_string()))?;
    // Look at the version first: another one may have other fields.
    match &value["format_version"] {
        version if *version == FORMAT => {}
        Value::Null => return Err(Error::invalid(path, "it does not describe a phineas scan")),
        version => {
            let reason = format!(
                "it has format {version}, and this phineas reads format {FORMAT}. Use the \
                 version of phineas that made the scan"
            );
            return Err(Error::invalid(path, reason));
        }
    }
    let manifest: Manifest =
        serde_json::from_value(value).map_err(|e| Error::invalid(path, e.to_string()))?;
    if manifest.prompts.is_empty() {
        return Err(Error::invalid(path, "it has no prompts"));
    }
    Ok(manifest)
}

/// The row of each prompt in each array, in the order of [`MEASURES`].
fn rows(path: &Path, prompts: &[ManifestPrompt]) -> Result<[Vec<Option<usize>>; 4]> {
    let means: Vec<_> = prompts.iter().map(|p| p.mean_row).collect();
    if !means
        .iter()
        .flatten()
        .copied()
        .eq(0..means.iter().flatten().count())
    {
        return Err(Error::invalid(
            path,
            "its `mean_row` numbers are not 0, 1, 2 and so on",
        ));
    }
    let all: Vec<_> = (0..prompts.len()).map(Some).collect();
    Ok(MEASURES.map(|m| {
        if m.needs_two_tokens {
            means.clone()
        } else {
            all.clone()
        }
    }))
}

/// Where each measure's array starts in the file, after checking its type and shape.
fn array_starts(
    path: &Path,
    file: &mut File,
    model: &ModelInfo,
    rows: &[Vec<Option<usize>>; 4],
) -> Result<[u64; 4]> {
    let read = |e| Error::io(path, e);
    let length = file.metadata().map_err(read)?.len();
    file.seek(SeekFrom::Start(0)).map_err(read)?;
    let mut size = [0; 8];
    file.read_exact(&mut size).map_err(read)?;
    let size = u64::from_le_bytes(size);
    if size > LARGEST_HEADER.min(length) {
        return Err(Error::invalid(path, "it is not a safetensors file"));
    }
    let mut header = vec![0; usize::try_from(size).unwrap_or_default()];
    file.read_exact(&mut header).map_err(read)?;
    // This also checks that the arrays follow each other without gaps, and that each has
    // the size that its type and shape give.
    let header: Metadata =
        serde_json::from_slice(&header).map_err(|e| Error::invalid(path, e.to_string()))?;

    let mut starts = [0; 4];
    for ((measure, rows), start) in MEASURES.iter().zip(rows).zip(&mut starts) {
        let name = measure.name;
        let Some(info) = header.info(name) else {
            return Err(Error::invalid(path, format!("it has no array `{name}`")));
        };
        let rows = rows.iter().flatten().count();
        let shape = [rows, model.layers, model.neurons_per_layer];
        if info.dtype != Dtype::F32 || info.shape != shape {
            let reason = format!(
                "its array `{name}` is {:?} {:?}, and `{MANIFEST_FILE}` describes F32 {shape:?}",
                info.dtype, info.shape
            );
            return Err(Error::invalid(path, reason));
        }
        let (from, to) = info.data_offsets;
        // `size` is at most `length`, so this cannot overflow.
        if to as u64 > length.saturating_sub(8 + size) {
            return Err(Error::invalid(path, format!("array `{name}` is cut short")));
        }
        *start = 8 + size + from as u64;
    }
    if model.layers * model.neurons_per_layer == 0 {
        return Err(Error::invalid(path, "it has no neurons"));
    }
    Ok(starts)
}

fn sha256(file: &mut File) -> std::io::Result<String> {
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        match reader.read(&mut buffer)? {
            0 => break,
            count => hasher.update(&buffer[..count]),
        }
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
