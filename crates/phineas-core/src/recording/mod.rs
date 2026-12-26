//! Recording neuron activations while the model runs.
//!
//! Position 0 is kept apart from the other tokens, because a few neurons take
//! very large values there whatever the prompt says; see `docs/METHODS.md`.

mod output;
mod prompts;

pub use output::{ARRAYS_FILE, MANIFEST_FILE, OutputDir, SavedFiles, ScanSettings};
pub use prompts::{Prompt, PromptFile};

use crate::model::{LayerNeurons, Model};
use crate::{Error, Result};

/// What is kept from running one prompt.
///
/// Every list holds all neurons of layer 0, then of layer 1, and so on.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Recording {
    /// Number of tokens in the prompt.
    pub tokens: usize,
    /// Each neuron's value at position 0.
    pub first: Vec<f32>,
    /// Each neuron's value at the last token. For a prompt with one token this
    /// is also position 0.
    pub last: Vec<f32>,
    /// Averages over the later tokens, or `None` if the prompt has only one
    /// token, because then there is nothing to average.
    pub means: Option<Means>,
}

/// Averages over every token except position 0.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Means {
    /// Mean value of each neuron.
    pub mean: Vec<f32>,
    /// Mean absolute value of each neuron.
    pub mean_abs: Vec<f32>,
}

/// Run the model on token ids and summarise every neuron.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if the model cannot run on the ids, and
/// [`Error::NotFinite`] if any activation is infinite or undefined.
pub fn record(model: &Model, ids: &[u32]) -> Result<Recording> {
    let size = model.config().layers * model.config().neurons_per_layer;
    let mut first = Vec::with_capacity(size);
    let mut last = Vec::with_capacity(size);
    let mut mean = Vec::with_capacity(size);
    let mut mean_abs = Vec::with_capacity(size);

    model.run(ids, |layer| {
        let summary = summarise(&layer)?;
        first.extend(summary.first);
        last.extend(summary.last);
        if let Some(means) = summary.means {
            mean.extend(means.mean);
            mean_abs.extend(means.mean_abs);
        }
        Ok(())
    })?;
    Ok(Recording {
        tokens: ids.len(),
        first,
        last,
        means: (ids.len() > 1).then_some(Means { mean, mean_abs }),
    })
}

fn summarise(layer: &LayerNeurons<'_>) -> Result<Recording> {
    if !layer.values.iter().all(|v| v.is_finite()) {
        return Err(Error::NotFinite { layer: layer.layer });
    }
    let mut rows = layer.values.chunks_exact(layer.neurons);
    let (Some(first), tokens) = (rows.next(), layer.values.len() / layer.neurons) else {
        return Err(Error::InvalidInput {
            reason: "there are no tokens".to_owned(),
        });
    };
    let last = &layer.values[(tokens - 1) * layer.neurons..];

    let means = (tokens > 1).then(|| {
        // Add up in f64, so that long prompts lose no accuracy.
        let mut sums = vec![(0f64, 0f64); layer.neurons];
        for row in rows {
            for ((sum, sum_abs), &value) in sums.iter_mut().zip(row) {
                *sum += f64::from(value);
                *sum_abs += f64::from(value.abs());
            }
        }
        let count = (tokens - 1) as f64;
        Means {
            mean: sums.iter().map(|(sum, _)| (sum / count) as f32).collect(),
            mean_abs: sums.iter().map(|(_, sum)| (sum / count) as f32).collect(),
        }
    });
    Ok(Recording {
        tokens,
        first: first.to_vec(),
        last: last.to_vec(),
        means,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(values: &[f32]) -> LayerNeurons<'_> {
        LayerNeurons {
            layer: 3,
            neurons: 2,
            values,
        }
    }

    #[test]
    fn means_leave_out_position_0() {
        let result = summarise(&layer(&[1000.0, -1000.0, 1.0, 2.0, 3.0, -4.0])).unwrap();
        assert_eq!(result.tokens, 3);
        assert_eq!(result.first, [1000.0, -1000.0]);
        assert_eq!(result.last, [3.0, -4.0]);
        let means = result.means.unwrap();
        assert_eq!(means.mean, [2.0, -1.0]);
        assert_eq!(means.mean_abs, [2.0, 3.0]);
    }

    #[test]
    fn one_token_has_no_means() {
        let result = summarise(&layer(&[5.0, -6.0])).unwrap();
        assert_eq!(result.first, result.last);
        assert_eq!(result.means, None);
    }

    #[test]
    fn values_that_are_not_finite_are_an_error() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let result = summarise(&layer(&[0.0, 0.0, bad, 0.0]));
            assert!(matches!(result, Err(Error::NotFinite { layer: 3 })));
        }
    }
}
