# Design

**Status: the model runs, can be scanned, and can have neurons switched off.** The
commands `map` and `ablate` and the browser view are planned. The table below says what
exists.

## Goals

- Show what different neurons inside an open-source LLM do.
- Test each claim by switching the neurons off and comparing with matched random
  ablations.
- Let someone else reproduce a result from its saved JSON, seed and code version.
- Run on an ordinary CPU, with an NVIDIA GPU as an option. The first model is
  `Qwen/Qwen2.5-0.5B`.

## Non-goals

- Training or fine-tuning models.
- A general-purpose or fastest-possible inference engine.
- Other models or other kinds of GPU, for now.
- Claims about biological brains. The name is an analogy.

## Architecture

    phineas-cli  ──depends on──>  phineas-core
    (arguments, output)           (model, recording, ablation, statistics)

`phineas-core` never depends on the CLI or the UI.

| Part | Job | State |
| --- | --- | --- |
| `phineas-core::model` | Load weights and run the model | Exists |
| `phineas-core::recording` | Record neuron activations | Exists |
| `phineas-core::questions` | Mark the model's answers, pack questions together | Exists |
| `phineas-core::scoring` | Score neurons for one task against others | Exists |
| `phineas-core::ablation` | Switch neurons off, draw random controls | Exists |
| `phineas-core::statistics` | Compare with random controls, confidence intervals | Exists |
| `phineas-core::Error` | Typed errors for the library | Exists |
| `phineas scan` | Run prompts and save activations | Exists |
| `addition` example | Run the first experiment, for developers | Exists |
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
- **Engine:** our own Qwen2 forward pass on `candle-core` and `candle-nn`. We need
  to read, and later overwrite, the value entering `down_proj` for any neuron at
  any token. We checked the source of `candle-mi` 0.2.4 and did not use it
  because:
  - its `MlpAct` hook covers that value, but only its `plain` backend fires it,
    not the one that runs Qwen
  - its edits replace a whole tensor or a whole token row, not one neuron
  - `from_pretrained` takes a model name but no commit hash

  The cost is that any bugs in the forward pass are ours, so it must pass the
  Hugging Face comparison in `METHODS.md` before a scan is trusted.
- **Supported models:** Qwen2 with causal attention, tied embeddings, one weights
  file and no sliding window or stretched positions. Anything else is refused
  before its weights are downloaded.
- **Precision:** weights are converted to f32. RMSNorm adds up squares in f64 and
  rotary angles are computed in f64, which only reduces rounding error.
- **Pinned models:** only a full commit hash is accepted, never a branch name.
- **Scan output:** four arrays per prompt in a safetensors file (value at
  position 0, value at the last token, and the mean and mean absolute value over
  every token except position 0), and a JSON file that describes them. The JSON
  file is written last, so if it exists the results are complete.
- **Packing:** questions that share their worked examples run as one sequence with a
  mask that keeps them apart. This is about three times fewer tokens, and needs no
  key-value cache.
- **Gradients:** candle's fast softmax and rotary embedding cannot be differentiated,
  so a gradient run uses the same formulas written with basic operations. Its `matmul`
  also works out a gradient for every weight, which we do not need, and keeps them all. Our
  own version leaves them out. On the CPU the results were the same to the last bit in our
  test with 14 questions, and it needed 3.5 GiB instead of 7.5 GiB.
- **The first experiment is an example program,** not a command. What it needed from
  the library is general, and the commands will be designed once it has a result.
- **Threads:** one per physical core by default. On an i7-11800H, 8 threads were
  about a third faster than 16, and results were byte-for-byte identical with 1,
  4, 8, 12 and 16. A different processor may round differently.
- **GPU:** through candle's CUDA backend, behind the `cuda` feature, which is off by
  default. The device is chosen by the user and never changes by itself, is saved with
  every result, and must stay the same within one experiment. CI has no GPU, so
  `tools/check_gpu.sh` runs those checks by hand.
- **One queue of GPU work:** by default candle gives each thread its own. In theory a
  thread could then use weights that another is still copying to the GPU. We never saw it
  happen, but one queue for all threads rules it out. For a similar reason, loading a
  model on a GPU ends with one tiny run, for the kernels that ordinary runs use: candle
  loads each kernel on first use, and two threads doing that at once could unload one that
  is still running.
- **Prompt length:** at most 4,096 tokens, because attention memory grows with
  the square of the length. Above 270 tokens `scan` warns that results are not
  verified yet.
- **Exit codes:** 0 for success, 1 when a command fails, 2 for a usage error.
- **Unsafe code:** denied by default. An exception needs a written reason and
  tests. There is one, in the CLI: setting `RAYON_NUM_THREADS` at startup, the
  only way to tell candle how many threads to use.

## Open

- How to store every token's activations, if an experiment needs them. One token
  is about 467 KB.
