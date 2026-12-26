//! The Qwen2 forward pass.
//!
//! It follows `modeling_qwen2.py` in Hugging Face Transformers, for one prompt
//! at a time and without a key-value cache. There are two deliberate differences,
//! both of which only reduce rounding error:
//!
//! - RMSNorm adds up squares in f64.
//! - Rotary angles are computed in f64 and rounded once.

use std::collections::HashMap;

use candle_core::{D, DType, Device, Tensor};

use super::config::ModelConfig;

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

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let x = x.matmul(&self.weight)?;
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

/// Cosines and sines for the positions of one prompt, each `[tokens, head / 2]`.
struct Rotary {
    cos: Tensor,
    sin: Tensor,
}

impl Rotary {
    fn new(config: &ModelConfig, tokens: usize, device: &Device) -> Result<Self> {
        let half = config.head_size() / 2;
        let angles: Vec<f64> = (0..tokens)
            .flat_map(|position| {
                (0..half).map(move |i| {
                    let exponent = i as f64 / half as f64;
                    position as f64 / config.rope_theta.powf(exponent)
                })
            })
            .collect();
        let table = |f: fn(f64) -> f64| {
            let values: Vec<f32> = angles.iter().map(|&angle| f(angle) as f32).collect();
            Tensor::from_vec(values, (tokens, half), device)
        };
        Ok(Self {
            cos: table(f64::cos)?,
            sin: table(f64::sin)?,
        })
    }

    /// Rotate `[heads, tokens, head size]`.
    fn apply(&self, x: &Tensor) -> Result<Tensor> {
        candle_nn::rotary_emb::rope(&x.unsqueeze(0)?.contiguous()?, &self.cos, &self.sin)?
            .squeeze(0)
    }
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
    fn forward(&self, x: &Tensor, rotary: &Rotary, mask: &Tensor) -> Result<Tensor> {
        let tokens = x.dim(0)?;
        let split =
            |x: Tensor, heads: usize| x.reshape((tokens, heads, self.head_size))?.transpose(0, 1);
        let query = rotary.apply(&split(self.query.forward(x)?, self.heads)?)?;
        let key = rotary.apply(&split(self.key.forward(x)?, self.key_value_heads)?)?;
        let value = split(self.value.forward(x)?, self.key_value_heads)?;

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
        let mixed = candle_nn::ops::softmax_last_dim(&scores)?.matmul(&value)?;
        let joined = mixed
            .transpose(0, 1)?
            .reshape((tokens, self.heads * self.head_size))?;
        self.output.forward(&joined)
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
    fn neurons(&self, x: &Tensor) -> Result<Tensor> {
        self.gate.forward(x)?.silu()? * self.up.forward(x)?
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

    /// Run every layer, passing the neurons of each one to `observe`, and return
    /// the final hidden states, `[tokens, hidden]`.
    pub(super) fn hidden_states<E: From<candle_core::Error>>(
        &self,
        ids: &[u32],
        mut observe: impl FnMut(usize, &Tensor) -> std::result::Result<(), E>,
    ) -> std::result::Result<Tensor, E> {
        let device = self.embedding.device();
        let tokens = ids.len();
        let rotary = Rotary::new(&self.config, tokens, device)?;
        let mask = causal_mask(tokens, device)?;
        let mut x = self.embedding.embedding(&Tensor::new(ids, device)?)?;
        for (i, layer) in self.layers.iter().enumerate() {
            let normed = layer.attention_norm.forward(&x)?;
            x = (x + layer.attention.forward(&normed, &rotary, &mask)?)?;
            let neurons = layer.mlp.neurons(&layer.mlp_norm.forward(&x)?)?;
            // An ablation will replace values in `neurons` here.
            observe(i, &neurons)?;
            x = (x + layer.mlp.down.forward(&neurons)?)?;
        }
        Ok(self.norm.forward(&x)?)
    }

    /// Turn hidden states into logits, `[tokens, vocabulary]`.
    pub(super) fn logits(&self, hidden: &Tensor) -> Result<Tensor> {
        hidden.matmul(&self.embedding.t()?)
    }
}

/// `[tokens, tokens]`: 0 on and below the diagonal, minus infinity above it.
fn causal_mask(tokens: usize, device: &Device) -> Result<Tensor> {
    let values: Vec<f32> = (0..tokens * tokens)
        .map(|i| {
            if i % tokens > i / tokens {
                f32::NEG_INFINITY
            } else {
                0.0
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

    #[test]
    fn causal_mask_hides_only_later_tokens() {
        let inf = f32::NEG_INFINITY;
        assert_eq!(
            causal_mask(3, &Device::Cpu)
                .unwrap()
                .to_vec2::<f32>()
                .unwrap(),
            [[0.0, inf, inf], [0.0, 0.0, inf], [0.0, 0.0, 0.0]]
        );
    }
}
