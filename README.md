# phineas

phineas aims to show what different neurons inside an open-source language model
do, and to test each claim by switching those neurons off.

It is named after Phineas Gage, who survived an iron rod through his skull in
1848 and became a famous early case linking brain injury to behaviour.

> **Status: early experiment.** phineas can run the model, record its neurons and
> switch them off. On test prompts of up to 270 tokens it matches the official Hugging
> Face implementation within [limits fixed in advance](docs/METHODS.md#correctness),
> with and without neurons switched off. There is one result so far, on
> [two-digit addition](#first-result-two-digit-addition), and it has clear limits.

## The idea

1. Run a model on prompts and record how each neuron responds.
2. Pick the neurons that seem to matter for one kind of behaviour.
3. Switch them off and measure what changes on prompts that were not used to
   pick them.
4. Compare with switching off random neurons, the same number at a time.

If the chosen neurons do no more damage than random ones, the claim fails, and
we will say so.

The first model is
[Qwen/Qwen2.5-0.5B](https://huggingface.co/Qwen/Qwen2.5-0.5B) on CPU, which has
24 layers x 4,864 MLP neurons = 116,736 neurons.

## First result: two-digit addition

We switched off 117 of the 116,736 MLP neurons, chosen on other prompts. On held-out
questions, which were used once and only for this test:

| Questions answered correctly | Before | After |
| --- | --- | --- |
| Two-digit sums | 95.7% | 0% |
| Copying a number | 99.3% | 100% |
| Simple language questions | 98.5% | 98.5% |
| Two-digit subtraction (secondary) | 92.0% | 11.3% |

Loss on ordinary text rose by 0.013 per token. All five
[pass marks](docs/METHODS.md#pass-marks-on-the-held-out-set), fixed before the run,
were met.

The limits matter as much as the result:

- **It is not only about addition.** Subtraction fell from 92.0% to 11.3%.
- **The group is not the only one.** A different group of 117 neurons took sums from
  95.7% to 21.7%.
- **The random controls were weak where the answer is written**, so beating them, which
  two of the pass marks ask for, was easier than it looks.
- **It covers one model and two-digit numbers only.**
- It does not show what these neurons do, only what is lost without them.

All numbers are in `results/addition/held-out.json`, and the rules are in
[Methods](docs/METHODS.md#first-experiment-two-digit-addition).

## Try it

You need Rust 1.95 or newer. Write some prompts, one JSON object per line:

```json
{"id": "capital-1", "text": "The capital of France is", "label": "geography"}
```

Then run, from the repository root:

```console
$ cargo run --release -- scan --prompts prompts.jsonl --out results/raw/first-scan
```

The first run downloads the model, about 1 GB, into the standard Hugging Face
cache. After that no network is needed. A scan uses about 3 GB of memory. It warns
about prompts over 270 tokens, because results at that length are not verified yet.

For each prompt and each neuron, `activations.safetensors` holds the value at the
first token, the value at the last token, and the mean and mean absolute value
over every token except the first. That is about 1.9 MB per prompt. `scan.json`
records the model, commit hash, settings and prompts.

## Roadmap

- [x] Project setup
- [x] Run the model and match the official Hugging Face implementation
- [x] Record neuron activations (`scan`)
- [ ] Choose neurons from the recordings (`map`)
- [ ] Test them against random controls (`ablate`)
- [x] Publish the first result, positive or negative
- [ ] Browser view with a 3D map and a 2D heatmap
- [ ] Later: check prompts over 270 tokens, comparing Rust with an f64 run on new
      texts

## Documents

- [Design](docs/DESIGN.md): goals, non-goals and architecture
- [Methods](docs/METHODS.md): how experiments are run, and what is still open
- [UI principles](docs/UI_PRINCIPLES.md): rules for the later browser view
- [Contributing](CONTRIBUTING.md) and [changelog](CHANGELOG.md)

## Licence

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this work by you, as defined in the Apache-2.0 licence, shall
be dual licensed as above, without any additional terms or conditions.
