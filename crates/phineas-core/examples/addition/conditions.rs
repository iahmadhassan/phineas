//! One condition is one ablation of one set of neurons, run on every prompt.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use phineas_core::ablation::{Ablation, NeuronSet, layer_matched, size_matched, strength_matched};
use phineas_core::model::Model;
use phineas_core::questions::{Mark, Pack, mark, text_loss};
use phineas_core::scoring::{Ranking, top};
use serde::{Deserialize, Serialize};

use super::data::Prompts;
use super::{AnyResult, SEED, sha256};

/// 0.1%, 0.5%, 1% and 2% of 116,736 neurons.
pub const GROUP_SIZES: [usize; 4] = [117, 584, 1167, 2335];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Method {
    ActivationContrast,
    PredictedDamage,
}

/// How the neurons were chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Setting {
    pub method: Method,
    pub neurons: usize,
}

impl Setting {
    pub fn all() -> impl Iterator<Item = Self> {
        [Method::ActivationContrast, Method::PredictedDamage]
            .into_iter()
            .flat_map(|method| GROUP_SIZES.map(|neurons| Self { method, neurons }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Mean,
    Zero,
}

/// Which neurons are switched off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Which {
    Chosen,
    LayerMatched(u64),
    SizeMatched(u64),
    /// Secondary: as strong as the chosen set where sums are answered.
    EqualStrength(u64),
    /// Secondary: other neurons that are very active where sums are answered.
    OtherGroup,
}

/// `None` is the model without ablation.
pub type Condition = Option<(Setting, Kind, Which)>;

/// The chosen neurons and `draws` random sets of each kind.
pub fn with_controls(setting: Setting, kind: Kind, draws: u64) -> impl Iterator<Item = Condition> {
    let random = (0..draws).flat_map(|d| [Which::LayerMatched(d), Which::SizeMatched(d)]);
    std::iter::once(Which::Chosen)
        .chain(random)
        .map(move |which| Some((setting, kind, which)))
}

/// What the held-out run does, in this order: first what the pass marks need, then
/// everything secondary.
pub fn held_out_conditions(setting: Setting, draws: u64) -> Vec<Condition> {
    let equal = (0..draws).map(Which::EqualStrength);
    let added = std::iter::once(Which::OtherGroup).chain(equal);
    std::iter::once(None)
        .chain(with_controls(setting, Kind::Mean, draws))
        .chain(with_controls(setting, Kind::Zero, draws))
        .chain(added.map(|which| Some((setting, Kind::Mean, which))))
        .collect()
}

/// What the checks added after validation need.
pub struct Extra {
    /// Strength of each neuron where sums are answered, on the find set; see
    /// [`phineas_core::scoring::answer_strength`].
    pub strength: Vec<f64>,
    pub other_group: NeuronSet,
}

impl Extra {
    pub fn total(&self, set: &NeuronSet) -> f64 {
        set.indices().map(|i| self.strength[i]).sum()
    }
}

/// Seeds of the random sets of one setting in one phase. The number of a draw picks a
/// stream of random numbers within its seed.
pub struct Seeds {
    pub layer_matched: u64,
    pub size_matched: u64,
    pub equal_strength: u64,
}

/// Everything known about each neuron from the find set.
pub struct NeuronMap {
    pub mean: Vec<f32>,
    /// Mean absolute value times the length of the `down_proj` column.
    pub write_size: Vec<f32>,
    pub contrast: Vec<f64>,
    pub damage: Vec<f64>,
    pub neurons_per_layer: usize,
    /// Only loaded for the held-out run and its rehearsal.
    pub extra: Option<Extra>,
}

/// Very large at position 0 whatever the prompt says; see `docs/METHODS.md`.
pub const OUTLIERS: [(usize, usize); 3] = [(2, 813), (3, 2247), (21, 567)];

impl NeuronMap {
    pub fn chosen(&self, setting: Setting) -> AnyResult<NeuronSet> {
        let (scores, ranking) = match setting.method {
            Method::ActivationContrast => (&self.contrast, Ranking::Absolute),
            Method::PredictedDamage => (&self.damage, Ranking::Signed),
        };
        let width = self.neurons_per_layer;
        Ok(top(scores, width, setting.neurons, ranking)?)
    }

    /// `phase` keeps the random sets of the validation and held-out runs apart.
    pub fn seeds(&self, setting: Setting, phase: Phase) -> AnyResult<Seeds> {
        let place = Setting::all().position(|s| s == setting);
        let place = place.ok_or("unknown setting")? as u64;
        let first = SEED * 1000 + phase as u64 * 100 + place * 2;
        Ok(Seeds {
            layer_matched: first,
            size_matched: first + 1,
            equal_strength: first + 50,
        })
    }

    /// The neurons of a condition.
    pub fn set(&self, setting: Setting, which: Which, phase: Phase) -> AnyResult<NeuronSet> {
        let chosen = self.chosen(setting)?;
        let seeds = self.seeds(setting, phase)?;
        let extra = || self.extra.as_ref().ok_or("strength was not loaded");
        Ok(match which {
            Which::Chosen => chosen,
            Which::LayerMatched(draw) => layer_matched(&chosen, seeds.layer_matched, draw)?,
            Which::SizeMatched(draw) => {
                size_matched(&chosen, &self.write_size, seeds.size_matched, draw)?
            }
            Which::EqualStrength(draw) => {
                strength_matched(&chosen, &extra()?.strength, seeds.equal_strength, draw)?
            }
            Which::OtherGroup => extra()?.other_group.clone(),
        })
    }

    /// The strongest neurons where sums are answered that are not in the largest group
    /// of the same method, with as many in each layer as the chosen set.
    pub fn other_group(&self, setting: Setting, strength: &[f64]) -> AnyResult<NeuronSet> {
        let largest = Setting {
            neurons: GROUP_SIZES[3],
            ..setting
        };
        let (chosen, left_out) = (self.chosen(setting)?, self.chosen(largest)?);
        let width = self.neurons_per_layer;
        let mut picked = Vec::with_capacity(chosen.len());
        for (layer, wanted) in chosen.layers().iter().enumerate() {
            let mut others: Vec<usize> = (0..width)
                .filter(|&neuron| !left_out.contains(layer, neuron))
                .map(|neuron| layer * width + neuron)
                .collect();
            others.sort_by(|&a, &b| strength[b].total_cmp(&strength[a]).then(a.cmp(&b)));
            picked.extend(others.into_iter().take(wanted.len()));
        }
        Ok(NeuronSet::new(chosen.layers().len(), width, picked)?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Validation = 1,
    HeldOut = 2,
}

/// How the model did on one task, in file order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marks {
    pub correct: Vec<bool>,
    pub log_prob: Vec<f64>,
}

/// The raw result of one condition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub condition: Condition,
    /// What was switched off, to check that it can be drawn again.
    pub neurons_sha256: Option<String>,
    /// Known position-0 outliers in the set, as (layer, neuron).
    pub outliers: Vec<(usize, usize)>,
    /// Total write size of the set, as a share of the chosen set's.
    pub write_size_ratio: Option<f64>,
    /// Number of neurons in the set. The validation run did not record this or the next.
    pub neurons: Option<usize>,
    /// Total strength where sums are answered, as a share of the chosen set's.
    pub strength_ratio: Option<f64>,
    pub seconds: f64,
    pub tasks: BTreeMap<String, Marks>,
    /// Loss per predicted token of each text, in nats.
    pub text_loss: Vec<f64>,
}

enum Work<'a> {
    Questions(usize, &'a Pack),
    Text(usize, &'a [u32]),
}

impl Work<'_> {
    fn tokens(&self) -> usize {
        match self {
            Self::Questions(_, pack) => pack.input().ids().len(),
            Self::Text(_, ids) => ids.len(),
        }
    }
}

enum Answer {
    Marks(Vec<Mark>),
    Loss(f64),
}

/// Run one condition on every prompt, on `workers` threads. The number of threads
/// does not affect the result.
pub fn run(
    model: &Model,
    map: &NeuronMap,
    prompts: &Prompts,
    condition: Condition,
    phase: Phase,
    workers: usize,
) -> AnyResult<Outcome> {
    let start = std::time::Instant::now();
    let (set, ratio, strength_ratio, ablation) = match condition {
        None => (None, None, None, None),
        Some((setting, kind, which)) => {
            let set = map.set(setting, which, phase)?;
            let size = |s: &NeuronSet| s.total(&map.write_size);
            let chosen = map.chosen(setting)?;
            let ratio = size(&set) / size(&chosen);
            let extra = map.extra.as_ref();
            let strength_ratio = extra.map(|e| e.total(&set) / e.total(&chosen));
            let ablation = match kind {
                Kind::Mean => Ablation::mean(&set, &map.mean)?,
                Kind::Zero => Ablation::zero(&set),
            };
            (Some(set), Some(ratio), strength_ratio, Some(ablation))
        }
    };

    let tasks = prompts.tasks.iter().enumerate();
    let mut work: Vec<Work> = tasks
        .flat_map(|(i, t)| t.packs.iter().map(move |p| Work::Questions(i, p)))
        .chain(
            prompts
                .texts
                .iter()
                .enumerate()
                .map(|(i, t)| Work::Text(i, t)),
        )
        .collect();
    // Longest first, so that no thread is left with a long one at the end.
    work.sort_by_key(|w| std::cmp::Reverse(w.tokens()));
    let answers = in_parallel(&work, workers, |work| match work {
        Work::Questions(_, pack) => mark(model, pack, ablation.as_ref()).map(Answer::Marks),
        Work::Text(_, ids) => {
            let loss = text_loss(model, ids, ablation.as_ref())?;
            Ok(Answer::Loss(loss / (ids.len() - 1) as f64))
        }
    })?;

    let mut marks: Vec<Vec<Option<Mark>>> = prompts
        .tasks
        .iter()
        .map(|t| vec![None; t.groups.len()])
        .collect();
    let mut losses = vec![f64::NAN; prompts.texts.len()];
    for (work, answer) in work.iter().zip(answers) {
        match (work, answer) {
            (Work::Questions(task, pack), Answer::Marks(got)) => {
                for (member, mark) in pack.members().iter().zip(got) {
                    marks[*task][member.index()] = Some(mark);
                }
            }
            (Work::Text(i, _), Answer::Loss(loss)) => losses[*i] = loss,
            _ => return Err("an answer does not fit its work".into()),
        }
    }
    let named = prompts.tasks.iter().zip(marks);
    let tasks = named
        .map(|(task, marks)| {
            let marks: Option<Vec<Mark>> = marks.into_iter().collect();
            let marks = marks.ok_or("a question was not marked")?;
            let marks = Marks {
                correct: marks.iter().map(|m| m.correct).collect(),
                log_prob: marks.iter().map(|m| m.log_prob).collect(),
            };
            Ok((task.name.to_owned(), marks))
        })
        .collect::<AnyResult<_>>()?;
    let set = set.as_ref();
    Ok(Outcome {
        condition,
        neurons_sha256: set.map(fingerprint),
        outliers: OUTLIERS
            .into_iter()
            .filter(|&(layer, neuron)| set.is_some_and(|s| s.contains(layer, neuron)))
            .collect(),
        write_size_ratio: ratio,
        neurons: set.map(NeuronSet::len),
        strength_ratio,
        seconds: start.elapsed().as_secs_f64(),
        tasks,
        text_loss: losses,
    })
}

/// SHA-256 of a set's flat indices, written in decimal and separated by commas.
pub fn fingerprint(set: &NeuronSet) -> String {
    let indices: Vec<String> = set.indices().map(|i| i.to_string()).collect();
    sha256(indices.join(",").as_bytes())
}

/// Apply `job` to every item on several threads, keeping the order.
pub fn in_parallel<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    job: impl Fn(&T) -> phineas_core::Result<R> + Sync,
) -> AnyResult<Vec<R>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some((i, item)) = {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    items.get(i).map(|item| (i, item))
                } {
                    let result = job(item);
                    if let Ok(mut results) = results.lock() {
                        results.push((i, result));
                    }
                }
            });
        }
    });
    let mut results = results.into_inner().map_err(|_| "a worker failed")?;
    results.sort_by_key(|&(i, _)| i);
    if results.len() != items.len() {
        return Err("a worker stopped early".into());
    }
    results.into_iter().map(|(_, r)| Ok(r?)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_eight_settings_and_two_controls_per_draw() {
        let settings: Vec<_> = Setting::all().collect();
        assert_eq!(settings.len(), 8);
        let conditions: Vec<_> = with_controls(settings[3], Kind::Mean, 20).collect();
        assert_eq!(conditions.len(), 41);
        assert_eq!(
            conditions[0],
            Some((settings[3], Kind::Mean, Which::Chosen))
        );
        let mut unique = conditions.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 41);
    }

    #[test]
    fn parallel_work_keeps_its_order_and_reports_errors() {
        let items: Vec<usize> = (0..200).collect();
        let doubled = in_parallel(&items, 7, |&i| Ok(i * 2)).unwrap();
        assert_eq!(doubled, (0..200).map(|i| i * 2).collect::<Vec<_>>());
        let failed = in_parallel(&items, 7, |&i| match i {
            150 => Err(phineas_core::Error::NotFinite { layer: 1 }),
            _ => Ok(i),
        });
        assert!(failed.is_err());
    }

    #[test]
    fn the_pass_marks_come_first_and_everything_else_last() {
        let setting = Setting::all().nth(4).unwrap();
        let conditions = held_out_conditions(setting, 100);
        assert_eq!(conditions.len(), 504);
        let (marks, secondary) = conditions.split_at(202);
        assert_eq!(marks[0], None);
        assert_eq!(marks[1], Some((setting, Kind::Mean, Which::Chosen)));
        let needed = |c: &Condition| match c {
            None => true,
            Some((_, kind, which)) => {
                let added = matches!(which, Which::EqualStrength(_) | Which::OtherGroup);
                *kind == Kind::Mean && !added
            }
        };
        assert!(marks.iter().all(needed) && !secondary.iter().any(needed));
        let mut unique = conditions.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 504);
    }

    fn map() -> NeuronMap {
        let size = 3 * 4864;
        let score = |k: usize| (0..size).map(|i| ((i * k) % 9973) as f64).collect();
        NeuronMap {
            mean: vec![0.0; size],
            write_size: (0..size).map(|i| (i % 77) as f32).collect(),
            contrast: score(31),
            damage: score(57),
            neurons_per_layer: 4864,
            extra: Some(Extra {
                strength: score(91),
                other_group: NeuronSet::new(3, 4864, []).unwrap(),
            }),
        }
    }

    /// Random sets differ between phases, settings, kinds and draws, but not between
    /// mean and zero ablation, and can always be drawn again.
    #[test]
    fn random_sets_are_separate_and_repeatable() {
        let map = map();
        let mut seen = std::collections::BTreeSet::new();
        let mut count = 0;
        for phase in [Phase::Validation, Phase::HeldOut] {
            for setting in Setting::all().filter(|s| s.neurons < 600) {
                for draw in 0..3 {
                    for which in [
                        Which::LayerMatched(draw),
                        Which::SizeMatched(draw),
                        Which::EqualStrength(draw),
                    ] {
                        let set = map.set(setting, which, phase).unwrap();
                        assert_eq!(set, map.set(setting, which, phase).unwrap());
                        if which != Which::EqualStrength(draw) {
                            assert_eq!(set.len(), setting.neurons);
                        }
                        seen.insert(fingerprint(&set));
                        count += 1;
                    }
                }
            }
        }
        assert_eq!(seen.len(), count);
    }

    #[test]
    fn the_other_group_is_strong_and_was_never_picked() {
        let map = map();
        let setting = Setting::all().nth(4).unwrap();
        let strength = &map.extra.as_ref().unwrap().strength;
        let group = map.other_group(setting, strength).unwrap();
        let chosen = map.chosen(setting).unwrap();
        let largest = map.chosen(Setting::all().nth(7).unwrap()).unwrap();
        for (layer, (got, wanted)) in group.layers().iter().zip(chosen.layers()).enumerate() {
            assert_eq!(got.len(), wanted.len());
            assert!(!got.is_empty());
            let of = |n: usize| strength[layer * 4864 + n];
            let weakest = got.iter().map(|&n| of(n)).fold(f64::INFINITY, f64::min);
            for n in (0..4864).filter(|n| !got.contains(n)) {
                assert!(largest.contains(layer, n) || of(n) <= weakest);
            }
            assert!(got.iter().all(|&n| !largest.contains(layer, n)));
        }
    }
}
