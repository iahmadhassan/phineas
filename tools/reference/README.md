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

| File | What it holds | In git |
| --- | --- | --- |
| `prompts.jsonl` | The prompts | Yes |
| `results/raw/reference/` | Token IDs, logits and every MLP activation, for three variants | No |
| `results/reference/qwen2.5-0.5b.json` | Differences between the variants, limits, activation sizes, versions, commit hash and thread count | Yes |
| `results/reference/limit-checks.json` | Whether the limits accept correct variants and reject wrong ones | Yes |

The three variants are `eager-f32` (the reference), `sdpa-f32` and `sdpa-f64`.
Transformers forces f32 in the rotary embedding and RMSNorm even when the model
is loaded in f64. The f64 variant replaces those two steps with the same
formulas in f64, and stops with an error if any f32 result appears.

These prompts only check that the code is correct. They are not part of the find
set or the held-out set.
