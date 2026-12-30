# Methods

**Status: the first experiment is finished, and all five pass marks were met on the
held-out set.** The [README](../README.md#first-result-two-digit-addition) gives the
result with its limits. The model can be scanned, and matches
Hugging Face on prompts of up to 270 tokens. The first experiment is defined
[below](#first-experiment-two-digit-addition), with its pass marks. "Open" means
undecided. A "proposed default" is what we use first, and an experiment has to
confirm it.

## Data

Prompts are split once, before any scan, with a fixed seed:

- **Find set:** used to score neurons and compute means.
- **Validation set:** used to choose settings, such as the scoring method and how
  many neurons to ablate.
- **Held-out set:** used once, at the end, to measure effects. Never tune on it.

## What we measure

### Neuron activation (open)

Proposed default: the value entering `down_proj` in Qwen's gated MLP,

    a = act(gate_proj(x)) * up_proj(x)

with one value per neuron per token. `act` is SiLU. The first model has
24 layers x 4,864 neurons = 116,736 neurons.

**Sign.** `a` can be positive or negative. The sign means nothing alone:
negating a neuron's `up_proj` row and its `down_proj` column flips it and leaves
the model unchanged. The proposed handling is:

- Compute each neuron's score from signed activations.
- Rank by the absolute value of the score, so both directions count equally. A
  score that predicts *damage* is the exception: its sign says whether ablation
  hurts or helps, so it is ranked from most to least damage.
- Store and report the sign next to the rank.
- Also report mean `|a|`. A neuron that is strongly positive on some tokens and
  strongly negative on others can average to near zero and be missed by the
  ranking.

**First token.** Means leave out position 0, and its value is stored separately.
In the reference data (10 prompts, from
`results/reference/qwen2.5-0.5b.json`):

- In layers 2, 3 and 21, one neuron each (813, 2247 and 567) is between 1,007
  and 1,753 in size at position 0 in every prompt, and at most two others pass
  100. No later position in those layers goes above 50.
- In layers 2 to 18, 20 and 21, position 0 looks almost the same whatever the
  prompt says (cosine similarity above 0.99 between prompts). For last tokens it
  is below 0.2.
- Including position 0 would move a prompt's mean activation vector by a median
  of 14.7 times its own length in layer 2, 10.5 in layer 3 and 1.8 in layer 21.
- In most other layers position 0 is smaller than later positions, not larger.

A single-token prompt has no later positions, so its means are undefined.
`phineas scan` leaves out its row in the mean arrays and sets `mean_row` to null
in the JSON file, so it is never stored as 0 or NaN.

**Known position-0 outliers.** These neurons are huge at position 0 whatever the
prompt says:

| Layer | Neuron | Largest value seen at position 0 |
| --- | --- | --- |
| 2 | 813 | -1,742 |
| 3 | 2247 | -1,043 |
| 21 | 567 | -1,753 |

If one is ever chosen, or drawn as a random control, the result must say so.

### Decided for each experiment

The score used for ranking, the effect measure, the number of neurons and the
prompt sets are fixed for each experiment, before its held-out set is used.

## Ablation (open)

Proposed defaults:

- **Ablate at positions 1 and later, never at position 0.** The outliers above
  suggest that position 0 does a different job. A single-token prompt therefore
  has nothing to ablate and cannot be used to measure an effect.
- **Compute ablation means without position 0,** on the find set only. Each neuron
  has one mean, used for every task. Every prompt type counts equally, and so does
  every prompt within a type. A mean from one type alone would leave part of that
  type's signal in place.

Report both kinds of ablation:

- **Mean ablation (primary):** replace `a` with that neuron's mean.
- **Zero ablation:** replace `a` with 0. This can push the model into states it
  never normally reaches, so it is the secondary measure.

## Random controls (open)

Every ablation is compared with random ablations of the same size. Proposed
defaults:

- **Layer-matched (always):** each random set has the same number of neurons in
  each layer as the chosen set.
- **Activation-matched (stricter, also run):** the random neurons are in the same
  layer and also have a similar *write size*: mean `|a|` on the find set times the
  length of the neuron's `down_proj` column. Mean `|a|` alone is arbitrary, because
  doubling a neuron's `up_proj` row and halving its `down_proj` column changes it
  and leaves the model the same. Each chosen neuron, in random order, is replaced
  by one of the 50 closest neurons still available, picked at random. Every draw
  reports how its total write size compares with the chosen set's.
- **Number of draws:** at least 20 for early runs and 100 for published results.
- **Random sets never include chosen neurons.**

With `n` draws, the smallest p-value this comparison can give is `1 / (n + 1)`:
about 0.048 for 20 draws and 0.0099 for 100.

## Uncertainty (open)

Proposed defaults:

- Show the full distribution of random-ablation effects, not only its mean.
- Give bootstrap confidence intervals over prompts. Resample whole prompts,
  because tokens within a prompt are not independent.
- Choose neurons on the find set, settings on the validation set, and measure
  effects only on the held-out set.
- Correct for multiple testing before claiming that any individual neuron is
  significant. The correction method is open. With 116,736 neurons, 100 random
  draws are far too few to support such a claim under a Bonferroni correction.

These intervals cover variation between held-out prompts. They do not cover how
the chosen neurons would change with a different find set.

## First experiment: two-digit addition

**Question:** does Qwen2.5-0.5B have a group of MLP neurons that matters more for
adding two-digit numbers than for other things? "Not met" is a valid answer.

### Frozen on 2026-12-26

Everything in this section was written before any neuron was scored and before the
validation set was used. A throwaway check of baseline accuracy came first, on 200
number pairs that are kept out of the validation and held-out sets.

### Prompts

| Type | Example of the question | Find | Validation | Held-out |
| --- | --- | --- | --- | --- |
| Sums | `17 + 25 = ` | 200 | 200 | 300 |
| Copying (number control) | `17 \| 25 = `, answer 17 | 200 | 200 | 300 |
| Language (language control) | `Today I walk. Yesterday I` | 100 | 100 | 200 |
| Ordinary text | 128 tokens of WikiText-2 | 32 | 32 | 48 |

- Every question follows two worked examples of its own kind.
- Sums use two numbers from 10 to 89 with a total of at most 99. `a + b` and
  `b + a` count as the same question. Copying uses the same pairs as sums.
- No question, country, verb, noun or article appears in more than one split.
- Sums, copying and language must each reach 70% baseline accuracy on the
  validation set.

An answer is **correct** if the most likely token is right at every step of the
answer and the next most likely token does not continue it with a letter or digit.
We also record the log-probability of the answer.

### Scoring, on the find set

Both methods use only the positions that predict an answer token. The worked
examples differ between tasks, so a mean over the whole prompt would pick up that
difference.

- **Activation contrast.** Average the neuron over those positions in each
  question. Compare sums with copying, and sums with language, each as a
  difference in means divided by the pooled standard deviation. If the two have
  the same sign the score is the smaller one, otherwise it is 0. Rank by absolute
  value.
- **Predicted damage.** For each question, add up `(a - mean) x gradient` over
  those positions, where the gradient is that of the answer's log-probability.
  This estimates the log-probability lost under mean ablation. The score is the
  average over sums minus the larger average over copying and language, or minus 0
  if both are negative. Rank from highest to lowest.

Group sizes are 117, 584, 1,167 and 2,335 neurons (0.1%, 0.5%, 1% and 2%).

### Measures

- **Relative drop** of a task: `1 - accuracy / baseline accuracy`.
- **Gap:** the relative drop on sums minus the larger of those on copying and
  language.
- **Net** drop: the relative drop minus the mean relative drop of the random sets,
  using whichever kind of random set does more damage. The net gap is the same as
  the gap, with net drops.
- **Text loss:** mean loss per predicted token, in nats.
- **Intervals:** 95% percentile bootstrap, 10,000 resamples of whole questions.
  Sums and copying questions with the same number pair are resampled together.

### Choosing one setting, on the validation set

Each of the 8 settings (2 methods x 4 sizes) gets mean ablation and 20 random sets
of each kind. A setting **shows a gap** if all of these hold:

- its gap is larger than in all 20 random sets of each kind
- its net gap is above 0, and so is the whole 95% interval
- text loss rises by at most 0.1

Among those, take the largest net gap. Ties go to the smaller group, then to
activation contrast. **If no setting shows a gap, the experiment stops there**, the
held-out set is not used, and no scoring method is added to rescue it.

### Pass marks, on the held-out set

Mean ablation decides, with 100 random sets of each kind. All must hold, otherwise
the result is "not met".

| Mark | Requirement |
| --- | --- |
| Real | The relative drop on sums is larger than in at least 96 of 100 random sets, for both kinds. Ties count against us. |
| Large | The net drop on sums is at least 30%. |
| Specific: tasks | For copying and for language, the 95% interval of `its relative drop - half the relative drop on sums` is entirely below 0. |
| Specific: gap | The gap is larger than in at least 96 of 100 random sets, for both kinds. Ties count against us. |
| Specific: text | Text loss rises by at most 0.1 per token, which makes perplexity about 10% worse. |

96 and not 95, because beating 95 of 100 gives p = 6/101 = 0.059, and 96 gives
0.0495.

Zero ablation is reported next to it, with the same random sets, and decides
nothing.

### Secondary: other formats

Reported only, never part of the pass marks. On the held-out set, with the same
neurons and random sets:

- sums in words, `17 plus 25 is `
- two-digit subtraction with an answer of 0 or more, `47 - 35 = `

A format is used only if its baseline accuracy on validation questions is at least
70%. Otherwise it is reported as not testable.

### The held-out run

It runs once and cannot resume. It saves raw results before any score is worked
out. If it crashes it is not restarted.

### What a pass would not show

- It would be about two-digit addition in one format, not arithmetic in general.
- The chosen neurons might only detect the `+` sign. The copying control does not
  rule that out.

## Correctness

**Status: passed on 2026-12-26** for the unmodified model and under ablation, on 11
prompts of 1 to 270 tokens, 659 in total. **Not passed on longer prompts** (see
below).

Before any scan is trusted, our model's outputs must match the official Hugging
Face implementation within a stated tolerance, on the same token IDs, weights
and number format. The check covers:

- the logits at every token position: passed
- the activations `a` in every layer: passed
- the logits and activations under the same ablation in both implementations: passed

Result, from `results/reference/rust-comparison.json`:

- Token IDs are identical, and the top token agrees at all 659 positions.
- The largest share of any limit used is 0.41, by the largest difference in
  layer 9.
- For information, Rust against f64: depending on the layer, its mean error is
  between 0.98 and 1.10 times that of Hugging Face's own f32 run. Its largest
  error is up to 1.29 times.

To run it again, see `tools/reference/README.md`.

**Under ablation**, against the same frozen limits, from
`results/reference/rust-ablation-comparison.json`:

- Four sets of neurons (117, 584 in one layer, 2,335, and one with the three known
  outliers), each with zero and mean ablation. The largest share of any limit used is
  0.69, and the top token agrees at all 659 positions in every case.
- Two cases that are wrong on purpose are rejected: one neuron index off by one
  (7,208 times a limit), and position 0 ablated too (1,216 times).

**Packing.** Questions with the same worked examples run together. They cannot attend
to each other, and each keeps the positions it would have alone. On the 500 questions
of the find set, packed and one-at-a-time runs give the same answers, with and without
ablation, and use at most 0.56 of any limit.

**Gradients**, used by one scoring method, match Hugging Face on four questions. Their
limit follows the same rule as below and was worked out before the comparison. The
largest share used is 0.50.

**On a GPU**, added on 2026-12-30: the same checks, prompts and frozen limits, from the two
`-cuda.json` files next to the ones above. Every check passes, and the largest share of
any limit used is 0.57, in packing. An experiment must stay on one device, because the CPU
and the GPU round differently. The first experiment ran on the CPU.

### Tolerance (approved and frozen, 2026-12-26)

Fixed before any comparison with Rust. It must not be loosened to get a pass.

The Rust model is compared with Hugging Face's eager attention in f32. **Each
limit is 4 times the f32 rounding error of Hugging Face itself**, measured as the
larger of eager-f32 vs f64 and sdpa-f32 vs f64. It applies separately to:

- the logits: largest difference 7.2e-4, mean difference 1.8e-5
- each layer's activations over all positions, largest and mean
- each layer's activations without position 0, largest and mean, because the
  huge values at position 0 would otherwise hide errors elsewhere

The per-layer limits are in `results/reference/qwen2.5-0.5b.json`. Every limit
must hold, and token IDs must be identical.

**Why f64 and not eager vs sdpa.** Those two share most of their code, so their
rounding errors largely cancel. In layer 2 they differ by at most 3.1e-5, but
each is 1.35e-3 away from f64. Limits of 4 times the eager-vs-sdpa difference
would have rejected every correct run in the table below, in six of 24 layers.

**Why 4.** Two correct f32 programs can each be one rounding error away from f64
in opposite directions, which gives 2. The other 2 is a judgement: it allows for
arithmetic done in a different order.

**Does it work?** `tools/reference/check_limits.py` tests the limits on Hugging
Face alone:

| Case | Share of limit used | Result |
| --- | --- | --- |
| Correct, older CPU instructions or 1 thread | 0.41 at most | passes |
| Wrong norm epsilon (1e-5) in one layer | 3.1 | fails |
| RoPE base 1% too small | 179 | fails |
| Wrong norm epsilon everywhere | 13,592 | fails |
| RoPE base 10,000 instead of 1,000,000 | 61,326 | fails |

The limits cannot catch a mistake whose effect is about the size of rounding
error.

**Top token.** If every logit is within `e` of the reference, two logits can swap
order only when the reference gap between them is at most `2e`, not `e`. So:

- A different top token where the reference gap is above `2e` is a failure.
- At or below `2e` it is a tie. It is listed with its gap and counted
  separately, never as agreement.

With `e` = 7.2e-4, `2e` is 1.4e-3. The smallest gap in the reference data is
2.3e-3, so on these prompts the top token must agree at all 659 positions.

### Longer prompts (open)

`phineas scan` accepts up to 4,096 tokens, but the limits were measured on prompts
of at most 270. In a one-off check on another text, cut to four lengths, they are
exceeded from 1,024 tokens. Each number is the largest share of any activation
limit, so above 1 is over:

| Tokens | Rust vs HF f32 | Layers over | Rust vs f64 | HF f32 vs f64 |
| --- | --- | --- | --- | --- |
| 270 | 0.71 | 0 | 0.62 | 0.58 |
| 512 | 0.93 | 0 | 0.63 | 0.90 |
| 1,024 | 2.05 | 2 | 0.61 | 2.38 |
| 2,048 | 3.71 | 16 | 0.64 | 3.30 |

At 2,048 tokens the logits are also just over, at 1.06. The top token agrees at
every position.

The growing error is Hugging Face's, not ours. It computes rotary angles in f32,
which gets less accurate at later positions. With only those angles computed in
f64, its f32 run stays within 0.79 of the limits at every length. Rust already
computes them in f64.

The limits stay frozen, and `phineas scan` warns about prompts over 270 tokens. A
separate check for them is planned: Rust against f64, on new texts, because the
text above has already been seen. Its pass criteria are open and must be fixed
before it is run.

## Notes on the first experiment

Added after its section was frozen. They explain it and change nothing in it.

- The pooled standard deviation in the activation contrast is `sqrt((v1 + v2) / 2)`,
  where `v1` and `v2` are the two variances. Weighting by the number of questions
  would differ for language, which has fewer.
- Two values that differ by less than 1e-9 are a tie.
- 578 probed pairs are left out, not 200: the baseline check used three sets of 200
  pairs, some of them repeated.

### Correction, 2026-12-29: some nouns are in more than one split

The frozen section says that no noun appears in more than one split. That is wrong for
the answers to the language questions of the form "X is a kind of Y". The audit after the
held-out run found it.

- Nine categories (Y) are answers in more than one split. Bird, fruit, hat, insect and
  vegetable are in all three. Dog and fish are in find and held-out. Flower and tree are
  in validation and held-out.
- This touches 41 of the 200 held-out language questions.
- The things asked about (X) never repeat, and no whole question does.

Language is a control, so this does not touch the sums. The prompts, the pass marks and
the results are unchanged.

### Limits found on the validation set, before the held-out run

- **The frozen random controls are weak where the answer is written.** Write size is
  averaged over whole prompts. Measured only at the rows that predict the answer,
  size-matched sets are 0.14 to 0.21 times as strong as the chosen set. So "Real" is
  easier to meet than it looks.
- **The group is not unique.** 117 other neurons that are very active on sums, all
  outside the top 2,335 by predicted damage, took sums from 97.5% to 16.5%.
- **Copying is an easy control.** A model that falls back to repeating one of its
  inputs still copies correctly, so copying cannot show that kind of damage.

So a pass would mean that switching this group off removes two-digit addition and
spares these controls. It would not mean that the group is unique, or that it computes
the sum.

### Two more checks: secondary, added after validation, before held-out

Both came from the limits above. **They are never part of the pass marks.** They use
mean ablation, and run every task and format that the chosen neurons get.

*Strength* of a neuron is `|a - mean|` times the length of its `down_proj` column,
averaged over the rows that predict the answer and then over the 200 sums of the find
set. It ignores direction, so it is the most that a set could do, not what it does.

1. **100 random sets of equal strength.** In each layer, neurons outside the chosen set
   are put in random order and added until together they are at least as strong as the
   chosen ones in that layer. Such a set has about 1,800 neurons, not 117. We report
   how many of the 100 the chosen set beats on the drop on sums and on the gap, with all
   100 values.
2. **The other group of 117 neurons.** In each layer, as many neurons as the chosen set
   has: the strongest ones that are not in the top 2,335 by predicted damage. They were
   picked for being strong on sums, so they are not a neutral control. They get the same
   measures as the chosen set, against the random sets that were drawn for the chosen
   set. Those are not matched in size to this group, which writes about 1.5 times as
   much, so its net numbers are only a rough guide.

`results/addition/secondary.json` fixes both: the seed (20261226258, with the number of
the draw as the stream), a hash of each of the 100 sets, and the list and hash of the
other group. The runner refuses to start if any of it differs.

An earlier look on the validation set, with 20 other random sets of equal strength, left
sums at 92.2% on average and 71.5% at worst.

### The held-out run may resume

Decided after validation and before the held-out run. The frozen section says that the
run cannot resume. That is replaced by: it starts once, and after a crash or a power cut
it goes on after the last saved condition, with the same program and inputs. It never
starts over. This cannot change a result, because the conditions and their order are
fixed, each one gives the same result every time, and no score is shown before the end.

What the pass marks need runs first. Zero ablation, the other group and the sets of
equal strength follow, in that order.

## Reporting

- Fixed random seeds, stored with each result.
- Results saved as JSON, with the model revision, settings and code version.
- Negative results are reported as plainly as positive ones.
