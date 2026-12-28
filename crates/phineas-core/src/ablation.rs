//! Switching neurons off, and drawing the matched random controls that every
//! ablation is compared with.
//!
//! Position 0 is never ablated; see `docs/METHODS.md`. In a packed run the shared
//! start is ablated like any other part of the prompt.

use std::collections::BTreeSet;

use rand::Rng;
use rand::seq::SliceRandom;
use rand_chacha::ChaCha8Rng;
use rand_chacha::rand_core::SeedableRng;

use crate::{Error, Result};

/// How many of the closest neurons [`size_matched`] picks from.
pub const CLOSEST: usize = 50;

/// A set of neurons in a model of a given shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeuronSet {
    neurons_per_layer: usize,
    /// The neurons of each layer, in increasing order.
    layers: Vec<Vec<usize>>,
}

impl NeuronSet {
    /// A set from flat indices, `layer * neurons_per_layer + neuron`. Repeated
    /// indices count once.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if a neuron is not in the model.
    pub fn new(
        layers: usize,
        neurons_per_layer: usize,
        indices: impl IntoIterator<Item = usize>,
    ) -> Result<Self> {
        let mut sorted = vec![BTreeSet::new(); layers];
        for index in indices {
            let layer = index.checked_div(neurons_per_layer).unwrap_or(layers);
            let Some(set) = sorted.get_mut(layer) else {
                return Err(Error::InvalidInput {
                    reason: format!("neuron {index} is not in the model"),
                });
            };
            set.insert(index % neurons_per_layer);
        }
        Ok(Self {
            neurons_per_layer,
            layers: sorted
                .into_iter()
                .map(|s| s.into_iter().collect())
                .collect(),
        })
    }

    /// The neurons of each layer, in increasing order.
    pub fn layers(&self) -> &[Vec<usize>] {
        &self.layers
    }

    /// Number of neurons in the set.
    pub fn len(&self) -> usize {
        self.layers.iter().map(Vec::len).sum()
    }

    /// Whether the set has no neurons.
    pub fn is_empty(&self) -> bool {
        self.layers.iter().all(Vec::is_empty)
    }

    /// Whether the set holds this neuron.
    pub fn contains(&self, layer: usize, neuron: usize) -> bool {
        self.layers
            .get(layer)
            .is_some_and(|set| set.binary_search(&neuron).is_ok())
    }

    /// Flat indices, `layer * neurons_per_layer + neuron`, in increasing order.
    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        let layers = self.layers.iter().enumerate();
        layers.flat_map(move |(layer, set)| {
            set.iter().map(move |n| layer * self.neurons_per_layer + n)
        })
    }

    /// Sum of `values`, which holds one number for every neuron in the model.
    pub fn total(&self, values: &[f32]) -> f64 {
        self.indices().map(|i| f64::from(values[i])).sum()
    }

    fn check_values<T>(&self, what: &str, values: &[T]) -> Result<()> {
        let size = self.layers.len() * self.neurons_per_layer;
        if values.len() == size {
            return Ok(());
        }
        Err(Error::InvalidInput {
            reason: format!("{} {what} given for {size} neurons", values.len()),
        })
    }
}

/// What to write over each neuron that is switched off.
#[derive(Debug, Clone, PartialEq)]
pub struct Ablation {
    neurons_per_layer: usize,
    /// The neurons to overwrite in each layer, with their new values.
    layers: Vec<Vec<(usize, f32)>>,
}

impl Ablation {
    /// Replace each neuron with 0.
    pub fn zero(set: &NeuronSet) -> Self {
        Self::with(set, |_| 0.0)
    }

    /// Replace each neuron with its mean. `means` holds one value for every neuron
    /// in the model, all of layer 0 first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if `means` has the wrong length.
    pub fn mean(set: &NeuronSet, means: &[f32]) -> Result<Self> {
        set.check_values("means", means)?;
        Ok(Self::with(set, |index| means[index]))
    }

    fn with(set: &NeuronSet, value: impl Fn(usize) -> f32) -> Self {
        let width = set.neurons_per_layer;
        let layers = set.layers.iter().enumerate();
        Self {
            neurons_per_layer: width,
            layers: layers
                .map(|(l, neurons)| neurons.iter().map(|&n| (n, value(l * width + n))).collect())
                .collect(),
        }
    }

    pub(crate) fn check_shape(&self, layers: usize, neurons_per_layer: usize) -> Result<()> {
        if (self.layers.len(), self.neurons_per_layer) == (layers, neurons_per_layer) {
            return Ok(());
        }
        Err(Error::InvalidInput {
            reason: format!(
                "the ablation is for {} layers of {} neurons, and the model has {layers} of \
                 {neurons_per_layer}",
                self.layers.len(),
                self.neurons_per_layer
            ),
        })
    }

    pub(crate) fn touches(&self, layer: usize) -> bool {
        !self.layers[layer].is_empty()
    }

    /// Overwrite the neurons in every row except those at position 0.
    pub(crate) fn apply(&self, layer: usize, positions: &[usize], values: &mut [f32]) {
        let rows = values.chunks_exact_mut(self.neurons_per_layer);
        for (row, _) in rows.zip(positions).filter(|&(_, &position)| position != 0) {
            for &(neuron, value) in &self.layers[layer] {
                row[neuron] = value;
            }
        }
    }
}

/// Random numbers for one draw. The same seed and draw always give the same
/// numbers, whatever else has been drawn.
fn random(seed: u64, draw: u64) -> ChaCha8Rng {
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    rng.set_stream(draw);
    rng
}

/// Draw a random set with as many neurons in each layer as `chosen`, and none of
/// the chosen neurons.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if a layer has too few other neurons.
pub fn layer_matched(chosen: &NeuronSet, seed: u64, draw: u64) -> Result<NeuronSet> {
    let mut rng = random(seed, draw);
    draw_set(chosen, |_, wanted, mut others| {
        let (picked, _) = others.partial_shuffle(&mut rng, wanted.len());
        picked.to_vec()
    })
}

/// Like [`layer_matched`], with neurons that also have about the same size.
///
/// `sizes` holds one value for every neuron in the model. Each chosen neuron, in
/// random order, is replaced by one of the [`CLOSEST`] neurons in its layer that are
/// still available, picked at random.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if a layer has too few other neurons, or `sizes`
/// has the wrong length or holds something that is not a number.
pub fn size_matched(chosen: &NeuronSet, sizes: &[f32], seed: u64, draw: u64) -> Result<NeuronSet> {
    chosen.check_values("sizes", sizes)?;
    if sizes.iter().any(|size| size.is_nan()) {
        return Err(Error::InvalidInput {
            reason: "a neuron's size is not a number".to_owned(),
        });
    }
    let mut rng = random(seed, draw);
    draw_set(chosen, |layer, wanted, mut others| {
        let size = |neuron: usize| sizes[layer * chosen.neurons_per_layer + neuron];
        others.sort_by(|&a, &b| size(a).total_cmp(&size(b)).then(a.cmp(&b)));
        let mut wanted = wanted.to_vec();
        wanted.shuffle(&mut rng);
        let picks = wanted.iter().map(|&neuron| {
            let window = closest(&others, size(neuron), size);
            others.remove(rng.random_range(window))
        });
        picks.collect()
    })
}

/// Draw random neurons in each layer until together they are as strong as the chosen
/// ones there, so the set usually has more neurons than `chosen`. It holds none of the
/// chosen neurons.
///
/// `strengths` holds one value for every neuron in the model, for example from
/// [`answer_strength`](crate::scoring::answer_strength). The last neuron drawn in a
/// layer takes the total to the target or just past it.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if all the other neurons of a layer are weaker than
/// the chosen ones, or `strengths` has the wrong length or holds a value that is
/// negative or not a finite number.
pub fn strength_matched(
    chosen: &NeuronSet,
    strengths: &[f64],
    seed: u64,
    draw: u64,
) -> Result<NeuronSet> {
    chosen.check_values("strengths", strengths)?;
    if !strengths.iter().all(|s| s.is_finite() && *s >= 0.0) {
        return Err(Error::InvalidInput {
            reason: "a neuron's strength is negative or not a finite number".to_owned(),
        });
    }
    let mut rng = random(seed, draw);
    let mut too_weak = None;
    let set = draw_set(chosen, |layer, wanted, mut others| {
        let strength = |neuron: usize| strengths[layer * chosen.neurons_per_layer + neuron];
        let target: f64 = wanted.iter().map(|&n| strength(n)).sum();
        others.shuffle(&mut rng);
        let (mut total, mut count) = (0.0, 0);
        while total < target {
            let Some(&neuron) = others.get(count) else {
                too_weak.get_or_insert(layer);
                break;
            };
            total += strength(neuron);
            count += 1;
        }
        others.truncate(count);
        others
    })?;
    match too_weak {
        None => Ok(set),
        Some(layer) => Err(Error::InvalidInput {
            reason: format!("the other neurons of layer {layer} are weaker than the chosen ones"),
        }),
    }
}

/// Where the [`CLOSEST`] neurons to `target` are in `sorted`, or all of them if
/// there are fewer.
fn closest(sorted: &[usize], target: f32, size: impl Fn(usize) -> f32) -> std::ops::Range<usize> {
    let mut start = sorted.partition_point(|&n| size(n) < target);
    let mut end = start;
    while end - start < CLOSEST.min(sorted.len()) {
        let below = start.checked_sub(1).map(|i| target - size(sorted[i]));
        let above = sorted.get(end).map(|&n| size(n) - target);
        match (below, above) {
            (Some(below), Some(above)) if below <= above => start -= 1,
            (Some(_), None) => start -= 1,
            _ => end += 1,
        }
    }
    start..end
}

/// Build a set layer by layer. `pick` gets the layer, its chosen neurons and all its
/// other neurons, and returns some of the others.
fn draw_set(
    chosen: &NeuronSet,
    mut pick: impl FnMut(usize, &[usize], Vec<usize>) -> Vec<usize>,
) -> Result<NeuronSet> {
    let mut layers = Vec::with_capacity(chosen.layers.len());
    for (layer, wanted) in chosen.layers.iter().enumerate() {
        let others: Vec<usize> = (0..chosen.neurons_per_layer)
            .filter(|&neuron| !chosen.contains(layer, neuron))
            .collect();
        if others.len() < wanted.len() {
            return Err(Error::InvalidInput {
                reason: format!(
                    "layer {layer} has {} chosen neurons and only {} others to draw from",
                    wanted.len(),
                    others.len()
                ),
            });
        }
        let mut picked = pick(layer, wanted, others);
        picked.sort_unstable();
        layers.push(picked);
    }
    Ok(NeuronSet {
        neurons_per_layer: chosen.neurons_per_layer,
        layers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(indices: &[usize]) -> NeuronSet {
        NeuronSet::new(3, 200, indices.iter().copied()).unwrap()
    }

    /// 40 neurons in layer 0, none in layer 1, 90 in layer 2.
    fn chosen() -> NeuronSet {
        set(&(0..40).chain(410..500).collect::<Vec<_>>())
    }

    fn sizes() -> Vec<f32> {
        (0..600).map(|i| ((i * 37) % 101) as f32).collect()
    }

    #[test]
    fn sets_are_sorted_and_checked() {
        let set = set(&[401, 3, 1, 3]);
        assert_eq!(set.layers(), [vec![1, 3], vec![], vec![1]]);
        assert_eq!(set.indices().collect::<Vec<_>>(), [1, 3, 401]);
        assert_eq!(set.len(), 3);
        assert!(!set.is_empty());
        assert!(set.contains(2, 1) && !set.contains(1, 1) && !set.contains(9, 1));
        let values: Vec<f32> = (0..600).map(|i| i as f32).collect();
        assert_eq!(set.total(&values), 405.0);
        assert!(NeuronSet::new(3, 200, [600]).is_err());
        assert!(NeuronSet::new(3, 0, [0]).is_err());
    }

    #[test]
    fn every_position_but_0_is_overwritten() {
        let set = NeuronSet::new(2, 3, [1, 3, 5]).unwrap();
        let means = [10.0, 11.0, 12.0, 13.0, 14.0, 15.0];
        let mean = Ablation::mean(&set, &means).unwrap();
        // The third row is at position 0 too, as in a run of separate prompts.
        let positions = [0, 1, 0, 2];
        let mut values = [1.0; 12];
        mean.apply(1, &positions, &mut values);
        let edited = [13.0, 1.0, 15.0];
        assert_eq!(values, [[1.0; 3], edited, [1.0; 3], edited].concat()[..]);
        let mut values = [1.0; 12];
        Ablation::zero(&set).apply(0, &positions, &mut values);
        let edited = [1.0, 0.0, 1.0];
        assert_eq!(values, [[1.0; 3], edited, [1.0; 3], edited].concat()[..]);
        assert!(Ablation::mean(&set, &means[1..]).is_err());
        assert!(mean.check_shape(2, 3).is_ok());
        assert!(mean.check_shape(3, 2).is_err());
    }

    #[test]
    fn random_sets_match_the_layers_and_leave_out_the_chosen() {
        let chosen = chosen();
        let mut seen = BTreeSet::new();
        for draw in 0..50 {
            for random in [
                layer_matched(&chosen, 1, draw).unwrap(),
                size_matched(&chosen, &sizes(), 1, draw).unwrap(),
            ] {
                let counts: Vec<_> = random.layers().iter().map(Vec::len).collect();
                assert_eq!(counts, [40, 0, 90]);
                let mut unique = random.indices().collect::<Vec<_>>();
                unique.dedup();
                assert_eq!(unique.len(), 130);
                assert!(random.indices().all(|i| !chosen.contains(i / 200, i % 200)));
                seen.insert(unique);
            }
        }
        assert_eq!(seen.len(), 100, "two draws are the same");
    }

    #[test]
    fn a_draw_depends_only_on_its_seed_and_number() {
        let chosen = chosen();
        let draw = |seed, number| {
            (
                layer_matched(&chosen, seed, number).unwrap(),
                size_matched(&chosen, &sizes(), seed, number).unwrap(),
            )
        };
        let first = draw(1, 7);
        draw(1, 8);
        assert_eq!(first, draw(1, 7));
        assert_ne!(first.0, draw(2, 7).0);
        assert_ne!(first.1, draw(2, 7).1);
    }

    /// Every neuron that may be drawn is drawn about equally often.
    #[test]
    fn layer_matched_draws_are_uniform() {
        let chosen = chosen();
        let mut counts = vec![0u32; 600];
        for draw in 0..2000 {
            for i in layer_matched(&chosen, 3, draw).unwrap().indices() {
                counts[i] += 1;
            }
        }
        for (i, &count) in counts.iter().enumerate() {
            // In layer 0, 40 of the 160 others are drawn. In layer 2, 90 of 110.
            let expected = match i / 200 {
                _ if chosen.contains(i / 200, i % 200) => 0.0,
                0 => 2000.0 * 40.0 / 160.0,
                1 => 0.0,
                _ => 2000.0 * 90.0 / 110.0,
            };
            // Five standard deviations of a yes-or-no count, at most 22.4 each.
            assert!((f64::from(count) - expected).abs() < 112.0, "{i}: {count}");
        }
    }

    #[test]
    fn size_matching_picks_from_the_closest() {
        // Sizes equal the index, so the closest neurons are the nearest ones.
        let sizes: Vec<f32> = (0..600).map(|i| i as f32).collect();
        for (target, allowed) in [(100, 75..126), (0, 1..51), (199, 149..199)] {
            let mut seen = BTreeSet::new();
            for draw in 0..2000 {
                let random = size_matched(&set(&[target]), &sizes, 5, draw).unwrap();
                seen.extend(random.indices());
            }
            assert_eq!(seen.len(), CLOSEST, "{target}");
            assert!(seen.iter().all(|i| allowed.contains(i)), "{seen:?}");
        }
    }

    /// The window found by stepping outwards is the same as sorting by distance.
    #[test]
    fn closest_agrees_with_sorting_by_distance() {
        let mut rng = random(9, 0);
        for _ in 0..500 {
            let count = rng.random_range(1..120);
            let mut values: Vec<f32> = (0..count).map(|_| rng.random_range(0..40) as f32).collect();
            values.sort_by(f32::total_cmp);
            let sorted: Vec<usize> = (0..count).collect();
            let target = rng.random_range(-5..45) as f32;
            let window = closest(&sorted, target, |n| values[n]);
            let distance = |v: f32| (v - target).abs();
            let mut got: Vec<f32> = values[window].iter().map(|&v| distance(v)).collect();
            let mut want: Vec<f32> = values.iter().map(|&v| distance(v)).collect();
            got.sort_by(f32::total_cmp);
            want.sort_by(f32::total_cmp);
            want.truncate(CLOSEST);
            assert_eq!(got, want);
        }
    }

    #[test]
    fn strength_matched_sets_stop_as_soon_as_they_are_strong_enough() {
        let chosen = chosen();
        // The chosen neurons are ten times as strong as the others.
        let strengths: Vec<f64> = (0..600)
            .map(|i| {
                let strength = 1.0 + ((i * 37) % 101) as f64 / 100.0;
                let picked = chosen.contains(i / 200, i % 200);
                if picked { strength } else { strength / 10.0 }
            })
            .collect();
        // All the others together are too weak, in layers 0 and 2.
        let error = strength_matched(&chosen, &strengths, 1, 0).unwrap_err();
        assert!(error.to_string().contains("layer 0"), "{error}");

        let chosen = set(&[0, 1, 2, 410, 411]);
        let strengths: Vec<f64> = (0..600)
            .map(|i| if i % 200 < 12 { 9.0 } else { 0.5 })
            .collect();
        let mut seen = BTreeSet::new();
        for draw in 0..50 {
            let random = strength_matched(&chosen, &strengths, 1, draw).unwrap();
            assert_eq!(
                random,
                strength_matched(&chosen, &strengths, 1, draw).unwrap()
            );
            assert!(random.layers()[1].is_empty());
            for layer in [0, 2] {
                let of = |set: &NeuronSet| -> f64 {
                    let set = set.layers()[layer].iter();
                    set.map(|n| strengths[layer * 200 + n]).sum()
                };
                // The last neuron adds at most 9.
                assert!(of(&random) >= of(&chosen) && of(&random) < of(&chosen) + 9.0);
            }
            assert!(random.indices().all(|i| !chosen.contains(i / 200, i % 200)));
            seen.insert(random.indices().collect::<Vec<_>>());
        }
        assert_eq!(seen.len(), 50, "two draws are the same");
        assert!(strength_matched(&chosen, &strengths[1..], 1, 0).is_err());
        for bad in [f64::NAN, f64::INFINITY, -1.0] {
            let mut strengths = strengths.clone();
            strengths[3] = bad;
            assert!(strength_matched(&chosen, &strengths, 1, 0).is_err());
        }
    }

    #[test]
    fn impossible_draws_are_refused() {
        let most = set(&(0..101).collect::<Vec<_>>());
        assert!(layer_matched(&most, 1, 0).is_err());
        assert!(size_matched(&most, &sizes(), 1, 0).is_err());
        assert!(size_matched(&chosen(), &sizes()[1..], 1, 0).is_err());
        let mut undefined = sizes();
        undefined[3] = f32::NAN;
        assert!(size_matched(&chosen(), &undefined, 1, 0).is_err());
        // Exactly enough is fine.
        let half = set(&(0..100).collect::<Vec<_>>());
        assert_eq!(layer_matched(&half, 1, 0).unwrap().len(), 100);
        assert_eq!(size_matched(&half, &sizes(), 1, 0).unwrap().len(), 100);
    }
}
