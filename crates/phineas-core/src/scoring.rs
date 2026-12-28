//! Scoring how much each neuron has to do with one task rather than others.
//!
//! The two scores are defined in `docs/METHODS.md`. Both look only at the rows that
//! predict an answer, because the rest of the prompt can differ between tasks for
//! reasons that have nothing to do with the task.

use crate::ablation::NeuronSet;
use crate::model::Model;
use crate::questions::Pack;
use crate::{Error, Result};

/// One number for each neuron, added up over prompts in f64.
#[derive(Debug, Clone)]
struct Moments {
    count: usize,
    mean: Vec<f64>,
    /// Sum of squared distances from the mean.
    spread: Vec<f64>,
}

impl Moments {
    fn new(size: usize) -> Self {
        Self {
            count: 0,
            mean: vec![0.0; size],
            spread: vec![0.0; size],
        }
    }

    /// Welford's method, which stays accurate when the mean is large.
    fn add(&mut self, values: &[f64]) {
        self.count += 1;
        for ((mean, spread), value) in self.mean.iter_mut().zip(&mut self.spread).zip(values) {
            let before = value - *mean;
            *mean += before / self.count as f64;
            *spread += before * (value - *mean);
        }
    }

    fn variance(&self, i: usize) -> f64 {
        self.spread[i] / (self.count - 1) as f64
    }
}

/// How every neuron behaves in one task, at the rows that predict an answer.
#[derive(Debug, Clone)]
pub struct TaskActivity {
    /// Each neuron's value, averaged over a question's answer rows.
    values: Moments,
    /// Mean over questions of `(value - ablation mean) x gradient`, added up over a
    /// question's answer rows.
    damage: Moments,
}

impl TaskActivity {
    /// Run every question, with gradients. `means` holds each neuron's ablation mean.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if there are fewer than two questions or
    /// `means` has the wrong length, and any error from [`Model::neuron_gradients`].
    pub fn measure(
        model: &Model,
        packs: &[Pack],
        means: &[f32],
        mut done: impl FnMut(&Pack),
    ) -> Result<Self> {
        let width = model.config().neurons_per_layer;
        let size = model.config().layers * width;
        let questions: usize = packs.iter().map(|p| p.members().len()).sum();
        if questions < 2 || means.len() != size {
            return Err(Error::InvalidInput {
                reason: "scoring needs at least two questions and a mean for every neuron"
                    .to_owned(),
            });
        }
        let (mut values, mut damage) = (Moments::new(size), Moments::new(size));
        for pack in packs {
            let members = pack.members();
            let mut value = vec![vec![0.0; size]; members.len()];
            let mut hurt = value.clone();
            model.neuron_gradients(pack.input(), &pack.targets(), |layer, gradients| {
                let start = layer.layer * width;
                for (i, member) in members.iter().enumerate() {
                    let share = 1.0 / member.answer_rows().len() as f64;
                    for row in member.answer_rows() {
                        for n in 0..width {
                            let a = f64::from(layer.values[row * width + n]);
                            let gradient = f64::from(gradients[row * width + n]);
                            value[i][start + n] += a * share;
                            hurt[i][start + n] += (a - f64::from(means[start + n])) * gradient;
                        }
                    }
                }
                Ok(())
            })?;
            value.iter().for_each(|v| values.add(v));
            hurt.iter().for_each(|h| damage.add(h));
            done(pack);
        }
        Ok(Self { values, damage })
    }

    /// Estimated log-probability of the answer that is lost, on average, when each
    /// neuron alone is replaced by its mean. Negative means that ablation helps.
    pub fn predicted_damage(&self) -> &[f64] {
        &self.damage.mean
    }
}

/// How strongly mean ablation of each neuron alone disturbs the hidden state where an
/// answer is written: `|value - ablation mean|` times the length of the neuron's
/// `down_proj` column, averaged over a question's answer rows and then over questions.
///
/// It ignores direction, so the strengths of a set add up to the most that the set
/// could do, not to what it does.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if there are no questions or `means` has the wrong
/// length, and any error from [`Model::run_input`].
pub fn answer_strength(
    model: &Model,
    packs: &[Pack],
    means: &[f32],
    mut done: impl FnMut(&Pack),
) -> Result<Vec<f64>> {
    let width = model.config().neurons_per_layer;
    let size = model.config().layers * width;
    let questions: usize = packs.iter().map(|p| p.members().len()).sum();
    if questions == 0 || means.len() != size {
        return Err(Error::InvalidInput {
            reason: "strength needs a question and a mean for every neuron".to_owned(),
        });
    }
    let mut strength = vec![0.0; size];
    for pack in packs {
        model.run_input(pack.input(), None, |layer| {
            let start = layer.layer * width;
            for member in pack.members() {
                let share = 1.0 / (questions * member.answer_rows().len()) as f64;
                for row in member.answer_rows() {
                    for n in 0..width {
                        let value = f64::from(layer.values[row * width + n]);
                        let mean = f64::from(means[start + n]);
                        strength[start + n] += (value - mean).abs() * share;
                    }
                }
            }
            Ok(())
        })?;
        done(pack);
    }
    let lengths = model.output_lengths()?;
    let each = strength.iter_mut().zip(lengths);
    each.for_each(|(strength, length)| *strength *= f64::from(length));
    Ok(strength)
}

/// Activation contrast. For each control, take the difference in means divided by the
/// pooled standard deviation, `sqrt((v1 + v2) / 2)` for variances `v1` and `v2`. Both
/// tasks count equally in it, however many questions each has. If all have the same
/// sign the score is the one nearest 0, otherwise it is 0. A neuron that never varies
/// scores 0.
pub fn activation_contrast(target: &TaskActivity, controls: &[&TaskActivity]) -> Vec<f64> {
    let target = &target.values;
    let difference = |i: usize, control: &Moments| {
        let deviation = ((target.variance(i) + control.variance(i)) / 2.0).sqrt();
        if deviation > 0.0 {
            (target.mean[i] - control.mean[i]) / deviation
        } else {
            0.0
        }
    };
    (0..target.mean.len())
        .map(|i| {
            let each = controls.iter().map(|c| difference(i, &c.values));
            each.reduce(|a, b| {
                if a * b <= 0.0 {
                    0.0
                } else if a.abs() < b.abs() {
                    a
                } else {
                    b
                }
            })
            .unwrap_or(0.0)
        })
        .collect()
}

/// Predicted damage to the target task minus the larger predicted damage to a
/// control, or minus 0 if ablation would help every control.
pub fn selective_damage(target: &TaskActivity, controls: &[&TaskActivity]) -> Vec<f64> {
    let damage = target.predicted_damage().iter().enumerate();
    damage
        .map(|(i, damage)| {
            let others = controls.iter().map(|c| c.predicted_damage()[i]);
            damage - others.fold(0.0, f64::max)
        })
        .collect()
}

/// How to order neurons by score.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ranking {
    /// Largest absolute value first.
    Absolute,
    /// Largest value first.
    Signed,
}

/// The `count` highest-ranked neurons. Equal scores go to the lower index.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if there are fewer than `count` neurons, or a
/// score is not a number.
pub fn top(
    scores: &[f64],
    neurons_per_layer: usize,
    count: usize,
    ranking: Ranking,
) -> Result<NeuronSet> {
    if count > scores.len() || scores.iter().any(|s| s.is_nan()) {
        return Err(Error::InvalidInput {
            reason: format!(
                "cannot pick {count} neurons from {} scores, or a score is not a number",
                scores.len()
            ),
        });
    }
    let key = |i: usize| match ranking {
        Ranking::Absolute => scores[i].abs(),
        Ranking::Signed => scores[i],
    };
    let mut order: Vec<usize> = (0..scores.len()).collect();
    order.sort_by(|&a, &b| key(b).total_cmp(&key(a)).then(a.cmp(&b)));
    order.truncate(count);
    NeuronSet::new(
        scores.len().div_ceil(neurons_per_layer.max(1)),
        neurons_per_layer,
        order,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Activity built from each question's values and damage.
    fn activity(values: &[&[f64]], damage: &[f64]) -> TaskActivity {
        let mut moments = Moments::new(values[0].len());
        values.iter().for_each(|v| moments.add(v));
        let mut hurt = Moments::new(damage.len());
        hurt.add(damage);
        TaskActivity {
            values: moments,
            damage: hurt,
        }
    }

    #[test]
    fn moments_match_the_direct_formula() {
        let rows = [[1e6 + 1.0, -2.0], [1e6 + 4.0, 0.5], [1e6 + 10.0, 3.0]];
        let mut moments = Moments::new(2);
        rows.iter().for_each(|r| moments.add(r));
        for i in 0..2 {
            let mean = rows.iter().map(|r| r[i]).sum::<f64>() / 3.0;
            let variance = rows.iter().map(|r| (r[i] - mean).powi(2)).sum::<f64>() / 2.0;
            assert!((moments.mean[i] - mean).abs() < 1e-9);
            assert!((moments.variance(i) - variance).abs() < 1e-9);
        }
    }

    #[test]
    fn contrast_needs_a_difference_from_every_control() {
        // Standard deviation is 1 for every neuron that varies.
        let spread = |centres: [f64; 5]| {
            let low = centres.map(|c| c - 0.5f64.sqrt());
            let high = centres.map(|c| c + 0.5f64.sqrt());
            activity(&[&low, &high], &[0.0])
        };
        let target = spread([5.0, -5.0, 5.0, 5.0, 0.0]);
        let first = spread([2.0, -1.0, 9.0, 5.0, 0.0]);
        let second = spread([1.0, 0.0, 1.0, 1.0, 0.0]);
        let scores = activation_contrast(&target, &[&first, &second]);
        for (got, want) in scores.iter().zip([3.0, -4.0, 0.0, 0.0, 0.0]) {
            assert!((got - want).abs() < 1e-9, "{scores:?}");
        }
        let constant = activity(&[&[1.0], &[1.0]], &[0.0]);
        let other = activity(&[&[2.0], &[2.0]], &[0.0]);
        assert_eq!(activation_contrast(&constant, &[&other]), [0.0]);
    }

    #[test]
    fn damage_subtracts_the_larger_control_but_never_a_benefit() {
        let of = |damage: &[f64]| activity(&[&[0.0]], damage);
        let scores = selective_damage(
            &of(&[3.0, 3.0, -1.0]),
            &[&of(&[1.0, -4.0, 0.0]), &of(&[2.0, -5.0, 0.5])],
        );
        assert_eq!(scores, [1.0, 3.0, -1.5]);
    }

    #[test]
    fn ranking_uses_the_sign_only_when_asked() {
        let scores = [1.0, -5.0, 2.0, 2.0, 0.0, 4.0];
        let picked = |count, ranking| {
            let set = top(&scores, 3, count, ranking).unwrap();
            set.indices().collect::<Vec<_>>()
        };
        assert_eq!(picked(2, Ranking::Absolute), [1, 5]);
        assert_eq!(picked(2, Ranking::Signed), [2, 5]);
        assert_eq!(picked(3, Ranking::Signed), [2, 3, 5]);
        assert!(top(&scores, 3, 7, Ranking::Signed).is_err());
        assert!(top(&[f64::NAN], 1, 1, Ranking::Signed).is_err());
    }
}
