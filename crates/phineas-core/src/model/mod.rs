//! Loading and running the language model.
//!
//! Only the Qwen2 architecture is supported, in f32. How closely it must match the
//! official Hugging Face implementation is set out in `docs/METHODS.md`.

mod config;
mod files;
mod input;
mod qwen2;

use candle_core::safetensors::BufferedSafetensors;
use candle_core::{DType, Tensor};
use sha2::{Digest, Sha256};
use tokenizers::Tokenizer;

pub use config::ModelConfig;
pub use files::{DownloadProgress, HubModel, ModelFiles, OnDownload};
pub use input::Input;

pub use crate::device::{Device, DeviceKind, Gpu};

use crate::ablation::Ablation;
use crate::{Error, Result};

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

/// The MLP neurons of one layer, for every token of one run.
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

/// What the network computed at every token, before it is turned into logits.
#[derive(Debug, Clone)]
pub struct HiddenStates(Tensor);

/// A token whose log-probability is wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// The row that predicts the token, which is the row just before it.
    pub row: usize,
    /// The token id.
    pub token: u32,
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
    /// Load a model on the CPU, converting its weights to f32.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedModel`] if the model cannot be run,
    /// [`Error::InvalidModel`] if a file is damaged or does not fit the
    /// configuration, and [`Error::MissingFile`] or [`Error::Io`] if a file
    /// cannot be read.
    pub fn load(files: &ModelFiles) -> Result<Self> {
        Self::load_on(files, Device::cpu())
    }

    /// Like [`Self::load`], on a device of your choice.
    ///
    /// # Errors
    ///
    /// The same as [`Self::load`], and [`Error::GpuMemory`] if the model does not fit
    /// on the GPU.
    pub fn load_on(files: &ModelFiles, device: Device) -> Result<Self> {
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
        let invalid = |e: candle_core::Error| match e.into() {
            Error::Tensor(e) => Error::InvalidModel {
                path: files.weights.clone(),
                reason: e.to_string(),
            },
            other => other,
        };
        let network = load_weights(bytes, &device.tensors)
            .and_then(|weights| qwen2::Qwen2::load(&config, weights))
            .map_err(invalid)?;
        let model = Self {
            config,
            tokenizer,
            network,
            device,
            origin: files.origin.clone(),
            weights_sha256,
        };
        if model.device.gpu().is_some() {
            // candle loads each GPU kernel when it is first used. If two threads do that
            // at the same moment, it can unload one that is still running. So load those
            // that ordinary runs use now, while no other thread has the model.
            model.run_with_logits(&[0], |_| Ok(()))?;
        }
        Ok(model)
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

    /// The device the model runs on.
    pub fn device(&self) -> &Device {
        &self.device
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

    /// Turn one token id back into text. A token that holds only part of a
    /// character gives the replacement character.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if the tokenizer rejects the id.
    pub fn token_text(&self, id: u32) -> Result<String> {
        self.tokenizer
            .decode(&[id], false)
            .map_err(|e| Error::InvalidInput {
                reason: format!("the tokenizer failed: {e}"),
            })
    }

    /// How much each neuron writes to the hidden state for each unit of its value:
    /// the length of its `down_proj` column. All neurons of layer 0 come first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Tensor`] if the calculation fails.
    pub fn output_lengths(&self) -> Result<Vec<f32>> {
        Ok(self.network.output_lengths()?)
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
        self.run_input(&Input::single(ids), None, observe).map(drop)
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
        let hidden = self.run_input(&Input::single(ids), None, observe)?;
        Ok(self.network.logits(&hidden.0)?.flatten_all()?.to_vec1()?)
    }

    /// Run the model on one prompt or several packed together, switching neurons
    /// off if `ablation` is given.
    ///
    /// `observe` gets the neurons of each layer as the network computed them, before
    /// this layer's own ablation. Ablations in earlier layers have already had their
    /// effect.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] as described at [`Self::check_input`] or if
    /// the ablation is for a model of another shape, and any error that `observe`
    /// returns.
    pub fn run_input(
        &self,
        input: &Input,
        ablation: Option<&Ablation>,
        mut observe: impl FnMut(LayerNeurons<'_>) -> Result<()>,
    ) -> Result<HiddenStates> {
        self.check_input(input.ids())?;
        let width = self.config.neurons_per_layer;
        if let Some(ablation) = ablation {
            ablation.check_shape(self.config.layers, width)?;
        }
        let edit = |layer, neurons: Tensor| {
            let mut values = neurons.flatten_all()?.to_vec1::<f32>()?;
            observe(LayerNeurons {
                layer,
                neurons: width,
                values: &values,
            })?;
            match ablation {
                Some(ablation) if ablation.touches(layer) => {
                    ablation.apply(layer, input.positions(), &mut values);
                    Ok(Tensor::from_vec(values, neurons.shape(), neurons.device())?)
                }
                _ => Ok(neurons),
            }
        };
        let hidden = self
            .network
            .hidden_states(input, qwen2::Mode::Fast, edit)
            .map_err(|e: Error| e)?;
        Ok(HiddenStates(hidden))
    }

    /// The logits at the given rows: every vocabulary entry for the first row, then
    /// for the second, and so on.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if a row does not exist.
    pub fn logits(&self, hidden: &HiddenStates, rows: &[usize]) -> Result<Vec<f32>> {
        let rows = self.row_ids(hidden.0.dim(0)?, rows.iter().copied())?;
        let hidden = hidden.0.index_select(&rows, 0)?;
        Ok(self.network.logits(&hidden)?.flatten_all()?.to_vec1()?)
    }

    /// Run the model and work out, for every neuron at every token, the gradient of
    /// the summed log-probability of `targets`. `observe` gets each layer in order,
    /// with its neurons and then their gradients in the same arrangement.
    ///
    /// In a packed run, a row in one ending is affected only by the targets in that
    /// ending, so one call gives the same gradients there as a call for each prompt.
    ///
    /// This keeps every step of the run in memory, so it needs more than
    /// [`Self::run_input`], and more for longer inputs. `docs/GPU.md` has measurements.
    /// On a GPU, call it from one thread at a time.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] as described at [`Self::check_input`] or if a
    /// target does not exist, [`Error::NotFinite`] if a gradient is infinite or
    /// undefined, and any error that `observe` returns.
    pub fn neuron_gradients(
        &self,
        input: &Input,
        targets: &[Target],
        mut observe: impl FnMut(LayerNeurons<'_>, &[f32]) -> Result<()>,
    ) -> Result<()> {
        self.check_input(input.ids())?;
        let tokens: Vec<u32> = targets.iter().map(|t| t.token).collect();
        self.check_input(&tokens)?;
        let rows = self.row_ids(input.ids().len(), targets.iter().map(|t| t.row))?;
        let tokens = Tensor::new(tokens.as_slice(), &self.device.tensors)?;
        let layers = self.network.gradients(input, &rows, &tokens)?;
        for (layer, (neurons, gradients)) in layers.into_iter().enumerate() {
            let values = neurons.flatten_all()?.to_vec1::<f32>()?;
            let gradients = gradients.flatten_all()?.to_vec1::<f32>()?;
            if !gradients.iter().all(|g| g.is_finite()) {
                return Err(Error::NotFinite { layer });
            }
            let neurons = LayerNeurons {
                layer,
                neurons: self.config.neurons_per_layer,
                values: &values,
            };
            observe(neurons, &gradients)?;
        }
        Ok(())
    }

    fn row_ids(&self, count: usize, rows: impl Iterator<Item = usize>) -> Result<Tensor> {
        let rows = rows
            .map(|row| {
                u32::try_from(row)
                    .ok()
                    .filter(|_| row < count)
                    .ok_or_else(|| Error::InvalidInput {
                        reason: format!("row {row} is outside a run of {count} tokens"),
                    })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Tensor::new(rows.as_slice(), &self.device.tensors)?)
    }
}

fn load_weights(
    bytes: Vec<u8>,
    device: &candle_core::Device,
) -> candle_core::Result<qwen2::Weights> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Model {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tiny-qwen2");
        Model::load(&ModelFiles::from_dir(dir.as_ref()).unwrap()).unwrap()
    }

    /// Summed log-probability of `targets` after adding `step` to one value.
    fn objective(
        model: &Model,
        input: &Input,
        targets: &[Target],
        (layer, at): (usize, usize),
        step: f32,
    ) -> f64 {
        let edit = |l, neurons: Tensor| {
            if l != layer {
                return Ok::<_, Error>(neurons);
            }
            let mut values = neurons.flatten_all()?.to_vec1::<f32>()?;
            values[at] += step;
            Ok(Tensor::from_vec(values, neurons.shape(), neurons.device())?)
        };
        let hidden = model.network.hidden_states(input, qwen2::Mode::Fast, edit);
        let hidden = HiddenStates(hidden.unwrap());
        let one = |t: &Target| {
            let row = model.logits(&hidden, &[t.row]).unwrap();
            let total: f64 = row.iter().map(|&v| f64::from(v).exp()).sum();
            f64::from(row[t.token as usize]) - total.ln()
        };
        targets.iter().map(one).sum()
    }

    /// Gradients must match the change seen when a value is nudged, in every layer.
    #[test]
    fn gradients_match_small_changes() {
        let model = model();
        let input = Input::packed(&[5, 9, 200, 31], &[vec![7, 40, 12], vec![100, 3]]);
        let targets = [(4, 40), (5, 12), (7, 3)].map(|(row, token)| Target { row, token });
        let mut layers = Vec::new();
        let mut values = Vec::new();
        model
            .neuron_gradients(&input, &targets, |neurons, gradients| {
                values.push(neurons.values.to_vec());
                layers.push(gradients.to_vec());
                Ok(())
            })
            .unwrap();
        assert_eq!(layers.len(), 3);

        // The neurons themselves are those of an ordinary run, up to rounding.
        model
            .run_input(&input, None, |neurons| {
                for (a, b) in neurons.values.iter().zip(&values[neurons.layer]) {
                    assert!((a - b).abs() < 1e-4, "{a} {b}");
                }
                Ok(())
            })
            .unwrap();

        let step = 0.01;
        for (layer, gradients) in layers.iter().enumerate() {
            assert!(gradients.iter().any(|g| g.abs() > 0.01), "layer {layer}");
            for at in (0..gradients.len()).step_by(7) {
                let change = objective(&model, &input, &targets, (layer, at), step)
                    - objective(&model, &input, &targets, (layer, at), -step);
                let slope = change / (2.0 * f64::from(step));
                let gradient = f64::from(gradients[at]);
                assert!(
                    (slope - gradient).abs() < 2e-3 + 0.01 * gradient.abs(),
                    "layer {layer}, value {at}: nudging gives {slope}, gradient {gradient}"
                );
            }
        }
    }

    #[test]
    fn rows_and_targets_must_exist() {
        let model = model();
        let input = Input::single(&[1, 2, 3]);
        let hidden = model.run_input(&input, None, |_| Ok(())).unwrap();
        assert_eq!(model.logits(&hidden, &[2, 0]).unwrap().len(), 2 * 321);
        let refused = |r: Result<()>| assert!(matches!(r, Err(Error::InvalidInput { .. })));
        refused(model.logits(&hidden, &[3]).map(drop));
        for (row, token) in [(3, 0), (0, 321)] {
            let target = Target { row, token };
            refused(model.neuron_gradients(&input, &[target], |_, _| Ok(())));
        }
        refused(model.neuron_gradients(&input, &[], |_, _| Ok(())));
    }
}
