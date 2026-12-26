# Methods

**Status: no experiment has been run.** The model can be scanned, and matches
Hugging Face on prompts of up to 270 tokens. This is the plan the first
experiment will follow. "Open" means
undecided. A "proposed default" is what we will use first, and the experiment
has to confirm it.

## Data

Prompts are split once, before any scan, with a fixed seed:

- **Find set:** used to choose neurons, compute means and make every tuning
  decision.
- **Held-out set:** used only to measure effects. Never tune on it.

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
- Rank by the absolute value of the score, so both directions count equally.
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

### Also open, with no default yet

- The score used for ranking, including how activations are combined over tokens.
- The effect measure, such as the change in loss or in the correct answer's
  log-probability.
- How many neurons to ablate at once.
- The prompt sets and their sizes.

These must be fixed before the held-out set is used.

## Ablation (open)

Proposed defaults:

- **Ablate at positions 1 and later, never at position 0.** The outliers above
  suggest that position 0 does a different job. A single-token prompt therefore
  has nothing to ablate and cannot be used to measure an effect.
- **Compute ablation means without position 0,** on the find set only. Whether
  every token or every prompt counts equally in that mean is open.

Report both kinds of ablation:

- **Mean ablation (primary):** replace `a` with that neuron's mean.
- **Zero ablation:** replace `a` with 0. This can push the model into states it
  never normally reaches, so it is the secondary measure.

## Random controls (open)

Every ablation is compared with random ablations of the same size. Proposed
defaults:

- **Layer-matched (always):** each random set has the same number of neurons in
  each layer as the chosen set.
- **Activation-matched (stricter, also run):** the random neurons also have
  similar activation size, meaning mean `|a|` on the find set. How close the
  match must be is open.
- **Number of draws:** at least 20 for early runs and 100 for published results.
- Whether random sets may include chosen neurons is open.

With `n` draws, the smallest p-value this comparison can give is `1 / (n + 1)`:
about 0.048 for 20 draws and 0.0099 for 100.

## Uncertainty (open)

Proposed defaults:

- Show the full distribution of random-ablation effects, not only its mean.
- Give bootstrap confidence intervals over prompts. Resample whole prompts,
  because tokens within a prompt are not independent.
- Choose neurons on the find set and measure effects only on the held-out set.
- Correct for multiple testing before claiming that any individual neuron is
  significant. The correction method is open. With 116,736 neurons, 100 random
  draws are far too few to support such a claim under a Bonferroni correction.

These intervals cover variation between held-out prompts. They do not cover how
the chosen neurons would change with a different find set.

## Correctness

**Status: passed for the unmodified model** on 2026-12-26, on 11 prompts of 1 to
270 tokens, 659 in total. **Not passed on longer prompts** (see below), and **not
done yet under ablation.**

Before any scan is trusted, our model's outputs must match the official Hugging
Face implementation within a stated tolerance, on the same token IDs, weights
and number format. The check covers:

- the logits at every token position: passed
- the activations `a` in every layer: passed
- the logits under the same ablation in both implementations: not done yet

Result, from `results/reference/rust-comparison.json`:

- Token IDs are identical, and the top token agrees at all 659 positions.
- The largest share of any limit used is 0.41, by the largest difference in
  layer 9.
- For information, Rust against f64: depending on the layer, its mean error is
  between 0.98 and 1.10 times that of Hugging Face's own f32 run. Its largest
  error is up to 1.29 times.

To run it again, see `tools/reference/README.md`.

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

## Reporting

- Fixed random seeds, stored with each result.
- Results saved as JSON, with the model revision, settings and code version.
- Negative results are reported as plainly as positive ones.
