# Reference data

Developer tools that run the official Hugging Face Qwen2 and save its outputs,
so the Rust code can be checked against them. **The Rust tool never needs
Python.**

You need [uv](https://docs.astral.sh/uv/). It installs the pinned Python and the
CPU-only PyTorch build. The first run downloads the model (about 1 GB).

    cd tools/reference
    uv run --managed-python --locked make_reference.py
    uv run --managed-python --locked compare_reference.py
    uv run --managed-python --locked check_limits.py

Then, from the repository root, compare the Rust model with the result:

    RAYON_NUM_THREADS=8 cargo run --release -p phineas-core --example compare_reference

To check ablation, packing and gradients as well, which takes about 20 minutes and
7 GB of disk, first make the prompts in [tools/addition](../addition/README.md):

    cd tools/reference
    uv run --managed-python --locked make_ablation_reference.py
    cd ../..
    RAYON_NUM_THREADS=8 cargo run --release -p phineas-core --example compare_ablation

Both also check a GPU, with `--features cuda` before `--example` and `-- --device cuda` at
the end, or all at once with `tools/check_gpu.sh`. See [docs/GPU.md](../../docs/GPU.md).

Each check fails if any limit in `docs/METHODS.md` is exceeded, or if the reference files
have changed. The limits are frozen, so do not regenerate them to get a pass.

| File | What it holds | In git |
| --- | --- | --- |
| `prompts.jsonl` | The prompts | Yes |
| `results/raw/reference/` | Token IDs, logits and every MLP activation, for three variants | No |
| `results/reference/qwen2.5-0.5b.json` | Differences between the variants, limits, activation sizes, versions, commit hash and thread count | Yes |
| `results/reference/rust-comparison.json` | How close the Rust model is, layer by layer | Yes |
| `results/raw/reference-ablation/` | The same outputs with neurons switched off, and gradients | No |
| `results/reference/ablation.json` | The ablation cases, the gradient limit and file hashes | Yes |
| `results/reference/rust-ablation-comparison.json` | How close Rust is under ablation, packed and for gradients | Yes |
| `results/reference/rust-*-cuda.json` | The same two comparisons on a GPU | Yes |
| `results/reference/limit-checks.json` | Whether the limits accept correct variants and reject wrong ones | Yes |

The three variants are `eager-f32` (the reference), `sdpa-f32` and `sdpa-f64`.
Transformers forces f32 in the rotary embedding and RMSNorm even when the model
is loaded in f64. The f64 variant replaces those two steps with the same
formulas in f64, and stops with an error if any f32 result appears.

`make_tiny_model.py` generates the tiny random model that the Rust tests use, in
`crates/phineas-core/tests/fixtures/tiny-qwen2/`. Its limits follow the same rule.

These prompts only check that the code is correct. They are not part of the find
set or the held-out set.
