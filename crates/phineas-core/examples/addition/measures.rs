//! The measures and pass marks defined in `docs/METHODS.md`.

use std::collections::BTreeMap;

use phineas_core::statistics::{beaten, bootstrap, mean, p_value, percentile_interval};
use serde::Serialize;

use super::conditions::{Kind, Marks, Outcome, Setting};
use super::data::{FORMATS, TASKS};
use super::{AnyResult, SEED};

const RESAMPLES: usize = 10_000;
/// Text loss may rise by at most this much per token.
pub const TEXT_LIMIT: f64 = 0.1;
/// At least this share of baseline accuracy on sums must be lost, net of random.
pub const LARGE: f64 = 0.3;
/// Out of 100 random sets of each kind.
pub const MUST_BEAT: usize = 96;

/// A measured value with its 95% bootstrap interval.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Estimate {
    pub value: f64,
    pub low: f64,
    pub high: f64,
}

/// One measure for the chosen set, compared with one kind of random set.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Draws {
    /// How many random sets have a strictly smaller value than the chosen set.
    pub beaten: usize,
    pub p_value: f64,
    pub mean: f64,
    /// Every random set, in the order drawn.
    pub values: Vec<f64>,
}

impl Draws {
    fn new(chosen: f64, values: Vec<f64>) -> Self {
        Self {
            beaten: beaten(chosen, &values),
            p_value: p_value(chosen, &values),
            mean: mean(&values),
            values,
        }
    }
}

/// One measure for the chosen set and for every random set.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Compared {
    pub chosen: Estimate,
    pub layer_matched: Draws,
    pub size_matched: Draws,
}

impl Compared {
    fn smallest_beaten(&self) -> usize {
        self.layer_matched.beaten.min(self.size_matched.beaten)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TaskReport {
    pub baseline_accuracy: f64,
    pub accuracy: f64,
    pub relative_drop: Compared,
    /// The relative drop minus the mean of the kind of random set that does more damage.
    pub net_drop: Estimate,
    /// Mean log-probability of the answer that is lost.
    pub log_prob_lost: Compared,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub setting: Setting,
    pub ablation: Kind,
    pub draws_of_each_kind: usize,
    pub tasks: BTreeMap<String, TaskReport>,
    /// Relative drop on sums minus the larger of those on copying and language.
    pub gap: Compared,
    pub net_gap: Estimate,
    /// Relative drop minus half the relative drop on sums.
    pub drop_minus_half_of_sums: BTreeMap<String, Estimate>,
    pub baseline_text_loss: f64,
    /// Rise in loss per token, in nats.
    pub text_loss_rise: Compared,
    /// Smallest, mean and largest total write size of a random set, as a share of the
    /// chosen set's.
    pub write_size_ratio: BTreeMap<String, [f64; 3]>,
    /// How many random sets hold a known position-0 outlier, and the chosen set's own.
    pub random_sets_with_outliers: usize,
    pub chosen_outliers: Vec<(usize, usize)>,
}

/// Smallest, mean and largest value.
fn spread(values: impl IntoIterator<Item = f64>) -> [f64; 3] {
    let values: Vec<f64> = values.into_iter().collect();
    let low = values.iter().copied().fold(f64::INFINITY, f64::min);
    let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    [low, mean(&values), high]
}

/// One task in the comparison with random sets of equal strength.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EqualStrengthTask {
    pub accuracy: [f64; 3],
    pub relative_drop: Draws,
    /// The chosen set's relative drop minus the mean of the random sets.
    pub net_drop: Estimate,
    pub log_prob_lost: Draws,
}

/// Secondary: the chosen set against random sets that are as strong where sums are
/// answered. Every `[f64; 3]` holds the smallest, mean and largest value.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EqualStrength {
    pub draws: usize,
    pub neurons: [f64; 3],
    pub strength_ratio: [f64; 3],
    pub sets_with_outliers: usize,
    pub tasks: BTreeMap<String, EqualStrengthTask>,
    pub gap: Draws,
    pub net_gap: Estimate,
    pub text_loss_rise: Draws,
}

/// The same measures as in [`compare`], with one kind of random set.
pub fn against_equal_strength(
    setting: Setting,
    baseline: &Outcome,
    chosen: &Outcome,
    random: &[&Outcome],
) -> AnyResult<EqualStrength> {
    // Both kinds are the same sets here, so either half of each comparison will do.
    let report = compare(setting, Kind::Mean, baseline, chosen, [random, random])?;
    let known = |of: &dyn Fn(&Outcome) -> Option<f64>| -> AnyResult<[f64; 3]> {
        let values: Option<Vec<f64>> = random.iter().map(|o| of(o)).collect();
        Ok(spread(values.ok_or("a set was not described")?))
    };
    let tasks = report.tasks.into_iter().map(|(name, task)| {
        let drops = task.relative_drop.layer_matched;
        let accuracy = drops.values.iter();
        let task = EqualStrengthTask {
            accuracy: spread(accuracy.map(|drop| task.baseline_accuracy * (1.0 - drop))),
            relative_drop: drops,
            net_drop: task.net_drop,
            log_prob_lost: task.log_prob_lost.layer_matched,
        };
        (name, task)
    });
    Ok(EqualStrength {
        draws: random.len(),
        neurons: known(&|o| o.neurons.map(|n| n as f64))?,
        strength_ratio: known(&|o| o.strength_ratio)?,
        sets_with_outliers: random.iter().filter(|o| !o.outliers.is_empty()).count(),
        tasks: tasks.collect(),
        gap: report.gap.layer_matched,
        net_gap: report.net_gap,
        text_loss_rise: report.text_loss_rise.layer_matched,
    })
}

/// Strength where sums are answered, as a share of the chosen set's: smallest, mean and
/// largest, or `None` if it was not recorded.
pub fn strength_ratio(random: &[&Outcome]) -> Option<[f64; 3]> {
    let values: Option<Vec<f64>> = random.iter().map(|o| o.strength_ratio).collect();
    values.map(spread)
}

/// One number per question for one task, in each kind of run.
struct Columns {
    baseline: Vec<f64>,
    chosen: Vec<f64>,
    /// Averaged over the random sets of each kind.
    random: [Vec<f64>; 2],
}

impl Columns {
    /// Mean of each column over the drawn questions.
    fn means(&self, drawn: &[usize]) -> (f64, f64, [f64; 2]) {
        let of =
            |column: &[f64]| drawn.iter().map(|&i| column[i]).sum::<f64>() / drawn.len() as f64;
        (
            of(&self.baseline),
            of(&self.chosen),
            [of(&self.random[0]), of(&self.random[1])],
        )
    }

    /// Relative drop, and relative drop net of random damage.
    fn drops(&self, drawn: &[usize]) -> (f64, f64) {
        let (baseline, chosen, random) = self.means(drawn);
        let drop = |accuracy: f64| 1.0 - accuracy / baseline;
        (
            drop(chosen),
            drop(chosen) - drop(random[0]).max(drop(random[1])),
        )
    }
}

/// Which questions are resampled together: those built from the same number pair.
fn unit(task: &str) -> usize {
    match task {
        "sums" | "copying" | "sums-in-words" => 0,
        "language" => 1,
        _ => 2,
    }
}

/// The unit of the texts.
const TEXTS: usize = 3;

/// Compare the chosen neurons with the baseline and with every random set.
pub fn compare(
    setting: Setting,
    ablation: Kind,
    baseline: &Outcome,
    chosen: &Outcome,
    random: [&[&Outcome]; 2],
) -> AnyResult<Report> {
    if random[0].is_empty() || random[0].len() != random[1].len() {
        return Err("there must be as many random sets of one kind as of the other".into());
    }
    let names: Vec<&str> = TASKS
        .iter()
        .chain(&FORMATS)
        .copied()
        .filter(|&t| baseline.tasks.contains_key(t))
        .collect();
    let task = |outcome: &Outcome, name: &str| -> AnyResult<Marks> {
        let marks = outcome.tasks.get(name).ok_or("a task is missing")?;
        Ok(marks.clone())
    };
    let correct = |m: &Marks| m.correct.iter().map(|&c| f64::from(u8::from(c))).collect();
    let log_prob = |m: &Marks| m.log_prob.clone();
    let columns = |name: &str, of: &dyn Fn(&Marks) -> Vec<f64>| -> AnyResult<Columns> {
        let average = |outcomes: &[&Outcome]| -> AnyResult<Vec<f64>> {
            let each = outcomes.iter().map(|o| Ok(of(&task(o, name)?)));
            Ok(average(&each.collect::<AnyResult<Vec<_>>>()?))
        };
        Ok(Columns {
            baseline: of(&task(baseline, name)?),
            chosen: of(&task(chosen, name)?),
            random: [average(random[0])?, average(random[1])?],
        })
    };
    let answers = names
        .iter()
        .map(|n| columns(n, &correct))
        .collect::<AnyResult<Vec<_>>>()?;
    let likelihoods = names
        .iter()
        .map(|n| columns(n, &log_prob))
        .collect::<AnyResult<Vec<_>>>()?;
    let texts = Columns {
        baseline: baseline.text_loss.clone(),
        chosen: chosen.text_loss.clone(),
        random: random.map(|r| average(&r.iter().map(|o| o.text_loss.clone()).collect::<Vec<_>>())),
    };

    // All numbers that need an interval, worked out from one choice of questions.
    let measure = |drawn: &[Vec<usize>]| -> Vec<f64> {
        let mut out = Vec::new();
        let drops: Vec<(f64, f64)> = names
            .iter()
            .zip(&answers)
            .map(|(name, columns)| columns.drops(&drawn[unit(name)]))
            .collect();
        out.push(drops[0].0 - drops[1].0.max(drops[2].0));
        out.push(drops[0].1 - drops[1].1.max(drops[2].1));
        out.push(drops[1].0 - drops[0].0 / 2.0);
        out.push(drops[2].0 - drops[0].0 / 2.0);
        let (before, after, _) = texts.means(&drawn[TEXTS]);
        out.push(after - before);
        for ((name, columns), drop) in names.iter().zip(&likelihoods).zip(&drops) {
            let (before, after, _) = columns.means(&drawn[unit(name)]);
            out.extend([drop.0, drop.1, before - after]);
        }
        out
    };
    // A unit without questions still needs one element to draw from.
    let mut sizes = [1; 4];
    for (name, columns) in names.iter().zip(&answers) {
        sizes[unit(name)] = columns.baseline.len();
    }
    sizes[TEXTS] = texts.baseline.len();
    let everything: Vec<Vec<usize>> = sizes.iter().map(|&n| (0..n).collect()).collect();
    let values = measure(&everything);
    let samples = bootstrap(&sizes, RESAMPLES, SEED, measure)?;
    let mut estimates = values.iter().enumerate().map(|(i, &value)| {
        let samples: Vec<f64> = samples.iter().map(|s| s[i]).collect();
        let (low, high) = percentile_interval(&samples, 0.95)?;
        Ok::<_, phineas_core::Error>(Estimate { value, low, high })
    });
    let mut next =
        || -> AnyResult<Estimate> { Ok(estimates.next().ok_or("a measure is missing")??) };

    // The same measures for each random set on its own.
    let each = |of: &dyn Fn(&Outcome) -> AnyResult<f64>| -> AnyResult<[Vec<f64>; 2]> {
        let list = |r: &[&Outcome]| r.iter().map(|o| of(o)).collect::<AnyResult<Vec<_>>>();
        Ok([list(random[0])?, list(random[1])?])
    };
    let compared = |chosen: Estimate, [layer, size]: [Vec<f64>; 2]| Compared {
        chosen,
        layer_matched: Draws::new(chosen.value, layer),
        size_matched: Draws::new(chosen.value, size),
    };
    let accuracy = |outcome: &Outcome, name: &str| -> AnyResult<f64> {
        Ok(mean(&correct(&task(outcome, name)?)))
    };
    let drop = |outcome: &Outcome, name: &str| -> AnyResult<f64> {
        Ok(1.0 - accuracy(outcome, name)? / accuracy(baseline, name)?)
    };
    let gap = compared(
        next()?,
        each(&|o| Ok(drop(o, "sums")? - drop(o, "copying")?.max(drop(o, "language")?)))?,
    );
    let net_gap = next()?;
    let halves = [("copying", next()?), ("language", next()?)];
    let before = mean(&baseline.text_loss);
    let text_loss_rise = compared(next()?, each(&|o| Ok(mean(&o.text_loss) - before))?);
    let mut tasks = BTreeMap::new();
    for &name in &names {
        let relative_drop = compared(next()?, each(&|o| drop(o, name))?);
        let net_drop = next()?;
        let likelihood = mean(&task(baseline, name)?.log_prob);
        let lost = each(&|o| Ok(likelihood - mean(&task(o, name)?.log_prob)))?;
        let report = TaskReport {
            baseline_accuracy: accuracy(baseline, name)?,
            accuracy: accuracy(chosen, name)?,
            relative_drop,
            net_drop,
            log_prob_lost: compared(next()?, lost),
        };
        tasks.insert(name.to_owned(), report);
    }
    let ratios = ["layer-matched", "size-matched"].into_iter().zip(random);
    Ok(Report {
        setting,
        ablation,
        draws_of_each_kind: random[0].len(),
        tasks,
        gap,
        net_gap,
        drop_minus_half_of_sums: halves.map(|(name, e)| (name.to_owned(), e)).into(),
        baseline_text_loss: before,
        text_loss_rise,
        write_size_ratio: ratios
            .map(|(name, outcomes)| {
                let ratios = outcomes.iter().filter_map(|o| o.write_size_ratio);
                (name.to_owned(), spread(ratios))
            })
            .collect(),
        random_sets_with_outliers: random
            .iter()
            .flat_map(|r| r.iter())
            .filter(|o| !o.outliers.is_empty())
            .count(),
        chosen_outliers: chosen.outliers.clone(),
    })
}

/// Mean of several columns, question by question.
fn average(columns: &[Vec<f64>]) -> Vec<f64> {
    let length = columns.first().map_or(0, Vec::len);
    (0..length)
        .map(|i| columns.iter().map(|c| c[i]).sum::<f64>() / columns.len() as f64)
        .collect()
}

/// Whether a requirement holds, and the numbers behind it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PassMark {
    pub name: &'static str,
    pub met: bool,
    pub detail: String,
}

/// Whether a setting shows a gap on the validation set: every item must hold.
pub fn shows_a_gap(report: &Report) -> Vec<PassMark> {
    let (gap, net) = (&report.gap, &report.net_gap);
    let draws = report.draws_of_each_kind;
    vec![
        PassMark {
            name: "gap beats every random set",
            met: gap.smallest_beaten() == draws,
            detail: format!(
                "{} and {} of {draws}",
                gap.layer_matched.beaten, gap.size_matched.beaten
            ),
        },
        PassMark {
            name: "net gap is above 0",
            met: net.value > 0.0 && net.low > 0.0,
            detail: percent(net),
        },
        text_mark(report),
    ]
}

/// The pass marks for the held-out set. All must hold.
pub fn pass_marks(report: &Report) -> AnyResult<Vec<PassMark>> {
    let sums = report.tasks.get("sums").ok_or("there are no sums")?;
    let draws = report.draws_of_each_kind;
    let beats = |name, compared: &Compared| PassMark {
        name,
        met: draws == 100 && compared.smallest_beaten() >= MUST_BEAT,
        detail: format!(
            "larger than {} layer-matched and {} size-matched sets of {draws} each",
            compared.layer_matched.beaten, compared.size_matched.beaten
        ),
    };
    let halves = &report.drop_minus_half_of_sums;
    Ok(vec![
        beats("Real", &sums.relative_drop),
        PassMark {
            name: "Large",
            // A drop of exactly 30% must not be lost to rounding.
            met: sums.net_drop.value >= LARGE - 1e-9,
            detail: format!("net drop on sums {}", percent(&sums.net_drop)),
        },
        PassMark {
            name: "Specific: tasks",
            met: halves.len() == 2 && halves.values().all(|e| e.high < 0.0),
            detail: halves
                .iter()
                .map(|(name, e)| format!("{name} minus half of sums {}", percent(e)))
                .collect::<Vec<_>>()
                .join("; "),
        },
        beats("Specific: gap", &report.gap),
        text_mark(report),
    ])
}

fn text_mark(report: &Report) -> PassMark {
    let rise = report.text_loss_rise.chosen;
    PassMark {
        name: "Specific: text",
        met: rise.value <= TEXT_LIMIT,
        detail: format!(
            "loss rises by {:.3} [{:.3}, {:.3}] from {:.3}",
            rise.value, rise.low, rise.high, report.baseline_text_loss
        ),
    }
}

pub fn percent(e: &Estimate) -> String {
    format!(
        "{:.1}% [{:.1}, {:.1}]",
        100.0 * e.value,
        100.0 * e.low,
        100.0 * e.high
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conditions::Method;

    const SETTING: Setting = Setting {
        method: Method::PredictedDamage,
        neurons: 117,
    };

    /// An outcome with this many right answers out of 100 on each task.
    fn outcome(sums: usize, copying: usize, language: usize, loss: f64) -> Outcome {
        let marks = |right: usize| Marks {
            // Spread out, so that neighbouring questions differ.
            correct: (0..100).map(|i| (i * 37) % 100 < right).collect(),
            log_prob: vec![-1.0 + right as f64 / 100.0; 100],
        };
        let tasks = [("sums", sums), ("copying", copying), ("language", language)];
        Outcome {
            condition: None,
            neurons_sha256: None,
            outliers: vec![],
            write_size_ratio: Some(1.0),
            neurons: Some(sums),
            strength_ratio: Some(1.0 + sums as f64 / 100.0),
            seconds: 0.0,
            tasks: tasks.map(|(name, n)| (name.to_owned(), marks(n))).into(),
            text_loss: vec![loss; 10],
        }
    }

    fn report(chosen: &Outcome, random: &[Outcome; 2], draws: usize) -> Report {
        let random = random.each_ref().map(|r| vec![r; draws]);
        let baseline = outcome(80, 100, 90, 3.0);
        let random = [&random[0][..], &random[1][..]];
        compare(SETTING, Kind::Mean, &baseline, chosen, random).unwrap()
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} {b}");
    }

    #[test]
    fn measures_follow_their_definitions() {
        let random = [outcome(76, 100, 90, 3.01), outcome(72, 95, 81, 3.02)];
        let report = report(&outcome(40, 90, 81, 3.05), &random, 20);
        let sums = &report.tasks["sums"];
        close(sums.baseline_accuracy, 0.8);
        close(sums.accuracy, 0.4);
        close(sums.relative_drop.chosen.value, 0.5);
        close(sums.relative_drop.layer_matched.mean, 0.05);
        close(sums.relative_drop.size_matched.mean, 0.1);
        // The second kind does more damage: 0.5 - 0.1.
        close(sums.net_drop.value, 0.4);
        close(sums.log_prob_lost.chosen.value, 0.4);
        // Both controls drop by 0.1.
        close(report.gap.chosen.value, 0.4);
        // Net drops: copying 0.1 - 0.05, language 0.1 - 0.1.
        close(report.net_gap.value, 0.4 - 0.05);
        close(report.drop_minus_half_of_sums["copying"].value, 0.1 - 0.25);
        close(report.text_loss_rise.chosen.value, 0.05);
        assert!(sums.net_drop.low < 0.4 && sums.net_drop.high > 0.4);
        assert_eq!(report.gap.layer_matched.beaten, 20);
    }

    #[test]
    fn equal_strength_sets_are_compared_as_one_kind() {
        let baseline = outcome(80, 100, 90, 3.0);
        let chosen = outcome(20, 100, 81, 3.05);
        let random = [
            outcome(72, 100, 90, 3.01),
            outcome(16, 90, 90, 3.03),
            outcome(56, 100, 81, 3.08),
        ];
        let random: Vec<&Outcome> = random.iter().collect();
        let equal = against_equal_strength(SETTING, &baseline, &chosen, &random).unwrap();
        assert_eq!(equal.draws, 3);
        assert_eq!(equal.neurons, [16.0, 48.0, 72.0]);
        close(equal.strength_ratio[0], 1.16);
        let sums = &equal.tasks["sums"];
        for (got, want) in sums.accuracy.iter().zip([0.16, 0.48, 0.72]) {
            close(*got, want);
        }
        // Drops: 0.75 for the chosen set, and 0.1, 0.8 and 0.3 for the random ones.
        assert_eq!(sums.relative_drop.beaten, 2);
        close(sums.relative_drop.mean, 0.4);
        close(sums.net_drop.value, 0.35);
        // Gaps: 0.65 for the chosen set, and 0.1, 0.7 and 0.2.
        assert_eq!(equal.gap.beaten, 2);
        close(equal.gap.values[1], 0.7);
        assert_eq!(equal.text_loss_rise.beaten, 2);
        close(strength_ratio(&random).unwrap()[2], 1.72);
        let mut unknown = random[0].clone();
        unknown.strength_ratio = None;
        assert_eq!(strength_ratio(&[random[1], &unknown]), None);
    }

    #[test]
    fn every_pass_mark_can_fail_on_its_own() {
        let harmless = [outcome(80, 100, 90, 3.0), outcome(80, 100, 90, 3.0)];
        let failed = |chosen: &Outcome, random: &[Outcome; 2], draws| {
            let marks = pass_marks(&report(chosen, random, draws)).unwrap();
            let failed = marks.iter().filter(|m| !m.met).map(|m| m.name);
            failed.collect::<Vec<_>>()
        };
        let none: [&str; 0] = [];
        assert_eq!(failed(&outcome(40, 98, 88, 3.05), &harmless, 100), none);
        assert_eq!(
            failed(&outcome(60, 100, 90, 3.0), &harmless, 100),
            ["Large"]
        );
        assert_eq!(
            failed(&outcome(40, 60, 88, 3.0), &harmless, 100),
            ["Specific: tasks"]
        );
        assert_eq!(
            failed(&outcome(40, 98, 88, 3.2), &harmless, 100),
            ["Specific: text"]
        );
        // Random sets that only hurt sums: the drop and the gap are no longer special.
        let fragile = [outcome(80, 100, 90, 3.0), outcome(40, 100, 90, 3.0)];
        assert_eq!(
            failed(&outcome(40, 98, 88, 3.0), &fragile, 100),
            ["Real", "Large", "Specific: gap"]
        );
        // Too few random sets can never pass.
        assert_eq!(
            failed(&outcome(40, 98, 88, 3.0), &harmless, 20),
            ["Real", "Specific: gap"]
        );
    }

    #[test]
    fn a_tie_with_a_random_set_is_not_a_gap() {
        let harmless = [outcome(80, 100, 90, 3.0), outcome(80, 100, 90, 3.0)];
        let met = |chosen: &Outcome, random: &[Outcome; 2]| {
            let marks = shows_a_gap(&report(chosen, random, 20));
            marks.iter().map(|m| m.met).collect::<Vec<_>>()
        };
        assert_eq!(met(&outcome(40, 100, 90, 3.0), &harmless), [true; 3]);
        assert_eq!(
            met(&outcome(80, 100, 90, 3.0), &harmless),
            [false, false, true]
        );
        assert_eq!(
            met(&outcome(40, 100, 90, 3.11), &harmless),
            [true, true, false]
        );
        let same = [outcome(80, 100, 90, 3.0), outcome(40, 100, 90, 3.0)];
        assert_eq!(met(&outcome(40, 100, 90, 3.0), &same), [false, false, true]);
    }
}
