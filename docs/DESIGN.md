# Design

**Status: only the workspace, the error type and stub commands exist.**
Everything else on this page is planned.

## Goals

- Show what different neurons inside an open-source LLM do.
- Test each claim by switching the neurons off and comparing with matched random
  ablations.
- Let someone else reproduce a result from its saved JSON, seed and code version.
- Run on an ordinary CPU. The first model is `Qwen/Qwen2.5-0.5B`.

## Non-goals

- Training or fine-tuning models.
- A general-purpose or fastest-possible inference engine.
- GPU support or other models, until the first experiment has a result.
- Claims about biological brains. The name is an analogy.

## Architecture

    phineas-cli  ──depends on──>  phineas-core
    (arguments, output)           (model, recording, ablation, statistics)

`phineas-core` never depends on the CLI or the UI.

| Part | Job | State |
| --- | --- | --- |
| `phineas-core::model` | Load weights and run the model | Not started |
| `phineas-core::recording` | Record neuron activations | Not started |
| `phineas-core::ablation` | Switch neurons off, draw random controls | Not started |
| `phineas-core::statistics` | Effect sizes and confidence intervals | Not started |
| `phineas-core::Error` | Typed errors for the library | Exists |
| `phineas scan` | Run prompts and save activations | Stub |
| `phineas map` | Work out which neurons respond to what | Stub |
| `phineas ablate` | Test chosen neurons against random controls | Stub |
| Browser view | Show saved results in 3D and 2D | Not started |

The planned flow is `scan`, then `map`, then `ablate`, with each step reading
and writing files so it can be rerun and checked separately. The browser view
will only display saved results. It starts after the ablation experiment has a
result.

## Decisions

- **Errors:** the library returns `phineas_core::Error` and does not call
  `unwrap()`. Clippy enforces the second part.
- **Engine (decided, not built yet):** our own Qwen2 forward pass on
  `candle-core` and `candle-nn`. We need to read, and later overwrite, the value
  entering `down_proj` for any neuron at any token. We checked the source of
  `candle-mi` 0.2.4 and did not use it because:
  - its `MlpAct` hook covers that value, but only its `plain` backend fires it,
    not the one that runs Qwen
  - its edits replace a whole tensor or a whole token row, not one neuron
  - `from_pretrained` takes a model name but no commit hash

  The cost is that any bugs in the forward pass are ours, so it must pass the
  Hugging Face comparison in `METHODS.md` before a scan is trusted.
- **Exit codes:** 0 for success, 1 when a command fails, 2 for a usage error.
- **Unsafe code:** denied by default. An exception needs a written reason and
  tests.

## Open

- The file format for recorded activations, which may be too large for JSON.
