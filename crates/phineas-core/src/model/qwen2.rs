//! The Qwen2 forward pass.
//!
//! It follows `modeling_qwen2.py` in Hugging Face Transformers, for one [`Input`]
//! at a time and without a key-value cache. There are two deliberate differences,
//! both of which only reduce rounding error:
//!
//! - RMSNorm adds up squares in f64.
//! - Rotary angles are computed in f64 and rounded once.
//!
//! candle's fast softmax and rotary embedding cannot be differentiated, so
//! [`Mode::Gradients`] uses the same formulas written with basic operations.

use std::collections::HashMap;

use candle_core::backend::BackendStorage;
use candle_core::{
    CpuStorage, CudaStorage, CustomOp1, D, DType, Device, Layout, Shape, Storage, Tensor, Var,
};

use super::config::ModelConfig;
use super::input::Input;

type Result<T> = candle_core::Result<T>;

/// Looks up weights by name and checks their shape.
pub(super) struct Weights(pub(super) HashMap<String, Tensor>);

impl Weights {
    fn take(&mut self, name: &str, shape: &[usize]) -> Result<Tensor> {
        let Some(tensor) = self.0.remove(name) else {
            candle_core::bail!("tensor `{name}` is missing");
        };
        if tensor.dims() != shape {
            candle_core::bail!(
                "tensor `{name}` has shape {:?}, expected {shape:?}",
                tensor.dims()
            );
        }
        Ok(tensor)
    }
}

/// Whether the forward pass must be differentiable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// Use candle's fast kernels.
    Fast,
    /// Use only operations that candle can differentiate.
    Gradients,
}

/// `x · weight`, where only `x` needs a gradient. The values and the gradient of `x` are
/// those of [`Tensor::matmul`], which would also work out a gradient for `weight` and keep
/// it. For every weight together, that takes more memory than the model itself.
struct MatmulFixed {
    weight: Tensor,
}

impl MatmulFixed {
    /// Shape of the result, and the sizes that candle's kernels take.
    #[allow(clippy::type_complexity, reason = "candle's kernels take this tuple")]
    fn sizes(&self, x: &Layout) -> Result<(Shape, (usize, usize, usize, usize))> {
        let ((rows, inner), (inner_too, columns)) = (x.shape().dims2()?, self.weight.dims2()?);
        if inner != inner_too {
            candle_core::bail!("cannot multiply {inner} columns by {inner_too} rows");
        }
        Ok(((rows, columns).into(), (1, rows, columns, inner)))
    }
}

impl CustomOp1 for MatmulFixed {
    fn name(&self) -> &'static str {
        "matmul-fixed"
    }

    fn cpu_fwd(&self, x: &CpuStorage, layout: &Layout) -> Result<(CpuStorage, Shape)> {
        let (shape, sizes) = self.sizes(layout)?;
        let (weight, to) = self.weight.storage_and_layout();
        let Storage::Cpu(weight) = &*weight else {
            candle_core::bail!("the weight is on another device");
        };
        Ok((x.matmul(weight, sizes, layout, to)?, shape))
    }

    fn cuda_fwd(&self, x: &CudaStorage, layout: &Layout) -> Result<(CudaStorage, Shape)> {
        let (shape, sizes) = self.sizes(layout)?;
        let (weight, to) = self.weight.storage_and_layout();
        let Storage::Cuda(weight) = &*weight else {
            candle_core::bail!("the weight is on another device");
        };
        Ok((x.matmul(weight, sizes, layout, to)?, shape))
    }

    fn bwd(&self, _x: &Tensor, _result: &Tensor, gradient: &Tensor) -> Result<Option<Tensor>> {
        gradient.matmul(&self.weight.t()?).map(Some)
    }
}

/// `x · weight`, both with two dimensions.
fn multiply(x: &Tensor, weight: &Tensor, mode: Mode) -> Result<Tensor> {
    match mode {
        Mode::Fast => x.matmul(weight),
        Mode::Gradients => x.apply_op1(MatmulFixed {
            weight: weight.clone(),
        }),
    }
}

struct Linear {
    /// `[inputs, outputs]`, a transposed view of the stored matrix.
    weight: Tensor,
    bias: Option<Tensor>,
}

impl Linear {
    fn load(
        weights: &mut Weights,
        name: &str,
        inputs: usize,
        outputs: usize,
        bias: bool,
    ) -> Result<Self> {
        Ok(Self {
            weight: weights
                .take(&format!("{name}.weight"), &[outputs, inputs])?
                .t()?,
            bias: if bias {
                Some(weights.take(&format!("{name}.bias"), &[outputs])?)
            } else {
                None
            },
        })
    }

    fn forward(&self, x: &Tensor, mode: Mode) -> Result<Tensor> {
        let x = multiply(x, &self.weight, mode)?;
        match &self.bias {
            Some(bias) => x.broadcast_add(bias),
            None => Ok(x),
        }
    }
}

struct RmsNorm {
    weight: Tensor,
    eps: f64,
}

impl RmsNorm {
    fn load(weights: &mut Weights, name: &str, config: &ModelConfig) -> Result<Self> {
        Ok(Self {
            weight: weights.take(&format!("{name}.weight"), &[config.hidden_size])?,
            eps: config.rms_norm_eps,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let mean_square = x.to_dtype(DType::F64)?.sqr()?.mean_keepdim(D::Minus1)?;
        let scale = (mean_square + self.eps)?
            .sqrt()?
            .recip()?
            .to_dtype(x.dtype())?;
        x.broadcast_mul(&scale)?.broadcast_mul(&self.weight)
    }
}

/// Cosines and sines for the position of each row, each `[tokens, head / 2]`.
struct Rotary {
    cos: Tensor,
    sin: Tensor,
}

impl Rotary {
    fn new(config: &ModelConfig, positions: &[usize], device: &Device) -> Result<Self> {
        let half = config.head_size() / 2;
        let angles: Vec<f64> = positions
            .iter()
            .flat_map(|&position| {
                (0..half).map(move |i| {
                    let exponent = i as f64 / half as f64;
                    position as f64 / config.rope_theta.powf(exponent)
                })
            })
            .collect();
        let table = |f: fn(f64) -> f64| {
            let values: Vec<f32> = angles.iter().map(|&angle| f(angle) as f32).collect();
            Tensor::from_vec(values, (positions.len(), half), device)
        };
        Ok(Self {
            cos: table(f64::cos)?,
            sin: table(f64::sin)?,
        })
    }

    /// Rotate `[heads, tokens, head size]`.
    fn apply(&self, x: &Tensor, mode: Mode) -> Result<Tensor> {
        let rope = match mode {
            Mode::Fast => candle_nn::rotary_emb::rope,
            Mode::Gradients => candle_nn::rotary_emb::rope_slow,
        };
        rope(&x.unsqueeze(0)?.contiguous()?, &self.cos, &self.sin)?.squeeze(0)
    }
}

/// Softmax over the last dimension.
fn softmax(x: &Tensor, mode: Mode) -> Result<Tensor> {
    match mode {
        Mode::Fast => candle_nn::ops::softmax_last_dim(x),
        Mode::Gradients => {
            // Subtracting a constant changes nothing, so no gradient goes through it.
            let largest = x.max_keepdim(D::Minus1)?.detach();
            let exp = x.broadcast_sub(&largest)?.exp()?;
            exp.broadcast_div(&exp.sum_keepdim(D::Minus1)?)
        }
    }
}

/// Log of the softmax over the last dimension, differentiable.
fn log_softmax(x: &Tensor) -> Result<Tensor> {
    let x = x.broadcast_sub(&x.max_keepdim(D::Minus1)?.detach())?;
    x.broadcast_sub(&x.exp()?.sum_keepdim(D::Minus1)?.log()?)
}

struct Attention {
    query: Linear,
    key: Linear,
    value: Linear,
    output: Linear,
    heads: usize,
    key_value_heads: usize,
    head_size: usize,
}

impl Attention {
    fn load(weights: &mut Weights, name: &str, config: &ModelConfig) -> Result<Self> {
        let hidden = config.hidden_size;
        let shared = config.key_value_heads * config.head_size();
        let mut linear = |part: &str, inputs, outputs, bias| {
            Linear::load(weights, &format!("{name}.{part}"), inputs, outputs, bias)
        };
        Ok(Self {
            query: linear("q_proj", hidden, hidden, true)?,
            key: linear("k_proj", hidden, shared, true)?,
            value: linear("v_proj", hidden, shared, true)?,
            output: linear("o_proj", hidden, hidden, false)?,
            heads: config.heads,
            key_value_heads: config.key_value_heads,
            head_size: config.head_size(),
        })
    }

    /// `[tokens, hidden]` to `[tokens, hidden]`. `mask` is 0 where a token may
    /// look and minus infinity where it may not.
    fn forward(&self, x: &Tensor, rotary: &Rotary, mask: &Tensor, mode: Mode) -> Result<Tensor> {
        let tokens = x.dim(0)?;
        let split =
            |x: Tensor, heads: usize| x.reshape((tokens, heads, self.head_size))?.transpose(0, 1);
        let query = rotary.apply(&split(self.query.forward(x, mode)?, self.heads)?, mode)?;
        let key = rotary.apply(
            &split(self.key.forward(x, mode)?, self.key_value_heads)?,
            mode,
        )?;
        let value = split(self.value.forward(x, mode)?, self.key_value_heads)?;

        // Each key and value head serves several neighbouring query heads.
        let share = |x: Tensor| {
            let copies = self.heads / self.key_value_heads;
            x.unsqueeze(1)?
                .expand((self.key_value_heads, copies, tokens, self.head_size))?
                .reshape((self.heads, tokens, self.head_size))
        };
        let (key, value) = (share(key)?, share(value)?);

        let scale = 1.0 / (self.head_size as f64).sqrt();
        let scores = (query.matmul(&key.transpose(1, 2)?)? * scale)?.broadcast_add(mask)?;
        let mixed = softmax(&scores, mode)?.matmul(&value)?;
        let joined = mixed
            .transpose(0, 1)?
            .reshape((tokens, self.heads * self.head_size))?;
        self.output.forward(&joined, mode)
    }
}

struct Mlp {
    gate: Linear,
    up: Linear,
    down: Linear,
}

impl Mlp {
    fn load(weights: &mut Weights, name: &str, config: &ModelConfig) -> Result<Self> {
        let (hidden, neurons) = (config.hidden_size, config.neurons_per_layer);
        let mut linear = |part: &str, inputs, outputs| {
            Linear::load(weights, &format!("{name}.{part}"), inputs, outputs, false)
        };
        Ok(Self {
            gate: linear("gate_proj", hidden, neurons)?,
            up: linear("up_proj", hidden, neurons)?,
            down: linear("down_proj", neurons, hidden)?,
        })
    }

    /// The neurons: the value entering `down_proj`, `[tokens, neurons]`.
    fn neurons(&self, x: &Tensor, mode: Mode) -> Result<Tensor> {
        self.gate.forward(x, mode)?.silu()? * self.up.forward(x, mode)?
    }
}

struct Layer {
    attention_norm: RmsNorm,
    attention: Attention,
    mlp_norm: RmsNorm,
    mlp: Mlp,
}

/// The network without its tokenizer.
pub(super) struct Qwen2 {
    /// `[vocabulary, hidden]`, also used to turn hidden states into logits.
    embedding: Tensor,
    layers: Vec<Layer>,
    norm: RmsNorm,
    config: ModelConfig,
}

impl Qwen2 {
    pub(super) fn load(config: &ModelConfig, mut weights: Weights) -> Result<Self> {
        let w = &mut weights;
        let embedding = w.take(
            "model.embed_tokens.weight",
            &[config.vocab_size, config.hidden_size],
        )?;
        let layers = (0..config.layers)
            .map(|i| {
                let name = format!("model.layers.{i}");
                Ok(Layer {
                    attention_norm: RmsNorm::load(w, &format!("{name}.input_layernorm"), config)?,
                    attention: Attention::load(w, &format!("{name}.self_attn"), config)?,
                    mlp_norm: RmsNorm::load(
                        w,
                        &format!("{name}.post_attention_layernorm"),
                        config,
                    )?,
                    mlp: Mlp::load(w, &format!("{name}.mlp"), config)?,
                })
            })
            .collect::<Result<_>>()?;
        let norm = RmsNorm::load(w, "model.norm", config)?;
        // A leftover tensor means the file is not the model we think it is.
        if let Some(name) = weights.0.keys().min() {
            candle_core::bail!("unexpected tensor `{name}`");
        }
        Ok(Self {
            embedding,
            layers,
            norm,
            config: config.clone(),
        })
    }

    /// Run every layer and return the final hidden states, `[tokens, hidden]`.
    ///
    /// The neurons of each layer go through `edit`, and the model carries on with
    /// whatever it returns.
    pub(super) fn hidden_states<E: From<candle_core::Error>>(
        &self,
        input: &Input,
        mode: Mode,
        mut edit: impl FnMut(usize, Tensor) -> std::result::Result<Tensor, E>,
    ) -> std::result::Result<Tensor, E> {
        let device = self.embedding.device();
        let rotary = Rotary::new(&self.config, input.positions(), device)?;
        let mask = attention_mask(input, device)?;
        let mut x = self
            .embedding
            .embedding(&Tensor::new(input.ids(), device)?)?;
        for (i, layer) in self.layers.iter().enumerate() {
            let normed = layer.attention_norm.forward(&x)?;
            x = (x + layer.attention.forward(&normed, &rotary, &mask, mode)?)?;
            let neurons = layer.mlp.neurons(&layer.mlp_norm.forward(&x)?, mode)?;
            let neurons = edit(i, neurons)?;
            x = (x + layer.mlp.down.forward(&neurons, mode)?)?;
        }
        Ok(self.norm.forward(&x)?)
    }

    /// Turn hidden states into logits, `[tokens, vocabulary]`.
    pub(super) fn logits(&self, hidden: &Tensor) -> Result<Tensor> {
        hidden.matmul(&self.embedding.t()?)
    }

    /// The length of each neuron's `down_proj` column, layer by layer: how much the
    /// neuron writes to the hidden state for each unit of its value.
    pub(super) fn output_lengths(&self) -> Result<Vec<f32>> {
        let mut lengths = Vec::with_capacity(self.config.layers * self.config.neurons_per_layer);
        for layer in &self.layers {
            // `weight` is `[neurons, hidden]`.
            let weight = layer.mlp.down.weight.to_dtype(DType::F64)?;
            let layer = weight.sqr()?.sum(1)?.sqrt()?.to_dtype(DType::F32)?;
            lengths.extend(layer.to_vec1::<f32>()?);
        }
        Ok(lengths)
    }

    /// The neurons of every layer and the gradient, with respect to each of them,
    /// of the summed log-probability of `tokens` at `rows`. Each pair of tensors is
    /// `[tokens, neurons]`.
    pub(super) fn gradients(
        &self,
        input: &Input,
        rows: &Tensor,
        tokens: &Tensor,
    ) -> Result<Vec<(Tensor, Tensor)>> {
        // Adding a variable that is 0 leaves the neurons unchanged, and its gradient
        // is theirs. candle keeps gradients only for variables.
        let mut layers = Vec::with_capacity(self.layers.len());
        let hidden = self.hidden_states(input, Mode::Gradients, |_, neurons| {
            let shift = Var::zeros(neurons.shape(), neurons.dtype(), neurons.device())?;
            let shifted = (&neurons + shift.as_tensor())?;
            layers.push((neurons.detach(), shift));
            Ok::<_, candle_core::Error>(shifted)
        })?;
        let hidden = hidden.index_select(rows, 0)?;
        let logits = multiply(&hidden, &self.embedding.t()?, Mode::Gradients)?;
        let log_probabilities = log_softmax(&logits)?;
        let total = log_probabilities
            .gather(&tokens.unsqueeze(1)?, 1)?
            .sum_all()?;
        let mut gradients = total.backward()?;
        layers
            .into_iter()
            .map(|(neurons, shift)| match gradients.remove(&shift) {
                Some(gradient) => Ok((neurons, gradient)),
                None => candle_core::bail!("a layer has no gradient"),
            })
            .collect()
    }
}

/// `[tokens, tokens]`: 0 where the row's token may look at the column's token, and
/// minus infinity where it may not.
fn attention_mask(input: &Input, device: &Device) -> Result<Tensor> {
    let tokens = input.ids().len();
    let values: Vec<f32> = (0..tokens * tokens)
        .map(|i| {
            if input.may_attend(i / tokens, i % tokens) {
                0.0
            } else {
                f32::NEG_INFINITY
            }
        })
        .collect();
    Tensor::from_vec(values, (tokens, tokens), device)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compare with the formula worked out in f64, on inputs with one huge value
    /// like those Qwen has at position 0.
    #[test]
    fn rms_norm_is_accurate_with_outliers() {
        let size = 896;
        let x = Tensor::randn(0f32, 1f32, (20, size), &Device::Cpu).unwrap();
        let mut rows = x.to_vec2::<f32>().unwrap();
        for (i, row) in rows.iter_mut().enumerate() {
            row[i] = 1500.0;
        }
        let weight: Vec<f32> = (0..size).map(|i| 0.5 + i as f32 / 1000.0).collect();
        let norm = RmsNorm {
            weight: Tensor::new(weight.as_slice(), &Device::Cpu).unwrap(),
            eps: 1e-6,
        };
        let input = Tensor::new(rows.clone(), &Device::Cpu).unwrap();
        let output = norm.forward(&input).unwrap().to_vec2::<f32>().unwrap();
        for (row, out) in rows.iter().zip(&output) {
            let sum: f64 = row.iter().map(|&v| f64::from(v).powi(2)).sum();
            let scale = 1.0 / (sum / size as f64 + 1e-6).sqrt();
            for ((&v, &w), &o) in row.iter().zip(&weight).zip(out) {
                let exact = f64::from(v) * scale * f64::from(w);
                // Three roundings, each at most half of f32's epsilon.
                let allowed = exact.abs() * 1.5 * f64::from(f32::EPSILON);
                assert!((f64::from(o) - exact).abs() <= allowed * 1.001);
            }
        }
    }

    /// Only the gradient of the weight is left out, and nothing else changes by a bit.
    #[test]
    fn fixed_matmul_leaves_out_only_the_gradient_of_the_weight() {
        let numbers = |rows: usize, columns: usize, step: f32| {
            let values = (0..rows * columns).map(|i| (i as f32 * step).sin());
            Tensor::from_iter(values, &Device::Cpu)
                .and_then(|t| t.reshape((rows, columns)))
                .unwrap()
        };
        // A transposed view, like every weight in the model.
        let stored = numbers(20, 33, 1.3);
        let weight = stored.t().unwrap();
        let x = Var::from_tensor(&numbers(40, 40, 0.7)).unwrap();
        let part = x.narrow(0, 3, 7).unwrap().narrow(1, 5, 33).unwrap();
        let turned = x.t().unwrap().narrow(0, 2, 7).unwrap();
        let views = [part, turned.narrow(1, 4, 33).unwrap()];
        let bits = |t: &Tensor| {
            let values = t.flatten_all().unwrap().to_vec1::<f32>().unwrap();
            values.into_iter().map(f32::to_bits).collect::<Vec<_>>()
        };
        let run = |view: &Tensor, mode| {
            let product = multiply(view, &weight, mode).unwrap();
            let total = product.sqr().unwrap().sum_all().unwrap();
            let gradients = total.backward().unwrap();
            let kept = gradients.get(&weight).is_some();
            (bits(&product), bits(gradients.get(&x).unwrap()), kept)
        };
        for view in &views {
            let (product, gradient, kept) = run(view, Mode::Fast);
            assert!(kept, "candle no longer keeps it, so MatmulFixed can go");
            assert_eq!(run(view, Mode::Gradients), (product, gradient, false));
            assert!(multiply(view, &stored, Mode::Gradients).is_err());
        }
    }

    #[test]
    fn mask_hides_only_later_tokens() {
        let inf = f32::NEG_INFINITY;
        assert_eq!(
            attention_mask(&Input::single(&[0; 3]), &Device::Cpu)
                .unwrap()
                .to_vec2::<f32>()
                .unwrap(),
            [[0.0, inf, inf], [0.0, 0.0, inf], [0.0, 0.0, 0.0]]
        );
    }
}
