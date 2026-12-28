//! Comparing an effect with its random controls, and confidence intervals.

use rand::Rng;
use rand_chacha::ChaCha8Rng;
use rand_chacha::rand_core::SeedableRng;

use crate::{Error, Result};

/// Two effects closer than this are a tie. It is far above rounding error and far
/// below any real difference between two accuracies.
const TIE: f64 = 1e-9;

/// How many of `draws` are smaller than `value`. A tie, or a draw that is not a
/// number, is not counted. Values that differ only by rounding are a tie.
pub fn beaten(value: f64, draws: &[f64]) -> usize {
    draws.iter().filter(|&&draw| value - draw > TIE).count()
}

/// One-sided p-value of an effect compared with random controls: the share of all
/// values, the effect included, that are at least as large as the effect.
pub fn p_value(value: f64, draws: &[f64]) -> f64 {
    (1 + draws.len() - beaten(value, draws)) as f64 / (1 + draws.len()) as f64
}

/// Mean of `values`. It is not a number if there are none.
pub fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

/// Resample `groups` independent groups of units with replacement, as many times as
/// `resamples`, and return `statistic` of each resample.
///
/// `sizes` gives the number of units in each group, and `statistic` gets the units
/// that were drawn for each group. Things that were measured on the same unit stay
/// together if they are looked up with the same drawn index.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if a group is empty.
pub fn bootstrap<T>(
    sizes: &[usize],
    resamples: usize,
    seed: u64,
    mut statistic: impl FnMut(&[Vec<usize>]) -> T,
) -> Result<Vec<T>> {
    if sizes.contains(&0) {
        return Err(Error::InvalidInput {
            reason: "cannot resample an empty group".to_owned(),
        });
    }
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    let mut drawn: Vec<Vec<usize>> = sizes.iter().map(|&size| vec![0; size]).collect();
    Ok((0..resamples)
        .map(|_| {
            for group in &mut drawn {
                let size = group.len();
                group.fill_with(|| rng.random_range(0..size));
            }
            statistic(&drawn)
        })
        .collect())
}

/// The range that holds the middle `level` of `samples`, such as 0.95, using linear
/// interpolation between neighbouring samples.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if there are no samples or one is not a number.
pub fn percentile_interval(samples: &[f64], level: f64) -> Result<(f64, f64)> {
    if samples.is_empty() || samples.iter().any(|s| s.is_nan()) {
        return Err(Error::InvalidInput {
            reason: "an interval needs samples that are all numbers".to_owned(),
        });
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at = |share: f64| {
        let place = share * (sorted.len() - 1) as f64;
        let below = place.floor() as usize;
        let above = (below + 1).min(sorted.len() - 1);
        sorted[below] + (sorted[above] - sorted[below]) * (place - below as f64)
    };
    let tail = (1.0 - level) / 2.0;
    Ok((at(tail), at(1.0 - tail)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ties_count_against_the_effect() {
        let draws = [0.1, 0.2, 0.2, 0.3, f64::NAN];
        assert_eq!(beaten(0.2, &draws), 1);
        assert_eq!(p_value(0.2, &draws), 5.0 / 6.0);
        // The same number, worked out in two ways.
        assert_ne!(0.1 + 0.2, 0.3);
        assert_eq!(beaten(0.1 + 0.2, &[0.3]), 0);
        let draws: Vec<f64> = (0..100).map(f64::from).collect();
        // Beating 96 of 100 is below 0.05, and 95 is not.
        assert_eq!(beaten(95.5, &draws), 96);
        assert!(p_value(95.5, &draws) < 0.05);
        assert!(p_value(94.5, &draws) > 0.05);
        assert_eq!(p_value(1000.0, &draws), 1.0 / 101.0);
    }

    #[test]
    fn intervals_interpolate() {
        let samples: Vec<f64> = (0..=100).rev().map(f64::from).collect();
        let (low, high) = percentile_interval(&samples, 0.95).unwrap();
        assert!((low - 2.5).abs() < 1e-9 && (high - 97.5).abs() < 1e-9);
        assert_eq!(percentile_interval(&[3.0], 0.95).unwrap(), (3.0, 3.0));
        assert!(percentile_interval(&[], 0.95).is_err());
        assert!(percentile_interval(&[1.0, f64::NAN], 0.95).is_err());
    }

    /// For a mean the bootstrap must agree with the textbook standard error.
    #[test]
    fn bootstrap_of_a_mean_has_the_right_spread() {
        let values: Vec<f64> = (0..300).map(|i| f64::from(i * 7919 % 1000)).collect();
        let samples = bootstrap(&[300, 5], 20_000, 1, |drawn| {
            assert!(drawn[1].iter().all(|&i| i < 5));
            mean(&drawn[0].iter().map(|&i| values[i]).collect::<Vec<_>>())
        })
        .unwrap();
        let centre = mean(&values);
        let variance = mean(
            &values
                .iter()
                .map(|v| (v - centre).powi(2))
                .collect::<Vec<_>>(),
        );
        let error = (variance / 300.0).sqrt();
        let (low, high) = percentile_interval(&samples, 0.95).unwrap();
        assert!((low - (centre - 1.96 * error)).abs() < 0.1 * error);
        assert!((high - (centre + 1.96 * error)).abs() < 0.1 * error);
        assert!(bootstrap(&[3, 0], 1, 1, |_| ()).is_err());
    }
}
