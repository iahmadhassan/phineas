//! Reading and checking a model's `config.json`.

use std::path::Path;

use serde::Deserialize;

use crate::{Error, Result};

/// The shape of a Qwen2 model, read from its `config.json`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ModelConfig {
    /// Number of tokens in the vocabulary.
    pub vocab_size: usize,
    /// Width of the residual stream.
    pub hidden_size: usize,
    /// Number of MLP neurons in each layer.
    pub neurons_per_layer: usize,
    /// Number of layers.
    pub layers: usize,
    /// Number of attention heads.
    pub heads: usize,
    /// Number of key and value heads, each shared by `heads / key_value_heads`
    /// attention heads.
    pub key_value_heads: usize,
    /// The longest input the model was built for, in tokens.
    pub max_positions: usize,
    /// Base of the rotary position embedding.
    pub rope_theta: f64,
    /// Added to the mean square in every RMSNorm.
    pub rms_norm_eps: f64,
}

/// `config.json` as written by Transformers 4 and 5.
#[derive(Deserialize)]
struct RawConfig {
    vocab_size: usize,
    hidden_size: usize,
    intermediate_size: usize,
    num_hidden_layers: usize,
    num_attention_heads: usize,
    num_key_value_heads: usize,
    max_position_embeddings: usize,
    rms_norm_eps: f64,
    hidden_act: String,
    #[serde(default)]
    tie_word_embeddings: bool,
    #[serde(default)]
    use_sliding_window: bool,
    head_dim: Option<usize>,
    layer_types: Option<Vec<String>>,
    /// Transformers 4.
    rope_theta: Option<f64>,
    /// Transformers 4, for stretched context lengths.
    rope_scaling: Option<serde_json::Value>,
    /// Transformers 5, replacing both of the above.
    rope_parameters: Option<RopeParameters>,
}

#[derive(Deserialize)]
struct RopeParameters {
    rope_theta: f64,
    rope_type: String,
}

impl ModelConfig {
    /// Read `config.json` and check that the model is one this library can run.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingFile`] if the file does not exist,
    /// [`Error::InvalidModel`] if it is damaged or inconsistent, and
    /// [`Error::UnsupportedModel`] if it describes a model that is not
    /// implemented.
    pub fn from_file(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| Error::io(path, e))?;
        Self::parse(&text, path)
    }

    fn parse(text: &str, path: &Path) -> Result<Self> {
        let invalid = |reason: String| Error::InvalidModel {
            path: path.to_path_buf(),
            reason,
        };
        let unsupported = |reason: &str| {
            Err(Error::UnsupportedModel {
                reason: reason.to_owned(),
            })
        };

        // Check the model type first, because other types have other fields.
        let json: serde_json::Value =
            serde_json::from_str(text).map_err(|e| invalid(e.to_string()))?;
        match json.get("model_type").and_then(|v| v.as_str()) {
            Some("qwen2") => {}
            Some(other) => return unsupported(&format!("model type `{other}`, only `qwen2`")),
            None => return Err(invalid("`model_type` is missing".to_owned())),
        }
        // Hugging Face lets every token see later ones if this field is present
        // and not true, even if it is null.
        if json.get("is_causal").is_some_and(|v| *v != true) {
            return unsupported("attention that is not causal (`is_causal`)");
        }
        let raw: RawConfig = serde_json::from_value(json).map_err(|e| invalid(e.to_string()))?;

        if raw.hidden_act != "silu" {
            return unsupported(&format!("activation function `{}`", raw.hidden_act));
        }
        if raw.use_sliding_window {
            return unsupported("sliding-window attention");
        }
        let mut layer_types = raw.layer_types.iter().flatten();
        if let Some(other) = layer_types.find(|t| *t != "full_attention") {
            return unsupported(&format!("layer type `{other}`"));
        }
        if !raw.tie_word_embeddings {
            return unsupported("separate output embeddings (`tie_word_embeddings` is false)");
        }
        if raw.rope_scaling.is_some_and(|v| !v.is_null()) {
            return unsupported("scaled rotary embeddings (`rope_scaling`)");
        }
        let rope_theta = match (raw.rope_parameters, raw.rope_theta) {
            (Some(rope), _) if rope.rope_type != "default" => {
                return unsupported(&format!("rotary embedding type `{}`", rope.rope_type));
            }
            (Some(rope), _) => rope.rope_theta,
            (None, Some(theta)) => theta,
            (None, None) => return Err(invalid("`rope_theta` is missing".to_owned())),
        };

        let sizes = [
            ("vocab_size", raw.vocab_size),
            ("hidden_size", raw.hidden_size),
            ("intermediate_size", raw.intermediate_size),
            ("num_hidden_layers", raw.num_hidden_layers),
            ("num_attention_heads", raw.num_attention_heads),
            ("num_key_value_heads", raw.num_key_value_heads),
            ("max_position_embeddings", raw.max_position_embeddings),
        ];
        if let Some((name, _)) = sizes.iter().find(|(_, size)| *size == 0) {
            return Err(invalid(format!("`{name}` is 0")));
        }
        if !raw.hidden_size.is_multiple_of(raw.num_attention_heads)
            || !raw
                .num_attention_heads
                .is_multiple_of(raw.num_key_value_heads)
        {
            return Err(invalid("the head counts do not divide evenly".to_owned()));
        }
        let head_size = raw.hidden_size / raw.num_attention_heads;
        if !head_size.is_multiple_of(2) {
            return Err(invalid(format!("the head size, {head_size}, is odd")));
        }
        if raw.head_dim.is_some_and(|size| size != head_size) {
            return unsupported("a `head_dim` other than hidden size / heads");
        }

        Ok(Self {
            vocab_size: raw.vocab_size,
            hidden_size: raw.hidden_size,
            neurons_per_layer: raw.intermediate_size,
            layers: raw.num_hidden_layers,
            heads: raw.num_attention_heads,
            key_value_heads: raw.num_key_value_heads,
            max_positions: raw.max_position_embeddings,
            rope_theta,
            rms_norm_eps: raw.rms_norm_eps,
        })
    }

    /// Size of one attention head.
    pub(crate) fn head_size(&self) -> usize {
        self.hidden_size / self.heads
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// The published config of Qwen2.5-0.5B, without fields we do not read.
    fn qwen() -> Value {
        json!({
            "model_type": "qwen2", "hidden_act": "silu", "hidden_size": 896,
            "intermediate_size": 4864, "max_position_embeddings": 32768,
            "num_attention_heads": 14, "num_hidden_layers": 24,
            "num_key_value_heads": 2, "rms_norm_eps": 1e-6, "rope_theta": 1000000.0,
            "tie_word_embeddings": true, "use_sliding_window": false, "vocab_size": 151936
        })
    }

    fn parse_with(changes: Value) -> Result<ModelConfig> {
        let mut config = qwen();
        for (key, value) in changes.as_object().unwrap() {
            config[key] = value.clone();
        }
        ModelConfig::parse(&config.to_string(), Path::new("config.json"))
    }

    #[test]
    fn reads_counts_from_the_file() {
        let config = parse_with(json!({})).unwrap();
        assert_eq!(config.layers * config.neurons_per_layer, 116_736);
        assert_eq!(config.head_size(), 64);
        let other = parse_with(json!({"num_hidden_layers": 7, "intermediate_size": 11})).unwrap();
        assert_eq!((other.layers, other.neurons_per_layer), (7, 11));
    }

    #[test]
    fn reads_the_rope_base_in_both_formats() {
        let new = json!({"rope_theta": null,
            "rope_parameters": {"rope_type": "default", "rope_theta": 5000.0}});
        assert_eq!(parse_with(new).unwrap().rope_theta, 5000.0);
        assert_eq!(parse_with(json!({})).unwrap().rope_theta, 1_000_000.0);
        let missing = parse_with(json!({"rope_theta": null}));
        assert!(matches!(missing, Err(Error::InvalidModel { .. })));
    }

    #[test]
    fn accepts_optional_fields_that_change_nothing() {
        for change in [
            json!({"is_causal": true, "layer_types": ["full_attention", "full_attention"]}),
            json!({"layer_types": null}),
        ] {
            assert_eq!(parse_with(change).unwrap(), parse_with(json!({})).unwrap());
        }
    }

    #[test]
    fn rejects_models_it_cannot_run() {
        for change in [
            json!({"model_type": "llama"}),
            json!({"hidden_act": "gelu"}),
            json!({"use_sliding_window": true}),
            json!({"tie_word_embeddings": false}),
            json!({"rope_scaling": {"type": "yarn", "factor": 4.0}}),
            json!({"rope_parameters": {"rope_type": "yarn", "rope_theta": 1e6}}),
            json!({"head_dim": 32}),
            json!({"is_causal": false}),
            json!({"is_causal": null}),
            json!({"layer_types": ["full_attention", "sliding_attention"]}),
        ] {
            let result = parse_with(change.clone());
            assert!(
                matches!(result, Err(Error::UnsupportedModel { .. })),
                "{change}: {result:?}"
            );
        }
    }

    #[test]
    fn rejects_damaged_configs() {
        for change in [
            json!({"num_hidden_layers": 0}),
            json!({"num_attention_heads": 13}),
            json!({"num_key_value_heads": 3}),
            json!({"hidden_size": "wide"}),
            json!({"model_type": null}),
        ] {
            let result = parse_with(change.clone());
            assert!(
                matches!(result, Err(Error::InvalidModel { .. })),
                "{change}: {result:?}"
            );
        }
        let result = ModelConfig::parse("{", Path::new("config.json"));
        assert!(matches!(result, Err(Error::InvalidModel { .. })));
    }
}
