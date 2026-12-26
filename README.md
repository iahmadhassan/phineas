# phineas

phineas aims to show what different neurons inside an open-source language model
do, and to test each claim by switching those neurons off.

It is named after Phineas Gage, who survived an iron rod through his skull in
1848 and became a famous early case linking brain injury to behaviour.

> **Status: early experiment.** There are no results yet. The commands exist but
> only report that they are not implemented.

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

## Try it

You need Rust 1.95 or newer. From the repository root:

```console
$ cargo run --quiet -- scan
error: `scan` is not implemented yet
```

## Roadmap

- [x] Project setup
- [ ] Run the model and match the official Hugging Face implementation
- [ ] Record neuron activations (`scan`)
- [ ] Choose neurons from the recordings (`map`)
- [ ] Test them against random controls (`ablate`)
- [ ] Publish the first result, positive or negative
- [ ] Browser view with a 3D map and a 2D heatmap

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
