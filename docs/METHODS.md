# Methods

**Status: nothing here has been run.** This is the plan the first experiment
will follow. "Open" means undecided. A "proposed default" is what we will use
first, and the experiment has to confirm it.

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

**Status: not done yet.**

Before any scan is trusted, our model's outputs must match the official Hugging
Face implementation within a stated tolerance, on the same token IDs, weights
and number format. The check will cover:

- the logits at every token position
- the activations `a` in every layer
- the logits under the same ablation in both implementations

**Tolerance: open.** It will be written here, with the reason for it, before the
comparison is run. It must not be loosened to get a pass.

## Reporting

- Fixed random seeds, stored with each result.
- Results saved as JSON, with the model revision, settings and code version.
- Negative results are reported as plainly as positive ones.
