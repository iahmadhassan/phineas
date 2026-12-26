# Methods

**Status: no experiment has been run.** Only the Hugging Face reference data
exists. This is the plan the first experiment will follow. "Open" means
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

- In layers 2, 3 and 21, one neuron each (813, 2247 and 567) reaches between
  1,043 and 1,753 at position 0, and at most two others pass 100. No later
  position in those layers goes above 50.
- In layers 2 to 18, 20 and 21, position 0 looks almost the same whatever the
  prompt says (cosine similarity above 0.99 between prompts). For last tokens it
  is below 0.2.
- Including position 0 would move a prompt's mean activation vector by a median
  of 14.7 times its own length in layer 2, 10.5 in layer 3 and 1.8 in layer 21.
- In most other layers position 0 is smaller than later positions, not larger.

A single-token prompt has no later positions, so its means are undefined and
must be marked as such, never stored as 0 or NaN.

### Also open, with no default yet

- The score used for ranking, including how activations are combined over tokens.
- The effect measure, such as the change in loss or in the correct answer's
  log-probability.
- How many neurons to ablate at once.
- The prompt sets and their sizes.

These must be fixed before the held-out set is used.

## Ablation (open)

Proposed default: report both kinds, applied to `a` at every token.

- **Mean ablation (primary):** replace `a` with that neuron's mean, computed on
  the find set only.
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

**Status: not done yet.** The reference data and limits exist. The Rust model
does not.

Before any scan is trusted, our model's outputs must match the official Hugging
Face implementation within a stated tolerance, on the same token IDs, weights
and number format. The check will cover:

- the logits at every token position
- the activations `a` in every layer
- the logits under the same ablation in both implementations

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

## Reporting

- Fixed random seeds, stored with each result.
- Results saved as JSON, with the model revision, settings and code version.
- Negative results are reported as plainly as positive ones.
