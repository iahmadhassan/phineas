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
  marks fixed in advance in `docs/METHODS.md`. **It has no result yet.**
- Stub commands `map` and `ablate`. Each one exits with a "not implemented yet"
  error.
- Developer scripts in `tools/reference/` that save reference outputs from the
  official Hugging Face model, with limits for the correctness check.
- Design, methods and UI documents, and CI for formatting, clippy and tests.
