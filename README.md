<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/logo-dark.svg">
  <img src="docs/images/logo-light.svg" width="140" alt="phineas logo: a ring with an iron rod through it">
</picture>

# phineas

**Find the neurons a language model depends on, then switch them off to check.**

[![CI](https://github.com/iahmadhassan/phineas/actions/workflows/ci.yml/badge.svg)](https://github.com/iahmadhassan/phineas/actions/workflows/ci.yml)
[![Rust 1.95+](https://img.shields.io/badge/rust-1.95%2B-b7410e)](Cargo.toml)
[![Licence: MIT or Apache-2.0](https://img.shields.io/badge/licence-MIT%20or%20Apache--2.0-blue)](#licence)

[Result](#first-result-two-digit-addition) ·
[Quickstart](#quickstart) ·
[How it works](#how-it-works) ·
[Reproduce](#reproduce) ·
[Methods](docs/METHODS.md) ·
[Design](docs/DESIGN.md)

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/held-out-dark.svg">
  <img src="docs/images/held-out-light.svg" width="860" alt="Accuracy on held-out questions with 117 of 116,736 neurons switched off. The chosen group takes two-digit sums from 95.7% to 0% and subtraction from 92.0% to 11.3%. A different group takes them to 21.7% and 26.7%. Copying and language stay above 98% with both. No random group of the 200 takes sums below 74.7%.">
</picture>

phineas is a Rust tool and library for looking inside open-source language models. It
runs the model on an ordinary CPU, records every MLP neuron, and can overwrite any group
of them while the model answers.

A neuron that is active during a task may have nothing to do with it. So phineas tests
each claim by switching the neurons off, on questions that were not used to choose them,
and compares the damage with random groups of the same size.

It is named after Phineas Gage, who survived an iron rod through his skull in 1848 and
became a famous early case linking brain injury to behaviour. The logo is Φ (phi) for
Phineas, a head with an iron rod through it, and ∅, for a neuron set to zero. In code:
`(/)`.

> **Status: early experiment.** One model, one finished experiment, no release yet.
> [What works today](#status-and-roadmap) is listed below.

## First result: two-digit addition

**Does Qwen2.5-0.5B have a small group of MLP neurons that matters more for adding
two-digit numbers than for other things?** Yes, with clear limits.

We chose 117 of the 116,736 MLP neurons (0.1%) on other prompts and switched them off on
held-out questions, which were used once and only for this test.

| Questions answered correctly | Before | Chosen 117 off | A different 117 off | Lowest of 200 random groups |
| --- | --- | --- | --- | --- |
| Two-digit sums | 95.7% | **0%** | 21.7% | 74.7% |
| Two-digit subtraction (secondary) | 92.0% | **11.3%** | 26.7% | 66.7% |
| Copying a number | 99.3% | **100%** | 98.3% | 94.3% |
| Simple language questions | 98.5% | **98.5%** | 98.5% | 91.5% |

Loss on ordinary text rose by 0.013 per token. Net of the damage that random groups do,
accuracy on sums fell by 97.9% (95% interval 96.7 to 99.3). All five
[pass marks](docs/METHODS.md#pass-marks-on-the-held-out-set), fixed before the run, were
met.

**The limits matter as much as the result:**

- **It is not only about addition.** Subtraction fell from 92.0% to 11.3%.
- **The group is not the only one.** A different group of 117 neurons took sums from
  95.7% to 21.7%.
- **The random controls were weak where the answer is written**, so beating them, which
  two of the pass marks ask for, was easier than it looks. In a check added after
  validation, 100 larger random groups that are as strong there left sums at 92.7% on
  average and 78.3% at worst.
- **It covers one model and two-digit numbers only.**
- It does not show what these neurons do, only what is lost without them.

Every number comes from [`results/addition/held-out.json`](results/addition/held-out.json).
The rules are in [Methods](docs/METHODS.md#first-experiment-two-digit-addition).

## Quickstart

You need Rust 1.95 or newer and about 3 GB of free memory. The first run downloads the
model, about 1 GB, into the standard Hugging Face cache. After that no network is needed.

```bash
git clone https://github.com/iahmadhassan/phineas.git
cd phineas

cat > prompts.jsonl <<'EOF'
{"id": "capital-1", "text": "The capital of France is", "label": "geography"}
{"id": "sum-1", "text": "17 + 25 = ", "label": "arithmetic"}
EOF

cargo run --release -- scan --prompts prompts.jsonl --out results/raw/first-scan
```

This writes two files:

- `activations.safetensors` holds four numbers for each prompt and neuron: the value at
  the first token, the value at the last token, and the mean and mean absolute value over
  every token except the first. That is about 1.9 MB per prompt.
- `scan.json` records the model, commit hash and settings, and the id and length of each
  prompt. It does not hold the texts, only a checksum of the prompts file.

To read them in Python:

```python
from safetensors.numpy import load_file

last = load_file("results/raw/first-scan/activations.safetensors")["last"]
print(last.shape)  # (2, 24, 4864): prompt, layer, neuron
```

`scan` warns about prompts over 270 tokens, because results at that length are not
verified yet.

## Look at a scan

```bash
cargo run --release -- view results/raw/first-scan --prompts prompts.jsonl
```

This opens a page in your browser. Each sheet is a layer, each square is a neuron, and darker
is stronger. A short guide shows how to read it on your first visit. Click a square, or type
`3/2247` in Find, to see how that neuron compares with all others, its exact value, and where
the value is stored. A neuron's place in a sheet is only its number and means nothing else.

`--prompts` is optional. It shows the text that the model read, and works only with the same
file that was scanned.

The page works offline and needs WebGL 2 for the 3D part. Its address holds a new secret each
time, so other accounts on your computer cannot open it. If your browser cannot open the
page by itself, which can happen with browsers from Snap or Flatpak, open the address that
phineas prints. It is an early version. It shows recorded values, and strong does not mean
important.

## How it works

A neuron's value is `act(gate_proj(x)) * up_proj(x)`, the number that enters `down_proj`.
Switching a neuron off means writing its average value, or zero, over it at every token
except the first.

| Step | What happens | Prompts used |
| --- | --- | --- |
| 1. Fix the rules | Write down the measures and pass marks before any neuron is scored | None |
| 2. Choose | Score every neuron with two methods, and take groups of four sizes | Find set |
| 3. Pick one setting | Compare all eight with 20 random groups of each of two kinds | Validation set |
| 4. Test once | Compare the winner with 100 random groups of each kind | Held-out set |

Random groups have as many neurons in each layer as the chosen one. One of the two kinds
also roughly matches how much each neuron writes. If the chosen neurons do no more damage
than random ones, the claim fails, and we say so.

## Can you trust the engine?

The forward pass is our own, built on [candle](https://github.com/huggingface/candle), so
it is checked against the official Hugging Face implementation, within
[limits fixed in advance](docs/METHODS.md#correctness):

| Check, on 11 prompts of 1 to 270 tokens | Result |
| --- | --- |
| Same token IDs, and the same top token at all 659 positions | Yes |
| Largest share of any limit used, unmodified model | 0.41 |
| Largest share of any limit used, with neurons switched off | 0.69 |
| Two cases made wrong on purpose | Both rejected |

Longer prompts are [not verified yet](docs/METHODS.md#longer-prompts-open).

## Reproduce

| What | How | Needs |
| --- | --- | --- |
| Tests | `cargo test --workspace --locked` | No download |
| The figure above | `python3 tools/addition/plot_held_out.py` | Python only |
| The check against Hugging Face | [tools/reference](tools/reference/README.md) | Python, 7 GB of disk |
| The same check on a GPU | `tools/check_gpu.sh`, after the row above | An NVIDIA GPU and CUDA |
| The experiment, up to choosing a setting | [tools/addition](tools/addition/README.md) | Python, a few hours |

Seeds are fixed and the model is pinned to a commit hash. The held-out result records the
hashes of its weights, prompts, rules and program. That run took 7 h 11 min on an 8-core
laptop CPU (i7-11800H). It is used up: the runner refuses to start it again, because a
second look at the same questions would no longer be a fair test.

## Status and roadmap

- [x] Run Qwen2.5-0.5B and match the official Hugging Face implementation
- [x] Record neuron activations (`phineas scan`)
- [x] Score neurons, switch them off and draw random controls (library)
- [x] Publish the first result, positive or negative
- [ ] Choose neurons from the recordings (`phineas map`, now a stub)
- [ ] Test them against random controls (`phineas ablate`, now a stub)
- [x] Browser view of a scan, first version (`phineas view`)
- [ ] Later: check prompts over 270 tokens, comparing Rust with an f64 run on new texts

It runs Qwen2 models only. The CPU is the default, and an NVIDIA GPU is optional.

## Running on a GPU

    cargo build --release --features cuda
    target/release/phineas scan --prompts prompts.jsonl --out scan --device cuda

This needs the CUDA toolkit. On our laptop (RTX 3070, 8-core CPU) the GPU was about 9 times
faster for one scan, and 4 times faster than the CPU doing many runs at once, not counting
the 2 seconds or so to load the model. CI does not test the GPU. The versions we tested, all
the numbers and what to do when something fails are in [docs/GPU.md](docs/GPU.md).

## Repository

```text
crates/phineas-core   library: model, recording, scoring, ablation, statistics
crates/phineas-cli    the phineas command
crates/phineas-view   the page that `phineas view` opens, and its local server
docs/                 methods, design and principles for the browser view
results/              small result files, as JSON
tools/                Python scripts for reference data, prompts and the figure
```

Start with [Methods](docs/METHODS.md) for how experiments are run and what is still open,
or [Design](docs/DESIGN.md) for the architecture and the reasons behind it.

## Contributing

Issues and pull requests are welcome, and so are negative results. Please read
[CONTRIBUTING.md](CONTRIBUTING.md) first. Changes are listed in the
[changelog](CHANGELOG.md).

## Citation

```bibtex
@software{phineas2026,
  author = {Hassan, Ahmad},
  title  = {phineas: finding neurons in language models and testing them by ablation},
  year   = {2026},
  url    = {https://github.com/iahmadhassan/phineas}
}
```

## Licence

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at
your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work by you, as defined in the Apache-2.0 licence, shall be dual
licensed as above, without any additional terms or conditions.
