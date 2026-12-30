# Changelog

This file follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Nothing has been released yet.

## [Unreleased]

### Added

- Workspace with the `phineas-core` library and the `phineas` command-line tool.
- `phineas scan`, which runs prompts through Qwen2.5-0.5B on the CPU and saves a
  summary of every MLP neuron for each prompt.
- Loading of Qwen2 models from Hugging Face at a fixed commit, or from a local
  folder.
- A check that the model matches the official Hugging Face implementation, on
  prompts of up to 270 tokens. `phineas scan` warns about longer ones.
- Zero and mean ablation of any set of neurons at every position except 0, checked
  against Hugging Face, and random control sets matched by layer, by layer and size, or
  by layer and strength.
- Scoring of neurons for one task against others, by activation or by gradient.
- Marking of questions with one right answer, with several packed into one run.
- Bootstrap intervals and comparison with random controls.
- The first experiment, on two-digit addition, as a developer example, with its pass
  marks fixed in advance in `docs/METHODS.md`.
- Optional support for NVIDIA GPUs: a build with `--features cuda` can use
  `--device cuda`. The CPU stays the default. Saved results name the device, and an
  experiment cannot mix devices. See `docs/GPU.md`.
- Gradient runs need about half the memory they did.
- The result of that experiment on held-out questions. Switching off 117 of 116,736 MLP
  neurons took two-digit sums from 95.7% to 0%. Copying went from 99.3% to 100%,
  language stayed at 98.5%, and text loss rose by 0.013 per token. All five pass marks
  were met. Its limits: subtraction fell from 92.0% to 11.3%, a different group of 117
  neurons took sums to 21.7%, the frozen random controls were weak where the answer is
  written, and it covers one model and two-digit numbers only.
- `phineas view`, which opens a scan in the browser: every neuron in 3D, a flat map of one
  layer, how a neuron compares with all others, exact values, and the chosen 117 with their
  held-out result and its limits. Colours compare across the model or within each layer. A
  short guide explains the page on the first visit. `--prompts` shows what the model read.
  The address holds a secret, so other accounts on the computer cannot open it. It is an
  early version.
- Stub commands `map` and `ablate`. Each one exits with a "not implemented yet"
  error.
- Developer scripts in `tools/reference/` that save reference outputs from the
  official Hugging Face model, with limits for the correctness check.
- Design, methods and UI documents, and CI for formatting, clippy and tests.
