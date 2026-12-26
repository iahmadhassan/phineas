//! Loading and running the language model.
//!
//! Only the Qwen2 architecture is supported, on the CPU and in f32. How closely
//! it must match the official Hugging Face implementation is set out in
//! `docs/METHODS.md`.

mod config;
mod files;
mod qwen2;

use candle_core::safetensors::BufferedSafetensors;
use candle_core::{DType, Device, Tensor};
use sha2::{Digest, Sha256};
use tokenizers::Tokenizer;

pub use config::ModelConfig;
pub use files::{DownloadProgress, HubModel, ModelFiles, OnDownload};

use crate::{Error, Result, device};

/// The longest prompt accepted, in tokens.
///
/// Attention needs memory for every pair of tokens in every head, several times
/// over, so a much longer prompt could exhaust an ordinary computer.
pub const MAX_PROMPT_TOKENS: usize = 4096;

/// The longest prompt, in tokens, on which Qwen2.5-0.5B has been shown to match
/// Hugging Face within the limits in `docs/METHODS.md`.
///
/// Longer prompts run, but their results are not verified yet.
pub const VERIFIED_PROMPT_TOKENS: usize = 270;

/// The MLP neurons of one layer, for every token of one prompt.
///
/// A neuron's value is `act(gate_proj(x)) * up_proj(x)`, the value entering
/// `down_proj`.
#[derive(Debug, Clone, Copy)]
pub struct LayerNeurons<'a> {
    /// The layer, counted from 0.
    pub layer: usize,
    /// Number of neurons in the layer.
    pub neurons: usize,
    /// All neurons of the first token, then of the second token, and so on.
    pub values: &'a [f32],
}

/// A language model and its tokenizer, ready to run.
pub struct Model {
    config: ModelConfig,
    tokenizer: Tokenizer,
    network: qwen2::Qwen2,
    device: Device,
    origin: Option<HubModel>,
    weights_sha256: String,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("config", &self.config)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl Model {
    /// Load a model, converting its weights to f32.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedModel`] if the model cannot be run,
    /// [`Error::InvalidModel`] if a file is damaged or does not fit the
    /// configuration, and [`Error::MissingFile`] or [`Error::Io`] if a file
    /// cannot be read.
    pub fn load(files: &ModelFiles) -> Result<Self> {
        let device = device::select();
        let config = ModelConfig::from_file(&files.config)?;
        let tokenizer =
            std::fs::read(&files.tokenizer).map_err(|e| Error::io(&files.tokenizer, e))?;
        let invalid = |e: tokenizers::Error| Error::InvalidModel {
            path: files.tokenizer.clone(),
            reason: e.to_string(),
        };
        let mut tokenizer = Tokenizer::from_bytes(tokenizer).map_err(invalid)?;
        // The file can hold truncation and padding settings, which `encode` would
        // apply without a word. Hugging Face ignores them, and so do we.
        tokenizer.with_padding(None);
        tokenizer.with_truncation(None).map_err(invalid)?;

        let bytes = std::fs::read(&files.weights).map_err(|e| Error::io(&files.weights, e))?;
        let weights_sha256 = hex(&Sha256::digest(&bytes));
        let invalid = |e: candle_core::Error| Error::InvalidModel {
            path: files.weights.clone(),
            reason: e.to_string(),
        };
        let network = load_weights(bytes, &device)
            .and_then(|weights| qwen2::Qwen2::load(&config, weights))
            .map_err(invalid)?;
        Ok(Self {
            config,
            tokenizer,
            network,
            device,
            origin: files.origin.clone(),
            weights_sha256,
        })
    }

    /// The shape of the model.
    pub fn config(&self) -> &ModelConfig {
        &self.config
    }

    /// Where the model came from, or `None` for a local folder.
    pub fn origin(&self) -> Option<&HubModel> {
        self.origin.as_ref()
    }

    /// SHA-256 of the weights file, in hexadecimal.
    pub fn weights_sha256(&self) -> &str {
        &self.weights_sha256
    }

    /// Name of the device the model runs on, such as `cpu`.
    pub fn device_name(&self) -> &'static str {
        device::name(&self.device)
    }

    /// Turn text into token ids.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if the tokenizer rejects the text.
    pub fn tokenize(&self, text: &str) -> Result<Vec<u32>> {
        let encoding = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| Error::InvalidInput {
                reason: format!("the tokenizer failed: {e}"),
            })?;
        Ok(encoding.get_ids().to_vec())
    }

    /// Check that the model can run on these token ids.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if there are no tokens, too many tokens,
    /// or an id outside the vocabulary.
    pub fn check_input(&self, ids: &[u32]) -> Result<()> {
        let limit = MAX_PROMPT_TOKENS.min(self.config.max_positions);
        let reason = if ids.is_empty() {
            "there are no tokens".to_owned()
        } else if ids.len() > limit {
            format!("{} tokens is more than the limit of {limit}", ids.len())
        } else if let Some(id) = ids
            .iter()
            .find(|&&id| id as usize >= self.config.vocab_size)
        {
            format!("token id {id} is outside the vocabulary")
        } else {
            return Ok(());
        };
        Err(Error::InvalidInput { reason })
    }

    /// Run the model, passing the neurons of each layer to `observe` in order.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] as described at [`Self::check_input`], and
    /// any error that `observe` returns.
    pub fn run(
        &self,
        ids: &[u32],
        observe: impl FnMut(LayerNeurons<'_>) -> Result<()>,
    ) -> Result<()> {
        self.hidden_states(ids, observe).map(drop)
    }

    /// Like [`Self::run`], and also return the logits: every vocabulary entry for
    /// the first token, then for the second token, and so on.
    ///
    /// # Errors
    ///
    /// The same as [`Self::run`].
    pub fn run_with_logits(
        &self,
        ids: &[u32],
        observe: impl FnMut(LayerNeurons<'_>) -> Result<()>,
    ) -> Result<Vec<f32>> {
        let hidden = self.hidden_states(ids, observe)?;
        Ok(self.network.logits(&hidden)?.flatten_all()?.to_vec1()?)
    }

    fn hidden_states(
        &self,
        ids: &[u32],
        mut observe: impl FnMut(LayerNeurons<'_>) -> Result<()>,
    ) -> Result<Tensor> {
        self.check_input(ids)?;
        self.network.hidden_states(ids, |layer, neurons| {
            let values = neurons.flatten_all()?.to_vec1::<f32>()?;
            observe(LayerNeurons {
                layer,
                neurons: self.config.neurons_per_layer,
                values: &values,
            })
        })
    }
}

fn load_weights(bytes: Vec<u8>, device: &Device) -> candle_core::Result<qwen2::Weights> {
    let file = BufferedSafetensors::new(bytes)?;
    file.tensors()
        .into_iter()
        .map(|(name, _)| {
            let tensor = file.load(&name, device)?.to_dtype(DType::F32)?;
            Ok((name, tensor))
        })
        .collect::<candle_core::Result<_>>()
        .map(qwen2::Weights)
}

/// Bytes as lowercase hexadecimal.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
